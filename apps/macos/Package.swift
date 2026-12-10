// swift-tools-version: 5.10
//
// The Bookshelf macOS app. Built by scripts/build-macos.sh, which first compiles the
// Rust core into build/lib/libbook_manager_ffi.a and generates the UniFFI bindings
// into Sources/BookManagerFFI and Sources/Bookshelf/Generated.
import Foundation
import PackageDescription

let repository = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
let rustLibraries = repository.appendingPathComponent("build/lib").path

let package = Package(
    name: "Bookshelf",
    platforms: [.macOS(.v14)],
    products: [.executable(name: "Bookshelf", targets: ["Bookshelf"])],
    targets: [
        // Generated C header + module map for the Rust static library.
        .systemLibrary(name: "book_manager_ffiFFI", path: "Sources/BookManagerFFI"),
        // The app, including the generated Swift bindings in Generated/ (one module, because
        // UniFFI emits some declarations, such as the error enum, with internal access).
        .executableTarget(
            name: "Bookshelf",
            dependencies: ["book_manager_ffiFFI"],
            path: "Sources/Bookshelf",
            linkerSettings: [
                .unsafeFlags(["-L", rustLibraries]),
                .linkedFramework("Security"),
                .linkedFramework("SystemConfiguration"),
            ]
        ),
    ]
)
