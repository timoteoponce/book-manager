import SwiftUI

/// Review groups of files that look like one book. Per group: link them as editions
/// (catalogue only), keep one and trash the rest (recoverable), or mark them as
/// different books so they are not proposed again.
struct DuplicatesSheet: View {
    @EnvironmentObject private var store: LibraryStore
    @State private var groups: [DuplicateGroup]?
    /// Per group (keyed by its first book id): the book that stays, and files left out.
    @State private var chosen: [Int64: Int64] = [:]
    @State private var excluded: Set<Int64> = []
    @State private var pendingTrash: (keep: Book, others: [Book])?
    @State private var working = false

    var body: some View {
        SheetScaffold(
            title: "Duplicates and Editions",
            message: "Files that look like the same book. Link them to show one book with every file kept, or keep one and move the others to the Trash, where they can be restored. Tags, status and notes are combined either way. Untick a file to leave it out."
        ) {
            if let groups {
                if groups.isEmpty {
                    ContentUnavailableView("No Duplicates Found", systemImage: "checkmark.circle", description: Text("Every book appears once."))
                } else {
                    List {
                        ForEach(groups, id: \.books.first!.id) { group in
                            Section {
                                ForEach(group.books, id: \.id) { book in
                                    row(book, group: group)
                                }
                                actions(group)
                            } header: {
                                HStack {
                                    Text(group.reason)
                                    if group.confidence == "high" { Chip(text: "Certain", color: .green) }
                                }
                            }
                        }
                    }
                }
            } else {
                ProgressView("Comparing books…").frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        } actions: {
            if let groups, !groups.isEmpty {
                Text("\(groups.count) groups").foregroundStyle(.secondary)
            }
            if working { ProgressView().controlSize(.small) }
        }
        .frame(minWidth: 760, minHeight: 520)
        .task { load() }
        .confirmationDialog(trashTitle, isPresented: Binding(get: { pendingTrash != nil }, set: { if !$0 { pendingTrash = nil } })) {
            Button("Move to Trash", role: .destructive) {
                if let pending = pendingTrash { keepOne(pending.keep, others: pending.others) }
            }
        } message: {
            Text("“\(pendingTrash?.keep.title ?? "")” (\(pendingTrash?.keep.format.uppercased() ?? "")) stays and gets their tags, status and notes. The others go to .book-manager/trash and can be restored from Trash.")
        }
    }

    private var trashTitle: String {
        let count = pendingTrash?.others.count ?? 0
        return count == 1 ? "Move the other file to the Trash?" : "Move \(count) other files to the Trash?"
    }

    private func key(_ group: DuplicateGroup) -> Int64 { group.books.first!.id }

    private func keeper(_ group: DuplicateGroup) -> Int64 { chosen[key(group)] ?? group.suggested }

    private func included(_ group: DuplicateGroup) -> [Book] { group.books.filter { !excluded.contains($0.id) } }

    private func row(_ book: Book, group: DuplicateGroup) -> some View {
        let isKeeper = keeper(group) == book.id
        let isIncluded = !excluded.contains(book.id)
        return HStack(spacing: 10) {
            Toggle("", isOn: Binding(
                get: { isIncluded },
                set: { on in if on { excluded.remove(book.id) } else { excluded.insert(book.id) } }
            ))
            .labelsHidden()
            .help("Include this file in the merge")
            Button {
                chosen[key(group)] = book.id
                excluded.remove(book.id)
            } label: {
                Image(systemName: isKeeper ? "star.fill" : "star")
                    .foregroundStyle(isKeeper ? .yellow : .secondary)
            }
            .buttonStyle(.borderless)
            .help(isKeeper ? "This file stays and is the one shown" : "Make this the file that stays")
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    Text(book.title).fontWeight(isKeeper ? .semibold : .regular).lineLimit(1)
                    Chip(text: book.format.uppercased(), color: .secondary)
                    if book.editions > 0 { Chip(text: "+\(book.editions) linked", color: .purple) }
                }
                Text([book.author, ByteCountFormatter.string(fromByteCount: book.size, countStyle: .file), book.folder == "." ? "root" : book.folder]
                    .filter { !$0.isEmpty }
                    .joined(separator: " · "))
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
            }
            .help(book.path)
            Spacer()
            Button { store.openBook(book.id) } label: { Image(systemName: "book") }
                .buttonStyle(.borderless)
                .help("Open this file to compare")
        }
        .opacity(isIncluded ? 1 : 0.45)
    }

    private func actions(_ group: DuplicateGroup) -> some View {
        let books = included(group)
        let keep = books.first { $0.id == keeper(group) }
        let others = books.filter { $0.id != keeper(group) }
        let usable = keep != nil && !others.isEmpty && !working
        return HStack {
            Button("Link as Editions") { link(keep!, others: others) }
                .disabled(!usable)
                .help("One book in the list, every file kept")
            Button("Keep ★, Trash Others…") { pendingTrash = (keep!, others) }
                .disabled(!usable)
            Spacer()
            Button("Not Duplicates") { dismiss(group) }
                .disabled(working)
                .help("These are different books; stop suggesting them")
        }
        .controlSize(.small)
        .padding(.vertical, 2)
    }

    private func load() {
        store.perform({ try $0.duplicateGroups() }) { groups = $0 }
    }

    private func finish(_ text: String) {
        working = false
        store.notice = .init(text: text, isError: false)
        load()
    }

    private func link(_ keep: Book, others: [Book]) {
        working = true
        store.perform({ try $0.linkEditions(primary: keep.id, others: others.map(\.id)) }, failed: { _ in working = false }) { _ in
            finish("Linked \(others.count + 1) files as one book: “\(keep.title)”")
        }
    }

    private func keepOne(_ keep: Book, others: [Book]) {
        working = true
        store.perform({ try $0.keepOne(keep: keep.id, others: others.map(\.id)) }, failed: { _ in working = false }) { outcome in
            finish("Kept “\(keep.title)”; moved \(outcome.movedToTrash) files to the Trash")
        }
    }

    private func dismiss(_ group: DuplicateGroup) {
        working = true
        store.perform({ try $0.notDuplicates(ids: group.books.map(\.id)) }, failed: { _ in working = false }) { _ in
            finish("Won’t suggest these again")
        }
    }
}
