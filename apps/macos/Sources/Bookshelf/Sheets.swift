import SwiftUI

/// Common frame for the management sheets: title, explanation, content, buttons.
struct SheetScaffold<Content: View, Actions: View>: View {
    @Environment(\.dismiss) private var dismiss
    let title: String
    let message: String
    @ViewBuilder var content: Content
    @ViewBuilder var actions: Actions

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(title).font(.title2.bold())
            Text(message).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            content.frame(maxWidth: .infinity, maxHeight: .infinity)
            HStack {
                actions
                Spacer()
                Button("Done") { dismiss() }.keyboardShortcut(.cancelAction)
            }
        }
        .padding(20)
        .frame(minWidth: 640, idealWidth: 760, minHeight: 420, idealHeight: 560)
    }
}

// MARK: - Bulk tagging

struct BulkTagSheet: View {
    @EnvironmentObject private var store: LibraryStore
    @Environment(\.dismiss) private var dismiss
    let ids: Set<Int64>
    @State private var add: [String] = []
    @State private var remove: Set<String> = []

    /// Tags currently on the selected books, with how many carry each.
    private var present: [(String, Int)] {
        var counts: [String: (String, Int)] = [:]
        for book in store.books where ids.contains(book.id) {
            for tag in Tags.split(book.tags) {
                let key = tag.lowercased()
                counts[key] = (counts[key]?.0 ?? tag, (counts[key]?.1 ?? 0) + 1)
            }
        }
        return counts.values.sorted { $0.0.localizedStandardCompare($1.0) == .orderedAscending }
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("Tag \(ids.count) \(ids.count == 1 ? "Book" : "Books")").font(.title2.bold())
            TagEditor(tags: $add, suggestions: store.tags.map(\.name))
            if !present.isEmpty {
                Text("Remove").font(.callout).foregroundStyle(.secondary)
                FlowLayout(spacing: 6) {
                    ForEach(present, id: \.0) { tag, count in
                        Toggle("\(tag) (\(count))", isOn: Binding(
                            get: { remove.contains(tag) },
                            set: { if $0 { remove.insert(tag) } else { remove.remove(tag) } }
                        ))
                        .toggleStyle(.button)
                        .font(.caption)
                    }
                }
            }
            Text("Tags are stored in the catalogue only. Book files are not changed.")
                .font(.caption)
                .foregroundStyle(.secondary)
            HStack {
                Spacer()
                Button("Cancel") { dismiss() }.keyboardShortcut(.cancelAction)
                Button("Apply") {
                    store.bulkTag(ids, add: add, remove: Array(remove))
                    dismiss()
                }
                .keyboardShortcut(.defaultAction)
                .disabled(add.isEmpty && remove.isEmpty)
            }
        }
        .padding(20)
        .frame(width: 440)
    }
}

// MARK: - Trash

struct TrashSheet: View {
    @EnvironmentObject private var store: LibraryStore
    @State private var summary: TrashSummary?
    @State private var purge: TrashRun?

    var body: some View {
        SheetScaffold(
            title: "Trash",
            message: "Deleted books are kept in .book-manager/trash inside your bookshelf, one entry per delete. Nothing is removed automatically."
        ) {
            if let summary {
                if summary.runs.isEmpty {
                    ContentUnavailableView("Trash Is Empty", systemImage: "trash")
                } else {
                    List(summary.runs, id: \.id) { run in
                        HStack {
                            VStack(alignment: .leading) {
                                Text(formatRunDate(run))
                                Text("\(run.files) files · \(ByteCountFormatter.string(fromByteCount: Int64(run.bytes), countStyle: .file))")
                                    .font(.caption)
                                    .foregroundStyle(.secondary)
                            }
                            Spacer()
                            Button("Restore") {
                                store.perform({ try $0.restoreTrashRun(runId: run.id) }) { restored in
                                    store.notice = .init(text: "Restored \(restored) books", isError: false)
                                    load()
                                }
                            }
                            Button("Delete Permanently", role: .destructive) { purge = run }
                        }
                    }
                }
            } else {
                ProgressView()
            }
        } actions: {
            if let summary, !summary.runs.isEmpty {
                Text("\(summary.totalFiles) files, \(ByteCountFormatter.string(fromByteCount: Int64(summary.totalBytes), countStyle: .file))")
                    .foregroundStyle(.secondary)
            }
        }
        .task { load() }
        .confirmationDialog("Permanently delete \(purge?.files ?? 0) files?", isPresented: Binding(get: { purge != nil }, set: { if !$0 { purge = nil } })) {
            Button("Delete Permanently", role: .destructive) {
                guard let run = purge else { return }
                store.perform({ try $0.deleteTrashRun(runId: run.id) }) { _ in load() }
            }
        } message: {
            Text("This cannot be undone.")
        }
    }

    private func load() {
        store.perform({ try $0.trash() }) { summary = $0 }
    }
}

func formatRunDate(_ run: TrashRun) -> String {
    let parser = ISO8601DateFormatter()
    parser.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
    let plain = ISO8601DateFormatter()
    guard let date = parser.date(from: run.createdAt) ?? plain.date(from: run.createdAt) else { return run.id }
    return date.formatted(date: .abbreviated, time: .shortened)
}

// MARK: - Cleanup

struct CleanupSheet: View {
    @EnvironmentObject private var store: LibraryStore
    @State private var candidates: [CleanupCandidate]?
    @State private var chosen: Set<Int64> = []
    @State private var confirm = false

    var body: some View {
        SheetScaffold(
            title: "Cleanup Candidates",
            message: "Possible duplicates and records for missing files. Nothing is preselected: check what you want gone. Files move to the Trash; missing records are dropped from the catalogue."
        ) {
            if let candidates {
                if candidates.isEmpty {
                    ContentUnavailableView("Nothing to Clean Up", systemImage: "sparkles")
                } else {
                    List {
                        ForEach(groups(candidates), id: \.0) { reason, items in
                            Section(reasonTitle(reason)) {
                                ForEach(items, id: \.id) { candidate in
                                    Toggle(isOn: binding(candidate.id)) {
                                        VStack(alignment: .leading, spacing: 2) {
                                            Text(candidate.path).lineLimit(1).truncationMode(.middle)
                                            Text(detail(candidate)).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            } else {
                ProgressView()
            }
        } actions: {
            Button("Remove \(chosen.count) Selected…", role: .destructive) { confirm = true }
                .disabled(chosen.isEmpty)
        }
        .task { load() }
        .confirmationDialog("Remove \(chosen.count) items?", isPresented: $confirm) {
            Button("Move Files to Trash", role: .destructive) {
                store.perform({ [chosen] in try $0.deleteCleanupCandidates(ids: Array(chosen)) }) { outcome in
                    store.notice = .init(text: "\(outcome.movedToTrash) moved to the Trash, \(outcome.forgotten) records removed", isError: false)
                    chosen = []
                    load()
                }
            }
        } message: {
            Text("Available files are moved to the Trash and can be restored. Records of missing files are removed from the catalogue.")
        }
    }

    private func load() {
        store.perform({ try $0.cleanupCandidates() }) { candidates = $0 }
    }

    private func groups(_ items: [CleanupCandidate]) -> [(CleanupReason, [CleanupCandidate])] {
        [CleanupReason.exactDuplicate, .sameIsbn, .possibleDuplicate, .unavailableRecord].compactMap { reason in
            let matching = items.filter { $0.reason == reason }
            return matching.isEmpty ? nil : (reason, matching)
        }
    }

    private func reasonTitle(_ reason: CleanupReason) -> String {
        switch reason {
        case .exactDuplicate: "Identical Files"
        case .sameIsbn: "Same ISBN"
        case .possibleDuplicate: "Same Title and Author"
        case .unavailableRecord: "Missing Files"
        }
    }

    private func detail(_ candidate: CleanupCandidate) -> String {
        var parts = [candidate.title]
        if !candidate.duplicateOf.isEmpty { parts.append("duplicate of \(candidate.duplicateOf)") }
        if candidate.available { parts.append(ByteCountFormatter.string(fromByteCount: candidate.size, countStyle: .file)) }
        return parts.joined(separator: " · ")
    }

    private func binding(_ id: Int64) -> Binding<Bool> {
        Binding(get: { chosen.contains(id) }, set: { if $0 { chosen.insert(id) } else { chosen.remove(id) } })
    }
}

// MARK: - Organize

struct OrganizeSheet: View {
    @EnvironmentObject private var store: LibraryStore
    @State private var proposals: [OrganizationProposal]?
    @State private var confirmApply = false
    @State private var confirmUndo = false

    private var moves: [OrganizationProposal] { (proposals ?? []).filter { $0.current != $0.proposed } }
    private var collisions: Int { (proposals ?? []).filter(\.collision).count }

    var body: some View {
        SheetScaffold(
            title: "Organize Files",
            message: "A proposal to arrange books as Author/Title/Title.ext. Nothing moves until you apply it, and the latest run can be undone. Tags and reading status stay in the catalogue."
        ) {
            if proposals != nil {
                Table(moves) {
                    TableColumn("Current Path", value: \.current)
                    TableColumn("Proposed Path") { item in
                        HStack {
                            Text(item.proposed)
                            if item.collision { Chip(text: "Collision", color: .red) }
                        }
                    }
                }
            } else {
                ProgressView()
            }
        } actions: {
            Button("Apply \(moves.count) Moves…") { confirmApply = true }
                .disabled(moves.isEmpty || collisions > 0)
            Button("Undo Last Run…") { confirmUndo = true }
            if collisions > 0 {
                Text("\(collisions) collisions must be resolved first.").foregroundStyle(.red)
            }
        }
        .task { load() }
        .confirmationDialog("Move \(moves.count) files?", isPresented: $confirmApply) {
            Button("Move Files") {
                store.perform({ try $0.applyOrganization() }) { outcome in
                    store.notice = .init(text: "Moved \(outcome.moved) files", isError: false)
                    load()
                }
            }
        } message: {
            Text("Files are renamed inside your bookshelf. You can undo this run afterwards.")
        }
        .confirmationDialog("Undo the latest organization run?", isPresented: $confirmUndo) {
            Button("Move Files Back") {
                store.perform({ try $0.undoOrganization() }) { outcome in
                    store.notice = .init(text: "Moved \(outcome.moved) files back", isError: false)
                    load()
                }
            }
        }
    }

    private func load() {
        store.perform({ try $0.organizationPreview() }) { proposals = $0 }
    }
}

extension OrganizationProposal: Identifiable {}

// MARK: - Online review

struct OnlineReviewSheet: View {
    @EnvironmentObject private var store: LibraryStore
    @State private var candidates: [OnlineCandidate]?
    /// At most one candidate per book.
    @State private var chosen: [Int64: Int64] = [:]

    var body: some View {
        SheetScaffold(
            title: "Review Online Matches",
            message: "Open Library searches are fuzzy. Pick at most one match per book; chosen values are written into the catalogue and the book file."
        ) {
            if let candidates {
                if candidates.isEmpty {
                    ContentUnavailableView("No Matches to Review", systemImage: "globe", description: Text("Use Fetch Online Metadata, or search from a book's details."))
                } else {
                    List {
                        ForEach(byBook(candidates), id: \.0) { bookId, items in
                            Section(items.first?.bookTitle ?? "") {
                                ForEach(items, id: \.id) { candidate in
                                    Toggle(isOn: binding(book: bookId, candidate: candidate.id)) {
                                        VStack(alignment: .leading, spacing: 2) {
                                            Text(candidate.title).fontWeight(.medium)
                                            Text(summary(candidate)).font(.caption).foregroundStyle(.secondary)
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            } else {
                ProgressView()
            }
        } actions: {
            Button("Apply \(chosen.count) Matches") {
                store.perform({ [chosen] in try $0.applyOnlineMetadata(candidateIds: Array(chosen.values)) }) { outcome in
                    var text = "Applied \(outcome.applied) matches"
                    if !outcome.notWritten.isEmpty { text += "; \(outcome.notWritten.count) files could not be updated" }
                    store.notice = .init(text: text, isError: !outcome.notWritten.isEmpty)
                    chosen = [:]
                    load()
                }
            }
            .disabled(chosen.isEmpty)
        }
        .task { load() }
    }

    private func load() {
        store.perform({ try $0.onlineCandidates() }) { candidates = $0 }
    }

    private func byBook(_ items: [OnlineCandidate]) -> [(Int64, [OnlineCandidate])] {
        var order: [Int64] = []
        var groups: [Int64: [OnlineCandidate]] = [:]
        for item in items {
            if groups[item.bookId] == nil { order.append(item.bookId) }
            groups[item.bookId, default: []].append(item)
        }
        return order.map { ($0, groups[$0]!) }
    }

    private func summary(_ candidate: OnlineCandidate) -> String {
        [candidate.author, candidate.publisher, candidate.publishedAt, candidate.isbn, candidate.language]
            .filter { !$0.isEmpty }
            .joined(separator: " · ")
    }

    private func binding(book: Int64, candidate: Int64) -> Binding<Bool> {
        Binding(
            get: { chosen[book] == candidate },
            set: { chosen[book] = $0 ? candidate : (chosen[book] == candidate ? nil : chosen[book]) }
        )
    }
}
