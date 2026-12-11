import AppKit
import SwiftUI

@main
struct PJBooksApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var delegate
    @StateObject private var store = LibraryStore()

    var body: some Scene {
        // A single window: the core allows one open library per process anyway.
        Window("PJ-books", id: "main") {
            ContentView()
                .environmentObject(store)
                .onAppear {
                    // Files opened with the app (Finder Open With, the Dock, `open -a`)
                    // go to the Add Books review; nothing is copied without it.
                    delegate.onOpen = { [weak store] urls in
                        guard let store, store.library != nil, store.runningJob == nil else { return }
                        store.pendingImport = urls
                    }
                }
                .frame(minWidth: 900, minHeight: 560)
        }
        .defaultSize(width: 1320, height: 860)
        .commands {
            CommandGroup(replacing: .newItem) {
                Button("Add Books…") { chooseBooksToAdd(store) }
                    .keyboardShortcut("n")
                    .disabled(store.library == nil || store.runningJob != nil)
                Button("Open Bookshelf…") { chooseFolder(store) }
                    .keyboardShortcut("o")
            }
            CommandMenu("Library") {
                Button("Sync") { store.sync() }
                    .keyboardShortcut("r")
                    .disabled(store.library == nil || store.runningJob != nil)
                Button("Refresh Metadata from Files") { store.refreshMetadata() }
                    .disabled(store.library == nil || store.runningJob != nil)
                Divider()
                Button("Open Book") { store.selection.forEach(store.openBook) }
                    .keyboardShortcut(.downArrow)
                    .disabled(store.selection.isEmpty)
                Button("Show in Finder") { store.reveal(store.selection) }
                    .keyboardShortcut("r", modifiers: [.command, .shift])
                    .disabled(store.selection.isEmpty)
            }
        }
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate {
    /// Files opened before the window exists wait here.
    private var waiting: [URL] = []
    var onOpen: (([URL]) -> Void)? {
        didSet {
            if let onOpen, !waiting.isEmpty { onOpen(waiting); waiting = [] }
        }
    }

    func application(_ application: NSApplication, open urls: [URL]) {
        let books = urls.filter { $0.isFileURL && bookExtensions.contains($0.pathExtension.lowercased()) }
        guard !books.isEmpty else { return }
        if let onOpen { onOpen(books) } else { waiting += books }
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        // Launched as a bare executable (swift run) there is no bundle to make us a
        // regular app; do it explicitly so the window comes to the front with a menu bar.
        NSApp.setActivationPolicy(.regular)
        NSApp.activate(ignoringOtherApps: true)
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { true }
}

@MainActor
func chooseFolder(_ store: LibraryStore) {
    let panel = NSOpenPanel()
    panel.canChooseDirectories = true
    panel.canChooseFiles = false
    panel.allowsMultipleSelection = false
    panel.prompt = "Use as Bookshelf"
    panel.message = "Choose the folder that holds your books. Nothing is moved; the catalogue is kept in a .book-manager folder inside it."
    if panel.runModal() == .OK, let url = panel.url {
        store.open(root: url.path, syncAfterOpening: true)
    }
}
