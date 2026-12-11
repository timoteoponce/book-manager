import AppKit
import SwiftUI
import UniformTypeIdentifiers

/// File extensions the core indexes (crates/core/src/sync.rs SUPPORTED_EXTENSIONS).
let bookExtensions = ["azw", "azw3", "cb7", "cbr", "cbz", "epub", "fb2", "mobi", "pdf", "txt"]

/// Ask for files to add, then hand them to the review sheet.
@MainActor
func chooseBooksToAdd(_ store: LibraryStore) {
    let panel = NSOpenPanel()
    panel.canChooseFiles = true
    panel.canChooseDirectories = false
    panel.allowsMultipleSelection = true
    panel.allowedContentTypes = bookExtensions.compactMap { UTType(filenameExtension: $0) }
    panel.prompt = "Review"
    panel.message = "Choose books to add. They are copied into your bookshelf; the originals stay where they are."
    if panel.runModal() == .OK, !panel.urls.isEmpty {
        store.pendingImport = panel.urls
    }
}

/// One proposed book, with the user's edits.
private struct ImportRow: Identifiable {
    var id: String { proposal.source }
    let proposal: ImportProposal
    var include: Bool
    var folder: String
    var filename: String
    var tags: String

    init(_ proposal: ImportProposal) {
        self.proposal = proposal
        include = proposal.problem.isEmpty && proposal.duplicateOf == nil
        folder = proposal.folder
        filename = proposal.filename
        tags = proposal.tags
    }

    var addable: Bool { proposal.problem.isEmpty && proposal.duplicateOf == nil }
}

struct AddBooksSheet: View {
    @EnvironmentObject private var store: LibraryStore
    @Environment(\.dismiss) private var dismiss
    let urls: [URL]
    @State private var rows: [ImportRow]?
    @State private var folders: [String] = []
    @State private var adding = false
    @State private var error: String?

    private var chosen: [ImportRow] { (rows ?? []).filter { $0.include && $0.addable } }

    var body: some View {
        SheetScaffold(
            title: "Add Books",
            message: "Each book is placed next to its series or other books by the same author, named Author - Title, and given the tags those books share. Change anything before adding. Files are copied; the originals are not touched."
        ) {
            if let rows {
                List {
                    ForEach(rows.indices, id: \.self) { index in
                        ImportRowView(row: binding(index), folders: folders)
                            .padding(.vertical, 4)
                    }
                }
            } else {
                ProgressView("Reading \(urls.count) files…").frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        } actions: {
            Button(adding ? "Adding…" : "Add \(chosen.count) \(chosen.count == 1 ? "Book" : "Books")") { add() }
                .keyboardShortcut(.defaultAction)
                .disabled(chosen.isEmpty || adding)
            if adding { ProgressView().controlSize(.small) }
            if let error { Text(error).foregroundStyle(.red).lineLimit(2) }
        }
        .task { load() }
    }

    private func binding(_ index: Int) -> Binding<ImportRow> {
        Binding(get: { rows![index] }, set: { rows![index] = $0 })
    }

    private func load() {
        let paths = urls.map(\.path)
        store.perform({ library in (try library.importPreview(sources: paths), try library.folders()) }) { result in
            rows = result.0.map(ImportRow.init)
            folders = result.1.filter { $0 != "." }
        }
    }

    private func add() {
        let items = chosen.map {
            ImportItem(
                source: $0.proposal.source,
                folder: $0.folder.trimmingCharacters(in: .whitespaces).trimmingCharacters(in: CharacterSet(charactersIn: "/")),
                filename: $0.filename.trimmingCharacters(in: .whitespaces),
                tags: $0.tags
            )
        }
        adding = true
        error = nil
        store.perform({ try $0.importBooks(items: items) }, failed: { adding = false; error = describe($0) }, then: { outcome in
            adding = false
            var text = "Added \(outcome.imported) \(outcome.imported == 1 ? "book" : "books")"
            if !outcome.skipped.isEmpty { text += "; \(outcome.skipped.count) already on the shelf" }
            store.notice = .init(text: text, isError: false)
            store.scope = .all
            store.selection = Set(outcome.added)
            dismiss()
        })
    }
}

private struct ImportRowView: View {
    @Binding var row: ImportRow
    let folders: [String]

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            Toggle("", isOn: $row.include)
                .labelsHidden()
                .disabled(!row.addable)
            VStack(alignment: .leading, spacing: 6) {
                HStack(spacing: 6) {
                    Text(row.proposal.title.isEmpty ? URL(fileURLWithPath: row.proposal.source).lastPathComponent : row.proposal.title)
                        .fontWeight(.medium)
                        .lineLimit(1)
                    if !row.proposal.author.isEmpty {
                        Text(row.proposal.author).foregroundStyle(.secondary).lineLimit(1)
                    }
                    if !row.proposal.format.isEmpty { Chip(text: row.proposal.format.uppercased(), color: .secondary) }
                    if row.proposal.duplicateOf != nil {
                        Chip(text: "Already on the shelf", color: .orange)
                            .help("Same contents as “\(row.proposal.duplicateTitle)”. It will be skipped.")
                    }
                }
                if !row.proposal.problem.isEmpty {
                    Text(row.proposal.problem).font(.caption).foregroundStyle(.red)
                } else if row.addable {
                    Grid(alignment: .leading, horizontalSpacing: 8, verticalSpacing: 6) {
                        GridRow {
                            Text("Folder").foregroundStyle(.secondary)
                            HStack(spacing: 4) {
                                TextField("Folder", text: $row.folder)
                                Menu {
                                    Button("Bookshelf Root") { row.folder = "." }
                                    Divider()
                                    ForEach(folders, id: \.self) { folder in
                                        Button(folder) { row.folder = folder }
                                    }
                                } label: {
                                    Image(systemName: "folder")
                                }
                                .menuStyle(.borderlessButton)
                                .fixedSize()
                                .help("Choose an existing folder, or type a new one")
                            }
                        }
                        GridRow {
                            Text("File name").foregroundStyle(.secondary)
                            TextField("File name", text: $row.filename)
                        }
                        GridRow {
                            Text("Tags").foregroundStyle(.secondary)
                            TextField("Comma-separated tags", text: $row.tags)
                        }
                    }
                    .font(.callout)
                    .textFieldStyle(.roundedBorder)
                    Text(row.proposal.reason.prefix(1).uppercased() + row.proposal.reason.dropFirst())
                        .font(.caption)
                        .foregroundStyle(.tertiary)
                }
            }
        }
        .opacity(row.addable ? 1 : 0.6)
    }
}
