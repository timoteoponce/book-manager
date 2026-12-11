import AppKit
import Foundation
import PDFKit

/// Sidebar scopes. Each maps onto one `BookFilter` field.
enum Scope: Hashable {
    case all
    case untagged
    case tag(String)
    case status(String)
    case format(String)

    var title: String {
        switch self {
        case .all: "All Books"
        case .untagged: "Untagged"
        case .tag(let name): name
        case .status(let status): Status.label(status)
        case .format(let format): format.uppercased()
        }
    }
}

enum Status {
    static let all = ["unread", "reading", "finished", "paused"]
    static let unset = "__none__"

    static func label(_ status: String) -> String {
        switch status {
        case "": "Not set"
        case unset: "No Status"
        default: status.prefix(1).uppercased() + status.dropFirst()
        }
    }
}

/// Bridges Rust events (delivered on worker threads) to the main actor.
final class EventRelay: LibraryObserver, @unchecked Sendable {
    weak var store: LibraryStore?

    func onEvent(event: LibraryEvent) {
        // The main queue is FIFO; separate `Task`s are not, and a JobFinished overtaking
        // its JobStarted would leave the UI showing a job that already ended.
        DispatchQueue.main.async { [weak store] in
            MainActor.assumeIsolated { store?.handle(event) }
        }
    }
}

/// Everything the UI shows. All Rust calls block, so they run off the main thread.
@MainActor
final class LibraryStore: ObservableObject {
    static let rootKey = "libraryRoot"

    @Published private(set) var library: BookLibrary?
    @Published private(set) var openError: String?
    @Published private(set) var books: [Book] = []
    @Published private(set) var tags: [TagCount] = []
    @Published private(set) var formats: [String] = []
    @Published private(set) var totalBooks = 0
    @Published var scope: Scope = .all { didSet { reload() } }
    @Published var query = "" { didSet { scheduleSearch() } }
    @Published var selection: Set<Int64> = []
    @Published private(set) var job: JobProgress?
    @Published private(set) var runningJob: Job?
    /// Files waiting for the Add Books review sheet.
    @Published var pendingImport: [URL]?
    /// A short message for the status bar; errors stay until dismissed.
    @Published var notice: Notice?

    struct Notice: Identifiable, Equatable {
        let id = UUID()
        let text: String
        let isError: Bool
    }

    private let relay = EventRelay()
    private var searchTask: Task<Void, Never>?
    private var reloadGeneration = 0
    let covers = CoverCache()

    init() {
        relay.store = self
        if let root = UserDefaults.standard.string(forKey: Self.rootKey) {
            open(root: root, syncAfterOpening: true)
        }
    }

    // MARK: Opening

    func open(root: String, syncAfterOpening: Bool) {
        library?.setObserver(observer: nil)
        library = nil
        books = []
        tags = []
        selection = []
        covers.removeAll()
        openError = nil
        let relay = self.relay
        Task {
            do {
                let library = try await offMain { try BookLibrary.open(root: root) }
                library.setObserver(observer: relay)
                UserDefaults.standard.set(root, forKey: Self.rootKey)
                self.library = library
                self.covers.library = library
                self.reload()
                if syncAfterOpening { self.sync() }
            } catch {
                self.openError = describe(error)
            }
        }
    }

    func closeLibrary() {
        library?.setObserver(observer: nil)
        library = nil
        covers.library = nil
        UserDefaults.standard.removeObject(forKey: Self.rootKey)
    }

    // MARK: Loading

    var filter: BookFilter {
        var filter = BookFilter(query: query, format: "", status: "", tag: "")
        switch scope {
        case .all: break
        case .untagged: filter.tag = "__none__"
        case .tag(let name): filter.tag = name
        case .status(let status): filter.status = status
        case .format(let format): filter.format = format
        }
        return filter
    }

    /// Reload books, tags and formats. Results of a superseded reload are dropped.
    func reload() {
        guard let library else { return }
        reloadGeneration += 1
        let generation = reloadGeneration
        let filter = self.filter
        Task {
            do {
                let (books, tags, all) = try await offMain {
                    let all = try library.books(filter: BookFilter(query: "", format: "", status: "", tag: ""))
                    return (try library.books(filter: filter), try library.tags(), all)
                }
                guard generation == self.reloadGeneration else { return }
                self.books = books
                self.tags = tags
                self.totalBooks = all.count
                self.formats = Array(Set(all.map(\.format))).sorted()
                let visible = Set(books.map(\.id))
                self.selection.formIntersection(visible)
            } catch {
                self.report(error)
            }
        }
    }

    private func scheduleSearch() {
        searchTask?.cancel()
        searchTask = Task {
            try? await Task.sleep(for: .milliseconds(200))
            if !Task.isCancelled { reload() }
        }
    }

    func handle(_ event: LibraryEvent) {
        switch event {
        case .jobStarted(let job):
            runningJob = job
            self.job = nil
        case .jobProgress(let progress):
            self.job = progress
        case .jobFinished(_, let error):
            runningJob = nil
            job = nil
            if let error { notice = Notice(text: error, isError: true) }
        case .catalogChanged:
            covers.removeAll()
            reload()
        }
    }

    // MARK: Actions

    /// Run a library call off the main thread, reporting failures in the status bar.
    func perform<T>(_ work: @escaping @Sendable (BookLibrary) throws -> T, then done: @escaping (T) -> Void = { _ in }) {
        perform(work, failed: { _ in }, then: done)
    }

    /// Like `perform`, and also tells the caller about a failure (for errors shown in a sheet).
    func perform<T>(
        _ work: @escaping @Sendable (BookLibrary) throws -> T,
        failed: @escaping (Error) -> Void,
        then done: @escaping (T) -> Void
    ) {
        guard let library else { return }
        Task {
            do {
                done(try await offMain { try work(library) })
            } catch {
                report(error)
                failed(error)
            }
            // Belt and braces: never show a job the core is no longer running.
            if runningJob != nil, library.currentJob() == nil { runningJob = nil; job = nil }
        }
    }

    func sync() {
        perform({ try $0.sync() }) { result in
            var parts = ["\(result.indexed) books indexed"]
            if result.renamed > 0 { parts.append("\(result.renamed) renamed") }
            if result.unavailable > 0 { parts.append("\(result.unavailable) unavailable") }
            self.notice = Notice(text: parts.joined(separator: ", "), isError: false)
        }
    }

    func refreshMetadata() {
        perform({ try $0.refreshMetadata() }) { result in
            let failed = result.failed > 0 ? ", \(result.failed) not written" : ""
            self.notice = Notice(text: "Metadata refreshed for \(result.refreshed) books\(failed)", isError: false)
        }
    }

    func save(_ id: Int64, update: BookUpdate, then done: @escaping () -> Void = {}) {
        perform({ try $0.updateBook(id: id, update: update) }) { _ in
            self.reload()
            done()
        }
    }

    func bulkTag(_ ids: Set<Int64>, add: [String], remove: [String]) {
        perform({ try $0.bulkTag(ids: Array(ids), add: add, remove: remove) }) { changed in
            self.notice = Notice(text: "Updated tags on \(changed) books", isError: false)
            self.reload()
        }
    }

    func delete(_ ids: Set<Int64>) {
        perform({ try $0.deleteBooks(ids: Array(ids)) }) { outcome in
            self.selection.subtract(ids)
            self.notice = Notice(text: "Moved \(outcome.movedToTrash) books to the trash", isError: false)
        }
    }

    func openBook(_ id: Int64) {
        perform({ try $0.bookFile(id: id) }) { path in
            NSWorkspace.shared.open(URL(fileURLWithPath: path))
        }
    }

    func reveal(_ ids: Set<Int64>) {
        let ids = Array(ids)
        perform({ library in try ids.map { try library.bookFile(id: $0) } }) { paths in
            NSWorkspace.shared.activateFileViewerSelecting(paths.map { URL(fileURLWithPath: $0) })
        }
    }

    func report(_ error: Error) {
        notice = Notice(text: describe(error), isError: true)
    }
}

func describe(_ error: Error) -> String {
    if let error = error as? LibraryError {
        switch error {
        case .Busy(let message), .Conflict(let message), .NotFound(let message), .Invalid(let message),
             .Network(let message), .Failed(let message):
            return message
        case .Locked:
            return "This bookshelf is open in another Book Manager window or process. Quit it and try again."
        }
    }
    return error.localizedDescription
}

/// Runs blocking work on a background thread.
func offMain<T>(_ work: @escaping @Sendable () throws -> T) async throws -> T {
    try await withCheckedThrowingContinuation { continuation in
        DispatchQueue.global(qos: .userInitiated).async {
            continuation.resume(with: Result { try work() })
        }
    }
}

/// Cover images, cached in memory. PDF covers are rendered with PDFKit the first time,
/// stored by the core under .book-manager/covers, and reused until the file changes.
@MainActor
final class CoverCache {
    var library: BookLibrary?
    private var images: [Int64: NSImage] = [:]
    private var missing: Set<Int64> = []
    private var loading: [Int64: Task<NSImage?, Never>] = [:]
    /// PDF rendering is memory hungry; keep it to a few at a time.
    private let renderLimit = AsyncLimiter(limit: 3)

    func removeAll() {
        images.removeAll()
        missing.removeAll()
        loading.removeAll()
    }

    func cached(_ id: Int64) -> NSImage? { images[id] }

    func image(for book: Book) async -> NSImage? {
        if let image = images[book.id] { return image }
        if missing.contains(book.id) || !book.available { return nil }
        if let task = loading[book.id] { return await task.value }
        guard let library else { return nil }
        let limiter = renderLimit
        let task = Task<NSImage?, Never> {
            let data: Data? = await Task.detached(priority: .utility) {
                if let cover = try? library.cover(id: book.id) { return cover.bytes }
                guard book.format == "pdf" else { return nil }
                await limiter.acquire()
                defer { Task { await limiter.release() } }
                if let path = try? library.bookFile(id: book.id), let jpeg = renderFirstPage(path) {
                    try? library.storeCover(id: book.id, bytes: jpeg)
                    return jpeg
                }
                return (try? library.embeddedPdfCover(id: book.id))?.bytes
            }.value
            return data.flatMap(NSImage.init(data:))
        }
        loading[book.id] = task
        let image = await task.value
        loading[book.id] = nil
        if let image { images[book.id] = image } else { missing.insert(book.id) }
        return image
    }
}

/// Render page 1 of a PDF as a JPEG roughly the size a cover is shown at.
func renderFirstPage(_ path: String) -> Data? {
    guard let document = PDFDocument(url: URL(fileURLWithPath: path)), let page = document.page(at: 0) else { return nil }
    let thumbnail = page.thumbnail(of: CGSize(width: 360, height: 520), for: .cropBox)
    guard let tiff = thumbnail.tiffRepresentation, let bitmap = NSBitmapImageRep(data: tiff) else { return nil }
    return bitmap.representation(using: .jpeg, properties: [.compressionFactor: 0.8])
}

actor AsyncLimiter {
    private let limit: Int
    private var running = 0
    private var waiting: [CheckedContinuation<Void, Never>] = []

    init(limit: Int) { self.limit = limit }

    func acquire() async {
        if running < limit {
            running += 1
            return
        }
        await withCheckedContinuation { waiting.append($0) }
    }

    func release() {
        if waiting.isEmpty {
            running -= 1
        } else {
            waiting.removeFirst().resume()
        }
    }
}

/// Tag text helpers, matching the core's normalisation for display purposes.
enum Tags {
    static func split(_ text: String) -> [String] {
        var seen = Set<String>()
        return text.split(separator: ",").compactMap { part in
            let tag = part.split(whereSeparator: \.isWhitespace).joined(separator: " ")
            guard !tag.isEmpty, seen.insert(tag.lowercased()).inserted else { return nil }
            return tag
        }
    }

    static func join(_ tags: [String]) -> String { tags.joined(separator: ", ") }
}
