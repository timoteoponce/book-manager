# Book Manager

A local-first catalogue for the bookshelf you already have. Book Manager indexes
files where they are, keeps searchable metadata in SQLite, and opens books with your
system reader. Your folders stay usable from Finder or any file manager; there is no
opaque Calibre-style library.

**PJ-books** is the native macOS app. Its core is a Rust library shared by every
front end, so other platforms can add their own native UI on the same core.

## Contributing

Read [`AGENTS.md`](AGENTS.md) first. It documents the architecture, the commands
that work, and the rules that must not be broken: offline by default, the filesystem
is the source of truth, and nothing is deleted without confirmation.

## Layout

```text
crates/core        book-manager-core: sync, catalogue, metadata, tags, trash, cleanup, organize
crates/ffi         UniFFI bindings over the core (Swift today; Kotlin/Python/C# possible)
crates/cli         bm: a command-line tool and parity checks against the catalogue
crates/uniffi-bindgen  the bindings generator, pinned in the workspace
apps/macos         PJ-books, the SwiftUI macOS app (SwiftPM)
scripts/           build-macos.sh, clean.sh
legacy/            the original Go web app, kept until the native apps fully replace it
```

## Features

- Indexes PDF, EPUB, CBZ, CBR, MOBI, AZW, AZW3, FB2 and TXT files recursively, in place.
- SHA-256 fingerprints detect renames (metadata follows the file) and exact duplicates.
- Reads EPUB (OPF) and PDF (Info dictionary) metadata, including series from Calibre,
  EPUB 3 collections, or filename and folder patterns.
- Covers: EPUB cover images; PDF first pages rendered with PDFKit, then cached.
- Reading status, notes, and tags. Tags are filterable in the sidebar, editable in bulk,
  and live only in the catalogue, so tagging never rewrites a book.
- Writes title, author and other metadata back into EPUB and PDF files, atomically,
  only when you refresh metadata or apply an online match.
- Delete to a recoverable trash under `.book-manager/trash/`; restore or purge from
  the Trash sheet. Nothing is ever removed automatically.
- Cleanup candidates: identical files, same ISBN, same title and author, missing files.
- Optional organization into `Author/Title/Title.ext`, with a preview, collision
  checks and undo.
- Optional Open Library lookups with a review step before anything is applied.
- JSON export of the catalogue.

## Safety model

- Sync never moves, renames or deletes book files. New or changed files may have their
  title and author written in, exactly as the legacy app did.
- `.book-manager/` (catalogue, covers, trash) is never indexed.
- Deleting moves files to the trash. Restoring checks every target first and either
  restores the whole run or nothing.
- Adding books (toolbar **+**, ⌘N, dropping files on the window or the Dock icon, or
  Finder's Open With) shows a review first. Each book is placed next to its series or
  author, named `Author - Title.ext`, and given the tags those books share. Files are
  copied, never moved, and nothing is ever overwritten.
- **Find Duplicates and Editions** (More menu) groups files that look like one book:
  identical files, the same ISBN, other formats (PDF and EPUB) or other editions.
  Volumes and issues are never grouped. Per group, link the files as editions (one
  book in the list, every file kept, catalogue only), keep one and move the rest to
  the Trash, or mark them as different books. Tags, status and notes are combined.
- Organization needs a preview, refuses collisions, and can be undone.
- Online lookups run only when you ask, and matches are applied only after review.
- Every file rewrite goes through a temporary file and an atomic rename. PDFs are
  updated incrementally, so the original bytes stay intact, and PDFs with damaged
  cross-reference tables are never rewritten.
- One process at a time per library: a lock in `.book-manager/lock` refuses a second.
- The catalogue lives in `<bookshelf>/.book-manager/catalog.sqlite` and holds only
  what the files cannot: status, tags, notes, applied online metadata. Everything
  else is rebuilt by syncing.

## Build

Toolchains are pinned in `mise.toml` and `rust-toolchain.toml` (Rust 1.100). Building
the app needs only the Xcode Command Line Tools, including universal (arm64 + x86_64)
builds.

```sh
mise run app        # build/PJ-books.app (ad-hoc signed)
mise run install    # build, then install into ~/Applications (INSTALL_DIR to override)
mise run test       # Rust tests
mise run cli        # build/cargo/release/bm
mise run clean      # remove every build product (build/, generated bindings)
```

Without mise: `scripts/build-macos.sh` (`DEBUG=1` for a debug build, `UNIVERSAL=1`
for arm64 + x86_64) and `cargo test --workspace`.

The app icon is drawn by `scripts/make-icon.swift`, which writes
`apps/macos/Resources/AppIcon.icns` (committed). Rerun it after changing the drawing.

Every build product goes under `build/`, and the generated bindings go into git-ignored
folders under `apps/macos/Sources`. `scripts/clean.sh` removes both.

### On GitHub

Actions › **macOS app** › *Run workflow* tests the core, builds a universal app, and
attaches `PJ-books-macos.zip` to the run. The app is ad-hoc signed, not notarized:
on first launch use right-click › Open, or run
`xattr -dr com.apple.quarantine PJ-books.app`.

## Command line

```sh
bm sync ~/book-library            # scan (same effect as the app's Sync)
bm books ~/book-library "query"   # JSON list
bm tags ~/book-library
bm duplicates ~/book-library      # read-only: groups the duplicate review would show
bm refresh ~/book-library         # re-read and rewrite metadata of every book
bm compare ~/book-library catalog.sqlite --hash 50   # read-only parity check
```

## Legacy web app

`legacy/` is the previous single Go binary with an embedded web UI. It reads and
writes the same catalogue file, so either can open the same bookshelf, but not at the
same time: the legacy app does not take the library lock. Its tests run with
`mise run legacy-test`.

## Roadmap

- Windows and Linux front ends on the same core.
- CBZ/CBR/MOBI metadata and covers.
- Series grouping and name normalisation across sources.
- Full-text search (FTS) for larger libraries.
- Notarized releases.

## Privacy

Local by default. No network requests are made while scanning, browsing, searching,
or organizing. The only network access is the Open Library lookup, and only when you
start it.
