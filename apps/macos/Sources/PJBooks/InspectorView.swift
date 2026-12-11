import SwiftUI

struct InspectorView: View {
    @EnvironmentObject private var store: LibraryStore
    let onSearchOnline: () -> Void

    var body: some View {
        if store.selection.count == 1, let id = store.selection.first {
            BookDetailView(id: id, onSearchOnline: onSearchOnline)
                .id(id)
        } else if store.selection.count > 1 {
            ContentUnavailableView {
                Label("\(store.selection.count) Books Selected", systemImage: "books.vertical")
            } description: {
                Text("Use Tag to label them together, or Delete to move them to the Trash.")
            }
        } else {
            ContentUnavailableView("No Selection", systemImage: "book.closed", description: Text("Select a book to see its details."))
        }
    }
}

struct BookDetailView: View {
    @EnvironmentObject private var store: LibraryStore
    let id: Int64
    let onSearchOnline: () -> Void

    @State private var detail: BookDetail?
    @State private var status = ""
    @State private var tags: [String] = []
    @State private var notes = ""
    @State private var onlineQuery = ""
    @State private var confirmDelete = false
    @State private var searching = false

    private var dirty: Bool {
        guard let book = detail?.book else { return false }
        return status != book.status || Tags.join(tags) != Tags.join(Tags.split(book.tags)) || notes != book.notes
    }

    var body: some View {
        ScrollView {
            if let detail {
                content(detail)
            } else {
                ProgressView().padding(40)
            }
        }
        .task(id: id) { await load() }
        .onChange(of: store.books.first(where: { $0.id == id })?.lastSyncedAt) {
            if !dirty { Task { await load() } }
        }
    }

    private func content(_ detail: BookDetail) -> some View {
        let book = detail.book
        return VStack(alignment: .leading, spacing: 14) {
            CoverView(book: book)
                .frame(maxWidth: .infinity, maxHeight: 260)
            VStack(alignment: .leading, spacing: 2) {
                Text(book.title).font(.title3.bold()).textSelection(.enabled)
                if !book.author.isEmpty {
                    Text(book.author).foregroundStyle(.secondary).textSelection(.enabled)
                }
            }

            HStack {
                Button { store.openBook(book.id) } label: { Label("Open", systemImage: "book") }
                    .keyboardShortcut(.defaultAction)
                Button { store.reveal([book.id]) } label: { Label("Show in Finder", systemImage: "folder") }
                Spacer()
                Button(role: .destructive) { confirmDelete = true } label: { Image(systemName: "trash") }
                    .help("Move to Trash")
            }
            .disabled(!book.available)

            if !detail.editions.isEmpty {
                EditionsBox(detail: detail) { Task { await load() } }
            }

            if !book.available {
                Label("The file is missing. Sync after reconnecting the drive or moving it back.", systemImage: "exclamationmark.triangle")
                    .font(.callout)
                    .foregroundStyle(.orange)
            }

            GroupBox {
                VStack(alignment: .leading, spacing: 10) {
                    Picker("Status", selection: $status) {
                        Text("Not Set").tag("")
                        ForEach(Status.all, id: \.self) { Text(Status.label($0)).tag($0) }
                    }
                    TagEditor(tags: $tags, suggestions: store.tags.map(\.name))
                    Text("Notes").font(.callout).foregroundStyle(.secondary)
                    TextEditor(text: $notes)
                        .font(.body)
                        .frame(minHeight: 70)
                        .scrollContentBackground(.hidden)
                        .padding(4)
                        .background(RoundedRectangle(cornerRadius: 5).fill(Color(nsColor: .textBackgroundColor)))
                    HStack {
                        Text("Saved in the catalogue only; the file is not changed.")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                        Spacer()
                        Button("Save") { save(book) }
                            .disabled(!dirty)
                            .keyboardShortcut("s")
                    }
                }
                .padding(4)
            }

            details(detail)

            GroupBox("Online Metadata") {
                VStack(alignment: .leading, spacing: 8) {
                    TextField("Title, author, or ISBN", text: $onlineQuery)
                        .onSubmit(searchOnline)
                    HStack {
                        Text("Searches openlibrary.org. Matches are only applied after you review them.")
                            .font(.caption)
                            .foregroundStyle(.secondary)
                        Spacer()
                        Button("Search", action: searchOnline)
                            .disabled(onlineQuery.trimmingCharacters(in: .whitespaces).isEmpty || searching)
                    }
                }
                .padding(4)
            }
        }
        .padding()
        .confirmationDialog("Move “\(book.title)” to the Trash?", isPresented: $confirmDelete) {
            Button("Move to Trash", role: .destructive) { store.delete([book.id]) }
        } message: {
            Text("It can be restored from Trash.")
        }
    }

    private func details(_ detail: BookDetail) -> some View {
        let book = detail.book
        var rows: [(String, String)] = []
        if !book.series.isEmpty { rows.append(("Series", book.seriesIndex.isEmpty ? book.series : "\(book.series) #\(book.seriesIndex)")) }
        if !detail.publisher.isEmpty { rows.append(("Publisher", detail.publisher)) }
        if !detail.publishedAt.isEmpty { rows.append(("Published", detail.publishedAt)) }
        if !detail.isbn.isEmpty { rows.append(("ISBN", detail.isbn)) }
        if !detail.language.isEmpty { rows.append(("Language", detail.language)) }
        rows.append(("Format", book.format.uppercased()))
        rows.append(("Size", ByteCountFormatter.string(fromByteCount: book.size, countStyle: .file)))
        rows.append(("Folder", book.folder == "." ? "Bookshelf root" : book.folder))
        rows.append(("File", book.filename))
        return VStack(alignment: .leading, spacing: 10) {
            Grid(alignment: .leadingFirstTextBaseline, horizontalSpacing: 10, verticalSpacing: 4) {
                ForEach(rows, id: \.0) { row in
                    GridRow {
                        Text(row.0).foregroundStyle(.secondary).gridColumnAlignment(.trailing)
                        Text(row.1).textSelection(.enabled)
                    }
                }
            }
            .font(.callout)
            if !detail.description.isEmpty {
                Text(detail.description)
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .textSelection(.enabled)
            }
        }
    }

    private func load() async {
        guard let library = store.library else { return }
        let id = id
        do {
            let detail = try await offMain { try library.book(id: id) }
            self.detail = detail
            status = detail.book.status
            tags = Tags.split(detail.book.tags)
            notes = detail.book.notes
            if onlineQuery.isEmpty { onlineQuery = detail.book.title }
        } catch {
            store.report(error)
        }
    }

    private func save(_ book: Book) {
        store.save(book.id, update: BookUpdate(status: status, tags: Tags.join(tags), notes: notes)) {
            Task { await load() }
        }
    }

    private func searchOnline() {
        let query = onlineQuery.trimmingCharacters(in: .whitespaces)
        guard !query.isEmpty else { return }
        searching = true
        store.perform({ [id] in try $0.searchMetadata(bookId: id, query: query) }) { found in
            searching = false
            if found == 0 {
                store.notice = .init(text: "No Open Library matches for “\(query)”", isError: false)
            } else {
                onSearchOnline()
            }
        }
    }
}

/// Tag chips with removal, plus a field that suggests existing tags.
struct TagEditor: View {
    @Binding var tags: [String]
    let suggestions: [String]
    @State private var draft = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("Tags").font(.callout).foregroundStyle(.secondary)
            FlowLayout(spacing: 4) {
                ForEach(tags, id: \.self) { tag in
                    HStack(spacing: 2) {
                        Text(tag)
                        Button { tags.removeAll { $0 == tag } } label: { Image(systemName: "xmark.circle.fill") }
                            .buttonStyle(.borderless)
                            .help("Remove \(tag)")
                    }
                    .font(.caption)
                    .padding(.leading, 6)
                    .padding(.trailing, 3)
                    .padding(.vertical, 2)
                    .background(Capsule().fill(Color.accentColor.opacity(0.15)))
                }
            }
            TextField("Add a tag", text: $draft)
                .onSubmit(commit)
                .onChange(of: draft) {
                    if draft.contains(",") { commit() }
                }
            let matches = matching
            if !matches.isEmpty {
                FlowLayout(spacing: 4) {
                    ForEach(matches, id: \.self) { tag in
                        Button(tag) {
                            add(tag)
                            draft = ""
                        }
                        .buttonStyle(.link)
                        .font(.caption)
                    }
                }
            }
        }
    }

    private var matching: [String] {
        let needle = draft.trimmingCharacters(in: .whitespaces).lowercased()
        let present = Set(tags.map { $0.lowercased() })
        return suggestions
            .filter { !present.contains($0.lowercased()) && (needle.isEmpty || $0.lowercased().contains(needle)) }
            .prefix(needle.isEmpty ? 6 : 10)
            .map { $0 }
    }

    private func commit() {
        Tags.split(draft).forEach(add)
        draft = ""
    }

    private func add(_ tag: String) {
        // Reuse an existing spelling so "Parenting" and "parenting" don't diverge.
        let spelled = suggestions.first { $0.caseInsensitiveCompare(tag) == .orderedSame } ?? tag
        if !tags.contains(where: { $0.caseInsensitiveCompare(spelled) == .orderedSame }) {
            tags.append(spelled)
        }
    }
}

/// Left-to-right wrapping layout for chips.
struct FlowLayout: Layout {
    var spacing: CGFloat = 4

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        arrange(width: proposal.width ?? .infinity, subviews: subviews).size
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let result = arrange(width: bounds.width, subviews: subviews)
        for (subview, origin) in zip(subviews, result.origins) {
            subview.place(at: CGPoint(x: bounds.minX + origin.x, y: bounds.minY + origin.y), proposal: .unspecified)
        }
    }

    private func arrange(width: CGFloat, subviews: Subviews) -> (size: CGSize, origins: [CGPoint]) {
        var origins: [CGPoint] = []
        var x: CGFloat = 0, y: CGFloat = 0, rowHeight: CGFloat = 0, maxX: CGFloat = 0
        for subview in subviews {
            let size = subview.sizeThatFits(.unspecified)
            if x > 0, x + size.width > width {
                x = 0
                y += rowHeight + spacing
                rowHeight = 0
            }
            origins.append(CGPoint(x: x, y: y))
            x += size.width + spacing
            rowHeight = max(rowHeight, size.height)
            maxX = max(maxX, x - spacing)
        }
        return (CGSize(width: maxX, height: y + rowHeight), origins)
    }
}

/// The other files of a book: open them, show them in Finder, or unlink them.
struct EditionsBox: View {
    @EnvironmentObject private var store: LibraryStore
    let detail: BookDetail
    let reload: () -> Void

    /// The shown book is the primary: its editions can be unlinked one by one.
    private var isPrimary: Bool { detail.book.editions > 0 }

    var body: some View {
        GroupBox(isPrimary ? "Other Editions and Formats" : "Linked To") {
            VStack(alignment: .leading, spacing: 8) {
                ForEach(detail.editions, id: \.id) { edition in
                    HStack(spacing: 6) {
                        Chip(text: edition.format.uppercased(), color: .secondary)
                        VStack(alignment: .leading, spacing: 1) {
                            Text(edition.title).lineLimit(1)
                            Text(ByteCountFormatter.string(fromByteCount: edition.size, countStyle: .file) + " · " + edition.folder)
                                .font(.caption)
                                .foregroundStyle(.secondary)
                                .lineLimit(1)
                        }
                        .help(edition.path)
                        Spacer()
                        Button { store.openBook(edition.id) } label: { Image(systemName: "book") }
                            .buttonStyle(.borderless)
                            .help("Open this file")
                            .disabled(!edition.available)
                        Button { store.reveal([edition.id]) } label: { Image(systemName: "folder") }
                            .buttonStyle(.borderless)
                            .help("Show in Finder")
                            .disabled(!edition.available)
                        if isPrimary {
                            Button { unlink(edition.id) } label: { Image(systemName: "xmark.circle") }
                                .buttonStyle(.borderless)
                                .help("Unlink: show this file as a separate book again")
                        }
                    }
                }
                if !isPrimary {
                    Button("Show as a Separate Book") { unlink(detail.book.id) }
                }
                Text("Linked in the catalogue only; every file stays where it is.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
            .padding(4)
        }
    }

    private func unlink(_ id: Int64) {
        store.perform({ try $0.unlinkEdition(id: id) }) { _ in
            store.notice = .init(text: "Unlinked; the file is listed as its own book again", isError: false)
            reload()
        }
    }
}
