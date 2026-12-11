import AppKit
import SwiftUI

struct BookGridView: View {
    @EnvironmentObject private var store: LibraryStore
    @State private var anchor: Int64?

    private let columns = [GridItem(.adaptive(minimum: 150, maximum: 190), spacing: 20, alignment: .top)]

    var body: some View {
        ScrollView {
            LazyVGrid(columns: columns, spacing: 24) {
                ForEach(store.books, id: \.id) { book in
                    BookCard(book: book, selected: store.selection.contains(book.id))
                        .onTapGesture(count: 2) { if book.available { store.openBook(book.id) } }
                        .simultaneousGesture(TapGesture().onEnded { select(book.id) })
                        .contextMenu { BookContextMenu(book: book) }
                }
            }
            .padding(20)
        }
        .background(Color(nsColor: .textBackgroundColor))
        .onTapGesture { store.selection = [] }
    }

    /// Finder-style selection: click, ⌘-click toggles, ⇧-click extends a range.
    private func select(_ id: Int64) {
        let modifiers = NSEvent.modifierFlags
        if modifiers.contains(.command) {
            if store.selection.contains(id) { store.selection.remove(id) } else { store.selection.insert(id) }
            anchor = id
        } else if modifiers.contains(.shift), let anchor,
                  let from = store.books.firstIndex(where: { $0.id == anchor }),
                  let to = store.books.firstIndex(where: { $0.id == id }) {
            store.selection.formUnion(store.books[min(from, to)...max(from, to)].map(\.id))
        } else {
            store.selection = [id]
            anchor = id
        }
    }
}

struct BookCard: View {
    @EnvironmentObject private var store: LibraryStore
    let book: Book
    let selected: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            CoverView(book: book)
                .frame(height: 220)
                .frame(maxWidth: .infinity)
                .padding(4)
                .background(RoundedRectangle(cornerRadius: 8).fill(selected ? Color.accentColor.opacity(0.25) : .clear))
                .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(selected ? Color.accentColor : .clear, lineWidth: 2))
            Text(book.title)
                .font(.callout.weight(.medium))
                .lineLimit(2)
            Text(book.author.isEmpty ? " " : book.author)
                .font(.caption)
                .foregroundStyle(.secondary)
                .lineLimit(1)
            if !book.tags.isEmpty || !book.status.isEmpty || !book.available || book.editions > 0 {
                TagChips(book: book)
            }
        }
        .contentShape(Rectangle())
        .opacity(book.available ? 1 : 0.5)
        .help(book.path)
    }
}

struct TagChips: View {
    let book: Book

    var body: some View {
        HStack(spacing: 4) {
            if !book.available {
                Chip(text: "Unavailable", color: .orange)
            }
            if book.editions > 0 {
                Chip(text: "+\(book.editions) \(book.editions == 1 ? "edition" : "editions")", color: .purple)
                    .help("Other files of this book are linked to it; see the inspector")
            }
            if !book.status.isEmpty {
                Chip(text: Status.label(book.status), color: .blue)
            }
            ForEach(Tags.split(book.tags).prefix(3), id: \.self) { tag in
                Chip(text: tag, color: .secondary)
            }
        }
        .lineLimit(1)
    }
}

struct Chip: View {
    let text: String
    let color: Color

    var body: some View {
        Text(text)
            .font(.caption2)
            .padding(.horizontal, 6)
            .padding(.vertical, 2)
            .background(Capsule().fill(color.opacity(0.15)))
            .foregroundStyle(color == .secondary ? .secondary : color)
    }
}

struct CoverView: View {
    @EnvironmentObject private var store: LibraryStore
    let book: Book
    @State private var image: NSImage?
    @State private var loaded = false

    var body: some View {
        ZStack {
            if let image = image ?? store.covers.cached(book.id) {
                Image(nsImage: image)
                    .resizable()
                    .aspectRatio(contentMode: .fit)
                    .clipShape(RoundedRectangle(cornerRadius: 3))
                    .shadow(color: .black.opacity(0.25), radius: 3, y: 2)
            } else {
                placeholder
            }
        }
        .task(id: book.id) {
            image = await store.covers.image(for: book)
            loaded = true
        }
    }

    private var placeholder: some View {
        RoundedRectangle(cornerRadius: 3)
            .fill(LinearGradient(colors: [tint.opacity(0.55), tint.opacity(0.3)], startPoint: .top, endPoint: .bottom))
            .aspectRatio(2 / 3, contentMode: .fit)
            .overlay(alignment: .bottomLeading) {
                VStack(alignment: .leading, spacing: 4) {
                    Text(book.title).font(.caption.weight(.semibold)).lineLimit(4)
                    Text(book.format.uppercased()).font(.caption2).opacity(0.7)
                }
                .foregroundStyle(.white)
                .padding(8)
            }
            .opacity(loaded ? 1 : 0.6)
    }

    /// A stable colour per book so placeholders are distinguishable.
    private var tint: Color {
        let hues: [Color] = [.indigo, .teal, .brown, .purple, .blue, .green, .orange, .pink]
        return hues[Int(book.id.magnitude % UInt64(hues.count))]
    }
}

struct BookContextMenu: View {
    @EnvironmentObject private var store: LibraryStore
    let book: Book

    /// Context-menu actions apply to the whole selection when the book is part of it.
    private var targets: Set<Int64> {
        store.selection.contains(book.id) ? store.selection : [book.id]
    }

    var body: some View {
        Button("Open") { store.openBook(book.id) }.disabled(!book.available)
        Button("Show in Finder") { store.reveal(targets) }.disabled(!book.available)
        Divider()
        Menu("Reading Status") {
            ForEach(Status.all, id: \.self) { status in
                Button(Status.label(status)) { setStatus(status) }
            }
            Divider()
            Button("Not Set") { setStatus("") }
        }
        if !store.tags.isEmpty {
            Menu("Add Tag") {
                ForEach(store.tags, id: \.name) { tag in
                    Button(tag.name) { store.bulkTag(targets, add: [tag.name], remove: []) }
                }
            }
        }
    }

    private func setStatus(_ status: String) {
        for id in targets {
            guard let book = store.books.first(where: { $0.id == id }) else { continue }
            store.save(id, update: BookUpdate(status: status, tags: book.tags, notes: book.notes))
        }
    }
}

struct BookTableView: View {
    @EnvironmentObject private var store: LibraryStore
    @State private var order = [KeyPathComparator(\Book.title, comparator: .localizedStandard)]

    var body: some View {
        Table(sorted, selection: $store.selection, sortOrder: $order) {
            TableColumn("Title", value: \.title, comparator: .localizedStandard)
                .width(min: 180, ideal: 320)
            TableColumn("Author", value: \.author, comparator: .localizedStandard)
                .width(min: 100, ideal: 160)
            TableColumn("Series", value: \.series, comparator: .localizedStandard) { book in
                Text(book.series.isEmpty ? "" : "\(book.series) \(book.seriesIndex.isEmpty ? "" : "#\(book.seriesIndex)")")
            }
            TableColumn("Tags", value: \.tags) { book in Text(book.tags).foregroundStyle(.secondary) }
            TableColumn("Status", value: \.status) { book in Text(book.status.isEmpty ? "" : Status.label(book.status)) }
                .width(70)
            TableColumn("Format", value: \.format) { book in Text(book.format.uppercased()) }
                .width(55)
            TableColumn("Size", value: \.size) { book in
                Text(ByteCountFormatter.string(fromByteCount: book.size, countStyle: .file)).monospacedDigit()
            }
            .width(70)
            TableColumn("Folder", value: \.folder, comparator: .localizedStandard) { book in
                Text(book.folder).foregroundStyle(.secondary)
            }
        }
        .contextMenu(forSelectionType: Int64.self) { ids in
            if let id = ids.first, let book = store.books.first(where: { $0.id == id }) {
                BookContextMenu(book: book)
            }
        } primaryAction: { ids in
            ids.forEach(store.openBook)
        }
    }

    private var sorted: [Book] { store.books.sorted(using: order) }
}
extension Book: Identifiable {}
