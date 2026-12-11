import SwiftUI

enum ActiveSheet: String, Identifiable {
    case bulkTag, trash, cleanup, organize, online, duplicates
    var id: String { rawValue }
}

struct ContentView: View {
    @EnvironmentObject private var store: LibraryStore
    @State private var sheet: ActiveSheet?
    @State private var confirmDelete = false
    @State private var confirmFetch = false
    @AppStorage("showInspector") private var showInspector = true
    @AppStorage("layout") private var layout: Layout = .grid

    enum Layout: String { case grid, list }

    var body: some View {
        if store.library == nil {
            WelcomeView()
        } else {
            NavigationSplitView {
                SidebarView()
                    .navigationSplitViewColumnWidth(min: 180, ideal: 220)
            } detail: {
                VStack(spacing: 0) {
                    Group {
                        if store.books.isEmpty {
                            EmptyLibraryView()
                        } else if layout == .grid {
                            BookGridView()
                        } else {
                            BookTableView()
                        }
                    }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    StatusBar()
                }
                .navigationTitle(store.scope.title)
                .navigationSubtitle("\(store.books.count) of \(store.totalBooks) books")
                .inspector(isPresented: $showInspector) {
                    InspectorView(onSearchOnline: { sheet = .online })
                        .inspectorColumnWidth(min: 260, ideal: 300, max: 420)
                }
            }
            .searchable(text: $store.query, placement: .toolbar, prompt: "Title, author, tag, series, folder")
            .toolbar { toolbar }
            .sheet(item: $sheet) { sheet in
                switch sheet {
                case .bulkTag: BulkTagSheet(ids: store.selection)
                case .trash: TrashSheet()
                case .cleanup: CleanupSheet()
                case .organize: OrganizeSheet()
                case .online: OnlineReviewSheet()
                case .duplicates: DuplicatesSheet()
                }
            }
            .sheet(isPresented: Binding(get: { store.pendingImport != nil }, set: { if !$0 { store.pendingImport = nil } })) {
                AddBooksSheet(urls: store.pendingImport ?? [])
            }
            .dropDestination(for: URL.self) { urls, _ in
                let books = urls.filter { $0.isFileURL && bookExtensions.contains($0.pathExtension.lowercased()) }
                guard !books.isEmpty, store.runningJob == nil else { return false }
                store.pendingImport = books
                return true
            }
            .confirmationDialog(deleteTitle, isPresented: $confirmDelete) {
                Button("Move to Trash", role: .destructive) { store.delete(store.selection) }
            } message: {
                Text("Files are moved to .book-manager/trash inside your bookshelf and can be restored from Trash.")
            }
            .confirmationDialog("Look up all books on Open Library?", isPresented: $confirmFetch) {
                Button("Fetch Online Metadata") {
                    store.perform({ try $0.fetchOnlineMetadata() }) { outcome in
                        store.notice = .init(text: "\(outcome.candidates) matches found for \(outcome.books) books. Review them before applying.", isError: false)
                        sheet = .online
                    }
                }
            } message: {
                Text("Titles and authors are sent to openlibrary.org. Nothing is changed until you review and apply matches.")
            }
        }
    }

    private var deleteTitle: String {
        store.selection.count == 1 ? "Move this book to the Trash?" : "Move \(store.selection.count) books to the Trash?"
    }

    @ToolbarContentBuilder
    private var toolbar: some ToolbarContent {
        ToolbarItemGroup(placement: .navigation) {
            Button { store.sync() } label: {
                Label("Sync", systemImage: "arrow.triangle.2.circlepath")
            }
            .help("Scan the bookshelf for new, changed and removed files")
            .disabled(store.runningJob != nil)
            Button { chooseBooksToAdd(store) } label: {
                Label("Add Books", systemImage: "plus")
            }
            .help("Copy books into the bookshelf, placed next to their series or author (or drop files on the window)")
            .disabled(store.runningJob != nil)
        }
        ToolbarItemGroup {
            Picker("Layout", selection: $layout) {
                Label("Covers", systemImage: "square.grid.2x2").tag(Layout.grid)
                Label("List", systemImage: "list.bullet").tag(Layout.list)
            }
            .pickerStyle(.segmented)
            .help("Show covers or a sortable list")

            Button { sheet = .bulkTag } label: { Label("Tag", systemImage: "tag") }
                .help("Add or remove tags on the selected books")
                .disabled(store.selection.isEmpty)
            Button(role: .destructive) { confirmDelete = true } label: { Label("Delete", systemImage: "trash") }
                .help("Move the selected books to the Trash")
                .disabled(store.selection.isEmpty)

            Menu {
                Button("Refresh Metadata from Files") { store.refreshMetadata() }
                    .disabled(store.runningJob != nil)
                Button("Fetch Online Metadata…") { confirmFetch = true }
                    .disabled(store.runningJob != nil)
                Button("Review Online Matches…") { sheet = .online }
                Divider()
                Button("Find Duplicates and Editions…") { sheet = .duplicates }
                Button("Organize Files…") { sheet = .organize }
                Button("Cleanup Candidates…") { sheet = .cleanup }
                Button("Trash…") { sheet = .trash }
                Divider()
                Button("Export Catalogue…") { exportCatalogue() }
                Button("Open Another Bookshelf…") { chooseFolder(store) }
            } label: {
                Label("More", systemImage: "ellipsis.circle")
            }
            .help("More actions")

            Button { showInspector.toggle() } label: { Label("Inspector", systemImage: "sidebar.right") }
                .help("Show or hide book details")
        }
    }

    private func exportCatalogue() {
        let panel = NSSavePanel()
        panel.nameFieldStringValue = "bookshelf-catalogue.json"
        panel.allowedContentTypes = [.json]
        guard panel.runModal() == .OK, let url = panel.url else { return }
        store.perform({ try $0.exportJson() }) { json in
            do {
                try json.write(to: url, atomically: true, encoding: .utf8)
            } catch {
                store.report(error)
            }
        }
    }
}

struct WelcomeView: View {
    @EnvironmentObject private var store: LibraryStore

    var body: some View {
        VStack(spacing: 16) {
            Image(systemName: "books.vertical")
                .font(.system(size: 56))
                .foregroundStyle(.secondary)
            Text("PJ-books").font(.largeTitle.bold())
            Text("Catalogue the books you already have, where they already are.")
                .foregroundStyle(.secondary)
            if let error = store.openError {
                Text(error)
                    .foregroundStyle(.red)
                    .multilineTextAlignment(.center)
                    .frame(maxWidth: 420)
            }
            Button("Choose Bookshelf Folder…") { chooseFolder(store) }
                .controlSize(.large)
                .keyboardShortcut(.defaultAction)
        }
        .padding(40)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

struct EmptyLibraryView: View {
    @EnvironmentObject private var store: LibraryStore

    var body: some View {
        if store.runningJob == .sync, store.totalBooks == 0 {
            ProgressView("Scanning your bookshelf…")
        } else if store.query.isEmpty {
            ContentUnavailableView("No Books", systemImage: "books.vertical", description: Text("Nothing matches \(store.scope.title)."))
        } else {
            ContentUnavailableView.search(text: store.query)
        }
    }
}

struct StatusBar: View {
    @EnvironmentObject private var store: LibraryStore

    var body: some View {
        HStack(spacing: 8) {
            if let job = store.runningJob {
                ProgressView(value: progressValue)
                    .progressViewStyle(.linear)
                    .frame(width: 140)
                Text(jobText(job)).foregroundStyle(.secondary)
            } else if let notice = store.notice {
                Image(systemName: notice.isError ? "exclamationmark.triangle.fill" : "checkmark.circle")
                    .foregroundStyle(notice.isError ? .orange : .secondary)
                Text(notice.text)
                    .foregroundStyle(notice.isError ? .primary : .secondary)
                    .lineLimit(2)
                    .textSelection(.enabled)
                Button { store.notice = nil } label: { Image(systemName: "xmark") }
                    .buttonStyle(.borderless)
                    .help("Dismiss")
            }
            Spacer()
            if !store.selection.isEmpty {
                Text("\(store.selection.count) selected").foregroundStyle(.secondary)
            }
        }
        .font(.callout)
        .padding(.horizontal, 12)
        .frame(height: 28)
        .background(.bar)
    }

    private var progressValue: Double? {
        guard let job = store.job, job.total > 0 else { return nil }
        return Double(job.current) / Double(job.total)
    }

    private func jobText(_ job: Job) -> String {
        let name = switch job {
        case .sync: "Syncing"
        case .refreshMetadata: "Refreshing metadata"
        case .fetchOnlineMetadata: "Fetching online metadata"
        }
        guard let progress = store.job else { return "\(name)…" }
        if progress.total == 0 { return "\(name)… \(progress.current) books checked" }
        let failed = progress.failed > 0 ? " (\(progress.failed) failed)" : ""
        return "\(name) \(progress.current) of \(progress.total)\(failed)"
    }
}
