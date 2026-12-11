# AGENTS.md

Guidance for AI agents and new contributors working on Book Manager.

Read this before changing code. Several constraints below are non-obvious, and
breaking them causes silent data corruption.

## What this project is

A catalogue for an existing bookshelf, indexed in place. An OS-independent Rust core
(`crates/core`) does all the work; native apps sit on top through UniFFI bindings.
The first app is **PJ-books**, a SwiftUI macOS app in `apps/macos`. The original Go
web app is kept in `legacy/` until the native apps fully replace it.

Design rules the project must not violate:

- **The filesystem is the source of truth.** SQLite is an index plus the few things
  files cannot hold (status, tags, notes, applied online metadata).
- **Never move, rename, or delete a book without explicit user confirmation.**
- **Never silently overwrite user metadata.** Online metadata is review-first.
- **Never make network calls implicitly.** Only the two explicit Open Library actions.
- **Everything lives in this repository**, and every build product goes under `build/`.

## Layout

```
Cargo.toml                 workspace (edition 2024)
rust-toolchain.toml        Rust 1.100 + macOS targets
mise.toml                  tool pins; CARGO_TARGET_DIR=build/cargo; tasks
crates/core                book-manager-core: the whole application logic
crates/core/tests          integration tests (sync_and_catalog, metadata_files, destructive, import, duplicates)
crates/ffi                 UniFFI layer: type conversion only, no logic
crates/uniffi-bindgen      the bindgen binary, so the generator version matches the runtime
crates/cli                 `bm` tool: sync/books/tags/refresh + compare/extract parity checks
apps/macos                 SwiftPM package for PJ-books.app
scripts/build-macos.sh     Rust staticlib -> bindings -> swift build -> .app bundle
scripts/install-macos.sh   builds, then installs into ~/Applications (mise run install)
scripts/clean.sh           removes build/, generated bindings, stray build outputs
scripts/make-icon.swift    draws the app icon into apps/macos/Resources/AppIcon.icns
.github/workflows/macos.yml  workflow_dispatch build, uploads the zipped app
legacy/                    Go web app (main.go, web/index.html), unchanged behaviour
```

## Build and test

```sh
cargo test --workspace                 # or: mise run test
scripts/build-macos.sh                 # or: mise run app  -> build/PJ-books.app
DEBUG=1 scripts/build-macos.sh         # debug Rust + Swift
UNIVERSAL=1 scripts/build-macos.sh     # arm64 + x86_64 (rustup target add x86_64-apple-darwin)
scripts/clean.sh                       # or: mise run clean
cargo fmt --all && cargo clippy --workspace --all-targets
```

### Toolchain notes

1. **Set `CARGO_TARGET_DIR=build/cargo`.** mise does it; the build script defaults
   to it. A stray `target/` is garbage, and `clean.sh` removes it.
2. **No Xcode project.** The machine has only the Command Line Tools. SwiftPM builds
   the app; the script assembles the bundle and ad-hoc signs it. Do not add an
   `.xcodeproj` or XcodeGen without asking.
3. **Generated bindings are not committed.** `build-macos.sh` writes
   `apps/macos/Sources/BookManagerFFI/{book_manager_ffiFFI.h,module.modulemap}` and
   `apps/macos/Sources/PJBooks/Generated/book_manager_ffi.swift`. Rerun it after
   changing `crates/ffi`. The modulemap gets a `link "book_manager_ffi"` line added.
4. **Bindings are generated from the host-arch dylib** (`crate-type` includes
   `cdylib` for that reason). The app links the `staticlib`, `lipo`'d for universal
   builds into `build/lib/`.
5. **Release builds matter for real libraries.** SHA-256 in a debug build is very
   slow; a first sync of ~13 GB looks hung in a debug app.
6. **mise:** a bare `mise exec --` fails on the maintainer's machine (the global
   config pins an unavailable Java). Name the tool: `mise exec go@1.24 -- ...`.
7. **Legacy Go:** `github.com/pdfcpu/pdfcpu` must stay at `v0.11.1` (newer needs
   Go >= 1.25). Run `GOTOOLCHAIN=local` with `go mod tidy`. Build with
   `CGO_ENABLED=0` from `legacy/`.

### Rust dependencies

rusqlite (bundled SQLite), zip, quick-xml, lopdf (PDF read and incremental write),
ureq + rustls with ring and webpki roots (Open Library only), sha2, regex, walkdir,
time, serde/serde_json, thiserror, tempfile; uniffi in `crates/ffi`. All are pure
Rust apart from bundled SQLite and ring's C/assembly, so nothing depends on system
libraries. Discuss new dependencies before adding them.

## Architecture

### Library, locking, jobs

`Library::open(root, db_path)` canonicalizes the root, opens or creates
`<root>/.book-manager/catalog.sqlite`, and takes an **exclusive lock on
`.book-manager/lock` for its whole lifetime**. A second open, in any process, fails
with `Error::Locked`. The legacy Go app does **not** take this lock: never run both
against one library.

File-changing jobs (sync, metadata refresh, online fetch and apply, delete, trash
restore and purge, cleanup, organize and undo) take one in-process job mutex with
`try_lock`; a second job gets `Error::Busy` immediately instead of queueing. Reads and
catalogue-only edits (`update_book`, `bulk_tag`) take no job lock. SQLite runs in
WAL mode with a 10 s busy timeout. `PRAGMA user_version` is `SCHEMA_VERSION` (1); a
newer catalogue is refused rather than downgraded.

Progress goes to the `Observer` as `Event`s (`JobStarted`, `JobProgress`,
`JobFinished`, `CatalogChanged`) on the worker thread. Sync reports `total = 0`
(unknown) with a running count. `current_job()` is the pollable equivalent.

### Sync

`sync_locked` walks the root in sorted order, skipping `.book-manager`. The skip is
**load-bearing**: indexing `.book-manager/trash/` made deleted books reappear,
created nested trash paths, and re-hashed ~12 GB per scan. After committing, rows
whose path starts with `.book-manager/` are deleted in case an old catalogue has them.

Change detection is `(size, modified_at)`. **`modified_at` must be byte-identical to
Go's RFC3339Nano** (UTC, trailing fractional zeros trimmed; see `timefmt.rs`), or
every file looks changed and gets re-hashed and rewritten. Only changed files are
hashed and re-parsed. A new or changed file gets its derived title and author
written into it (`consolidate`), like the legacy app; unchanged files are never
written. Fingerprints drive rename detection, which keeps status, tags, notes and
metadata. Missing files become `available = 0`, never deleted.

`PDF_METADATA_VERSION` invalidates cached PDF titles when extraction changes. Bump it
whenever PDF extraction semantics change.

### Metadata extraction

`metadata::extract(path, format)` handles `epub` and `pdf`; other formats fall back
to filename-derived values. The EPUB parser deliberately mirrors Go `encoding/xml`
semantics: elements match by local name, only direct character data counts, and the
last repeated element wins. Breaking this changes titles across the library.

PDFs are read through lopdf's Info dictionary, **never by scanning bytes for
`/Title`**: outline (bookmark) entries carry `/Title` too. Values may be indirect
references (`/Title 12 0 R`), so they are dereferenced with a full load as fallback.
PDFDocEncoding and UTF-16 are decoded properly, which fixes a few titles the Go
version garbled.

Series priority: `calibre:series`/`calibre:series_index`, then EPUB 3
`belongs-to-collection`, then `series_from_filename`. Many converted EPUBs (the
"My Hero Academia Vigilantes" set, for example) have no series metadata, so the
heuristic is the common case. `meaningful_title` rejects placeholders such as `0 (2)`.

### Writing metadata into files

`metadata::consolidate` runs on metadata refresh, on applied online matches, and for
new or changed files during sync. **It does not run when status, tags or notes are
saved**: those are catalogue-only. Every write goes through `fsutil::atomic_rewrite`
(temp file in the same directory, original permissions kept, then rename).

- **EPUB:** every entry except the OPF is raw-copied (identical bytes, CRC,
  compression, order; `mimetype` stays first and stored). OPF edits are textual
  regex replacements, and replacement text is inserted literally, never expanded
  (`$1` in a title must survive). Only ISBN-like `dc:identifier`s are replaced; the
  package's unique identifier (often a UUID) is never touched. Series is written as
  `calibre:series` metas.
- **PDF:** an incremental update appends a new Info dictionary; the original bytes
  stay a prefix of the file. A PDF whose xref offset is 0 or needed recovery is
  **refused** ("cross-reference table is damaged"), because appending to a broken
  xref can make it unreadable. Two files in the real library hit this; that is
  expected.
- A file that cannot be written counts as `failed`/`not_written`, and the run
  continues.

### Covers

EPUB covers come from the file. PDF covers are rendered by the UI (PDFKit on macOS),
handed to `store_cover`, and cached as `.book-manager/covers/pdf-<id>` (same naming as
legacy). `cover()` returns a cached PDF cover only while it is newer than the book
file. `embedded_pdf_cover` (the largest JPEG on page 1) is the fallback.

### Deletion and trash

Deletion never unlinks. Files move to
`.book-manager/trash/<run-id>/<original relative path>`. Run IDs come from
`timefmt::run_id`; `trash::valid_run_id` rejects anything outside `[A-Za-z0-9._-]`
and any `..`, because the ID becomes a path segment. Keep that check on any new
trash entry point.

Restore checks **every** target first. If any is occupied, it fails with
`Conflict` and moves nothing; a failure halfway through rolls back. Afterwards the
emptied directories are removed deepest-first (excluding the run directory itself,
which is removed last), then the library re-syncs. Deleting a stale selection
(an ID that no longer exists) rolls back any moves already made.

There is **no automatic retention**. A retention policy would have to be opt-in,
visible in the Trash UI, and never remove the newest run.

### Organization

`organization_preview` proposes `Author/Title/Title.ext`. Apply refuses any
collision, moves, re-syncs, and records the run for undo; on failure it rolls back.
Undo reverts only the most recent run that has not been undone.

### Adding books

`import_preview(paths)` reads each outside file and proposes a folder, a file name
and tags; it writes nothing. Placement tries series first (embedded series, then the
filename heuristic, matched against `book_metadata.series` and folder leaf names such
as `Manga & Comics/Naruto`), then the author, then `Uncategorized`. Tags are those
shared by more than half of the books in the chosen folder; per-file tags (`fix
title`, `needs review`) are never inherited. A file already named `Author - Title`
keeps that name, because embedded metadata is often a converter's (EPUBs from KCC
say author "KCC"). Identical contents (same fingerprint) are flagged and skipped.

`import_books(items)` takes the job lock, validates **every** item before copying
any (supported extension kept, folder inside the root and not `.book-manager`,
target free), **copies** (originals are never touched) through a temp file and a
no-clobber rename, and on a failed copy removes its copies and the folders it
created. Then it syncs (which consolidates title/author into the new copies only)
and applies the tags. Files opened with the app (Finder Open With, the Dock, `open
-a`) go to the same review sheet; `CFBundleDocumentTypes` uses rank `Alternate` so
PJ-books never becomes the default viewer.

### Duplicates and editions

`duplicate_groups` compares every listed, available book pairwise and unions
matches. Two files match when identical, when they share an ISBN, or when their
titles match by overlapping authors. Titles match when the whole titles are equal,
when one is the main title (before `:`) of the other, or when one extends the other
by whole words (at least 2 words or 10 characters). Two *different* subtitles under
one main title do not match ("Dork Diaries: OMG!" vs "Dork Diaries: Holiday
Heartbreak"). Numbers in title plus author must be equal after removing bracketed
text and edition phrases, which keeps volumes and issues apart while letting a 1st
and 2nd edition match. Placeholder titles (`Diapositiva 1`, `Untitled`, `.indd`) are
ignored. The file name's `Author - Title` title is also tried, but only when it
shares a real word with the embedded title (some files are named `Title - Author`).
Without authors on both sides only an exact title counts. Check changes with
`bm duplicates` on a clone: on the real library it finds 19 groups, all genuine.

Links live in `book_editions` (book_id -> primary_id), decisions in
`not_duplicates`. These are additive tables, so `SCHEMA_VERSION` stays 1 and older
builds just list editions separately. `catalog::LISTED` hides an edition **only
while its primary is available**, so trashing or losing the primary makes its
editions reappear by themselves. Use `LISTED` in any new query that lists or counts
books. `link_editions` is catalogue only; `keep_one` reads the others' tags, status
and notes, trashes them via `delete_books` (all-or-nothing), then writes the merged
values. Per-file tags (`tags::PER_FILE_TAGS`) are never carried over. Unlinking
records the pair in `not_duplicates`.

### Online metadata

`fetch_online_metadata` and `search_metadata` query Open Library (15 s timeout,
fixed user agent, no personal data) and store **candidates** only.
`apply_online_metadata` writes the chosen candidates, at most one per book, into the
catalogue and then consolidates the files. Matches are fuzzy: never auto-apply.

## The FFI layer and the macOS app

`crates/ffi` only converts types: `BookLibrary` (object), records mirroring the
core's model, `LibraryError`, and the `LibraryObserver` foreign trait. Every method
blocks. Keep logic in the core so other front ends get it for free.

Notes on `apps/macos`:

- `LibraryStore` (main actor) owns the `BookLibrary`. Every call runs off the main
  thread (`offMain` / `perform`). The bookshelf path persists in `UserDefaults`
  (`libraryRoot`, bundle id `dev.bookmanager.bookshelf`).
- `EventRelay` delivers observer events with `DispatchQueue.main.async`, **not** a
  `Task` per event. Separate tasks are not ordered, and a `JobFinished` that overtook
  its `JobStarted` left the UI stuck on "Syncing…".
- Reload on `CatalogChanged` and on filter changes, never on a timer. (The legacy UI
  rebuilt every card every 2 s and flickered.)
- PDF rendering is limited to 3 at a time (`AsyncLimiter`) to bound memory.
- Destructive and network actions always go through a confirmation dialog.
- The generated Swift lives in the same module as the app.

### Verifying UI changes

Render it and look; do not reason about layout. With the app built:

```sh
defaults write dev.bookmanager.bookshelf libraryRoot /path/to/sandbox-copy
open build/PJ-books.app
# find the window id with CGWindowListCopyWindowInfo, then:
screencapture -x -o -l <window-id> /tmp/shot.png
```

`defaults write dev.bookmanager.bookshelf layout list` switches to the table view.

## Local testing against the real library

The maintainer's live library is `~/book-library` (about 707 books and 13 GB;
catalogue in `~/book-library/.book-manager/catalog.sqlite`). **Never run destructive
or rewriting operations against it**: no sync from a new build, no refresh, no
restore, no organize. Read-only commands (`bm compare`, `bm extract`, `sqlite3
.backup`) are fine.

Work on an APFS clone. It is instant and takes no extra space:

```sh
cp -cR ~/book-library /tmp/clone
rm -f /tmp/clone/.book-manager/catalog.sqlite-*      # drop a live WAL
sqlite3 ~/book-library/.book-manager/catalog.sqlite ".backup /tmp/clone/.book-manager/catalog.sqlite"
```

Parity checks used during the port:

- `bm extract <lib> <paths>` vs the Go extractor over every file (only 2 PDF
  differences, both correct decodes on the Rust side).
- `bm compare <lib> <catalog>`: timestamps, sizes, sampled hashes.
- After `bm refresh` on a clone, open every PDF with PDFKit (page counts unchanged).
  `crates/cli/examples/stress_epub.rs` rewrites every EPUB title and checks entries,
  CRCs and order.

Background processes started from a tool call die when the call returns. Start,
check, and stop within one shell invocation.

## Testing conventions

- Integration tests use `common::Shelf` (a temp dir plus an open `Library`) with
  helpers to write files, run SQL, and build minimal EPUBs (`simple_epub`,
  `epub_bytes`) and PDFs (`simple_pdf`, `pdf_bytes`, `stream`).
- Dummy book content (`b"pdf"`) is not a valid PDF or EPUB; consolidation logs
  `metadata consolidation skipped ...`. That output is expected.
- Cover the destructive paths for any change near them: trash restore
  (all-or-nothing), purge, app-data exclusion, unsafe run IDs, stale selections,
  organize collisions and undo.

## Known gaps

- Only macOS has a native app. Windows and Linux would add front ends on `crates/ffi`.
- CBZ/CBR and MOBI metadata and covers are not implemented.
- Search uses `LIKE`; there is no FTS index.
- Series names are not normalised across sources.
- The app is ad-hoc signed, not notarized.
