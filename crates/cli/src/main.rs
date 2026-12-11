//! `bm`: developer CLI for the Book Manager core.
//!
//!   bm compare <library> <catalog.sqlite> [--hash N]
//!       Read-only. Re-derives what sync would store for every catalogued book and
//!       compares it with an existing (legacy Go) catalogue. Never writes anything.
//!
//!   bm sync <library>          Scan the library (writes the catalogue; may write
//!                              titles into new files, like the app).
//!   bm refresh <library>       Re-read and rewrite metadata of every book.
//!   bm books <library> [query] List books as JSON.
//!   bm tags <library>          Tag counts as JSON.
//!   bm duplicates <library>    Groups of files that look like one book, as JSON.
//!                              Reads only; merging is done from the app.
//!
//!   bm extract <library> <paths.txt>
//!       Read-only. Prints, as JSON lines, what sync and metadata refresh would read
//!       from each listed file; diff it against the legacy Go oracle.

use book_manager_core::{BookFilter, Library, fsutil, metadata, timefmt};
use rusqlite::Connection;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("compare") if args.len() >= 3 => {
            let hash = args
                .iter()
                .position(|a| a == "--hash")
                .and_then(|i| args.get(i + 1))
                .and_then(|n| n.parse().ok())
                .unwrap_or(0);
            compare(Path::new(&args[1]), Path::new(&args[2]), hash)
        }
        Some("sync") if args.len() >= 2 => run(&args[1], |library| {
            Ok(serde_json::to_value(library.sync()?).unwrap())
        }),
        Some("refresh") if args.len() >= 2 => run(&args[1], |library| {
            Ok(serde_json::to_value(library.refresh_metadata()?).unwrap())
        }),
        Some("books") if args.len() >= 2 => {
            let filter = BookFilter {
                query: args.get(2).cloned().unwrap_or_default(),
                ..Default::default()
            };
            run(&args[1], move |library| {
                Ok(serde_json::to_value(library.books(&filter)?).unwrap())
            })
        }
        Some("tags") if args.len() >= 2 => run(&args[1], |library| {
            Ok(serde_json::to_value(library.tags()?).unwrap())
        }),
        Some("duplicates") if args.len() >= 2 => run(&args[1], |library| {
            Ok(serde_json::to_value(library.duplicate_groups()?).unwrap())
        }),
        Some("extract") if args.len() >= 3 => extract(Path::new(&args[1]), Path::new(&args[2])),
        _ => {
            eprintln!(
                "usage: bm sync|refresh|books|tags|duplicates <library> | bm compare <library> <catalog.sqlite> [--hash N] | bm extract <library> <paths.txt>"
            );
            ExitCode::from(2)
        }
    }
}

fn run(
    root: &str,
    operation: impl FnOnce(&Library) -> book_manager_core::Result<serde_json::Value>,
) -> ExitCode {
    let result = Library::open(root, None).and_then(|library| operation(&library));
    match result {
        Ok(value) => {
            println!("{}", serde_json::to_string_pretty(&value).unwrap());
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("bm: {error}");
            ExitCode::FAILURE
        }
    }
}

fn extract(library: &Path, list: &Path) -> ExitCode {
    for rel in std::fs::read_to_string(list).expect("read list").lines() {
        let full = library.join(rel);
        let filename = full
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        let format = metadata::naming::go_ext(filename)
            .trim_start_matches('.')
            .to_lowercase();
        let (title, author) = metadata::sync_title_author(&full, filename, &format);
        let found = metadata::extract(&full, &format).unwrap_or_default();
        println!(
            "{}",
            serde_json::json!({"path": rel, "title": title, "author": author, "isbn": found.isbn, "series": found.series,
                "seriesIndex": found.series_index, "publisher": found.publisher, "language": found.language, "date": found.published_at})
        );
    }
    ExitCode::SUCCESS
}

fn compare(library: &Path, catalog: &Path, hash: usize) -> ExitCode {
    let connection =
        Connection::open_with_flags(catalog, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .expect("open catalog");
    let mut statement = connection
        .prepare("SELECT b.path, b.filename, b.format, b.title, b.author, b.size, b.modified_at, b.fingerprint, COALESCE(m.isbn,''), COALESCE(m.series,''), COALESCE(m.series_index,''), COALESCE(m.publisher,''), COALESCE(m.language,'') FROM books b LEFT JOIN book_metadata m ON m.book_id = b.id WHERE b.available = 1 ORDER BY b.path")
        .unwrap();
    type Row = (
        String,
        String,
        String,
        String,
        String,
        i64,
        String,
        String,
        String,
        String,
        String,
        String,
        String,
    );
    let rows: Vec<Row> = statement
        .query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
                r.get(8)?,
                r.get(9)?,
                r.get(10)?,
                r.get(11)?,
                r.get(12)?,
            ))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let (
        mut checked,
        mut missing,
        mut stamp_diff,
        mut size_diff,
        mut title_diff,
        mut author_diff,
        mut hash_diff,
        mut epub_meta_diff,
    ) = (0, 0, 0, 0, 0, 0, 0, 0);
    for (
        index,
        (
            rel,
            filename,
            format,
            title,
            author,
            size,
            modified,
            fingerprint,
            isbn,
            series,
            series_index,
            publisher,
            language,
        ),
    ) in rows.iter().enumerate()
    {
        let full: PathBuf = library.join(rel);
        let Ok(info) = std::fs::symlink_metadata(&full) else {
            missing += 1;
            println!("MISSING  {rel}");
            continue;
        };
        checked += 1;
        let stamp = timefmt::rfc3339_nano(info.modified().unwrap());
        if &stamp != modified {
            stamp_diff += 1;
            println!("STAMP    {rel}\n         go={modified} rust={stamp}");
        }
        if info.len() as i64 != *size {
            size_diff += 1;
            println!("SIZE     {rel} go={size} rust={}", info.len());
        }
        let (rust_title, rust_author) = metadata::sync_title_author(&full, filename, format);
        if &rust_title != title {
            title_diff += 1;
            println!("TITLE    {rel}\n         go={title:?}\n         rust={rust_title:?}");
        }
        if &rust_author != author {
            author_diff += 1;
            println!("AUTHOR   {rel}\n         go={author:?}\n         rust={rust_author:?}");
        }
        if format == "epub"
            && !(isbn.is_empty()
                && series.is_empty()
                && publisher.is_empty()
                && language.is_empty())
            && let Ok(found) = metadata::extract(&full, "epub")
        {
            {
                let pairs = [
                    ("isbn", isbn, &found.isbn),
                    ("series", series, &found.series),
                    ("index", series_index, &found.series_index),
                    ("publisher", publisher, &found.publisher),
                    ("language", language, &found.language),
                ];
                for (name, go, rust) in pairs {
                    if !go.is_empty() && go.trim() != rust {
                        epub_meta_diff += 1;
                        println!("EPUB     {rel} {name}: go={go:?} rust={rust:?}");
                    }
                }
            }
        }
        if hash > 0 && index % (rows.len() / hash).max(1) == 0 {
            let rust = fsutil::fingerprint(&full).unwrap();
            if &rust != fingerprint {
                hash_diff += 1;
                println!("HASH     {rel}");
            }
        }
    }
    println!(
        "\nchecked {checked} (missing {missing}): stamp {stamp_diff}, size {size_diff}, title {title_diff}, author {author_diff}, epub-meta {epub_meta_diff}, hash {hash_diff}"
    );
    ExitCode::SUCCESS
}
