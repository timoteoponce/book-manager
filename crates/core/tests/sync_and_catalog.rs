//! Sync, catalogue queries, tags. Ported from the legacy Go tests plus new coverage.

mod common;
use book_manager_core::{BookFilter, BookUpdate, Error, Event, Library, Observer, catalog, tags};
use common::*;
use std::sync::{Arc, Mutex};

#[test]
fn sync_preserves_metadata_across_rename_and_removal() {
    let shelf = Shelf::new();
    shelf.write("Author - A Book.epub", b"book contents");
    let result = shelf.library.sync().unwrap();
    assert_eq!((result.indexed, result.unavailable), (1, 0));
    let id = shelf.library.books(&BookFilter::default()).unwrap()[0].id;
    shelf
        .library
        .update_book(
            id,
            &BookUpdate {
                status: "reading".into(),
                tags: "favorite".into(),
                notes: "keep this".into(),
            },
        )
        .unwrap();

    std::fs::rename(
        shelf.path("Author - A Book.epub"),
        shelf.path("Author - Renamed Book.epub"),
    )
    .unwrap();
    assert_eq!(shelf.library.sync().unwrap().renamed, 1);
    let book = shelf.library.book(id).unwrap().book;
    assert_eq!(
        (book.path.as_str(), book.tags.as_str(), book.notes.as_str()),
        ("Author - Renamed Book.epub", "favorite", "keep this")
    );

    std::fs::remove_file(shelf.path("Author - Renamed Book.epub")).unwrap();
    assert_eq!(shelf.library.sync().unwrap().unavailable, 1);
    let book = shelf.library.book(id).unwrap().book;
    assert!(
        !book.available,
        "missing books are retained as unavailable records"
    );
    assert_eq!(book.tags, "favorite");
}

#[test]
fn sync_reuses_unchanged_file_cache() {
    let shelf = Shelf::new();
    shelf.write("Author - Cached Book.pdf", b"cached");
    shelf.library.sync().unwrap();
    shelf.exec("UPDATE books SET title = 'Cached Metadata', author = 'Cached Author', fingerprint = 'cached:fingerprint'");
    shelf.library.sync().unwrap();
    let book = &shelf.library.books(&BookFilter::default()).unwrap()[0];
    assert_eq!(
        (book.title.as_str(), book.author.as_str()),
        ("Cached Metadata", "Cached Author")
    );
    assert_eq!(
        shelf.sql::<String>("SELECT fingerprint FROM books"),
        "cached:fingerprint"
    );
}

#[test]
fn sync_refreshes_stale_pdf_metadata() {
    let shelf = Shelf::new();
    shelf.write(
        "book.pdf",
        &simple_pdf("<< /Title (Correct PDF Title) /Author (Jane Doe) >>"),
    );
    shelf.library.sync().unwrap();
    shelf.exec("UPDATE books SET title = 'Cover', author = 'Wrong', metadata_version = 0");
    shelf.library.sync().unwrap();
    let book = &shelf.library.books(&BookFilter::default()).unwrap()[0];
    assert_eq!(
        (book.title.as_str(), book.author.as_str()),
        ("Correct PDF Title", "Jane Doe")
    );
}

#[test]
fn sync_skips_application_data_directory() {
    let shelf = Shelf::new();
    shelf.write("Real Book.pdf", b"pdf");
    shelf.write(".book-manager/trash/run1/Nested/Ghost.pdf", b"pdf");
    // An older build may have indexed the trash: such rows must be removed.
    shelf.library.sync().unwrap();
    shelf.exec("INSERT INTO books (path, folder, filename, title, format, size, modified_at, last_synced_at) VALUES ('.book-manager/trash/run1/Old.pdf', '.book-manager/trash/run1', 'Old.pdf', 'Old', 'pdf', 1, '', '')");
    let result = shelf.library.sync().unwrap();
    assert_eq!(result.indexed, 1);
    let paths: Vec<String> = shelf
        .library
        .books(&BookFilter::default())
        .unwrap()
        .into_iter()
        .map(|b| b.path)
        .collect();
    assert_eq!(paths, vec!["Real Book.pdf"]);
}

#[test]
fn sync_writes_titles_into_new_files_only() {
    let shelf = Shelf::new();
    shelf.write(
        "Jane Doe - Untitled Draft.pdf",
        &simple_pdf("<< /Producer (x) >>"),
    );
    shelf.library.sync().unwrap();
    // New file without an embedded title gets the filename-derived one.
    let (title, author) = book_manager_core::metadata::pdf::title_author(
        &shelf.path("Jane Doe - Untitled Draft.pdf"),
    );
    assert_eq!(
        (title.as_str(), author.as_str()),
        ("Untitled Draft", "Jane Doe")
    );
    // An unchanged file is not rewritten on later syncs.
    let before = std::fs::metadata(shelf.path("Jane Doe - Untitled Draft.pdf"))
        .unwrap()
        .modified()
        .unwrap();
    shelf.library.sync().unwrap();
    shelf.library.sync().unwrap();
    let after = std::fs::metadata(shelf.path("Jane Doe - Untitled Draft.pdf"))
        .unwrap()
        .modified()
        .unwrap();
    assert_eq!(before, after);
}

#[test]
fn search_matches_title_author_folder_tags_and_series() {
    let shelf = Shelf::new();
    shelf.write("Manga/Author - Book.epub", b"not a zip");
    shelf.write("Other - Novel.pdf", b"x");
    shelf.library.sync().unwrap();
    shelf.exec("INSERT INTO book_metadata (book_id, refreshed_at, series, series_index) SELECT id, '', 'My Hero Academia Vigilantes', '7' FROM books WHERE format = 'epub'");
    let search = |q: &str| {
        shelf
            .library
            .books(&BookFilter {
                query: q.into(),
                ..Default::default()
            })
            .unwrap()
            .len()
    };
    assert_eq!(search("vigilantes"), 1);
    assert_eq!(search("manga"), 1);
    assert_eq!(search("Other"), 1);
    let books = shelf
        .library
        .books(&BookFilter {
            format: "PDF".into(),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(books.len(), 1);
    assert_eq!(books[0].title, "Novel");
    assert_eq!(
        shelf
            .library
            .books(&BookFilter {
                status: catalog::UNSET.into(),
                ..Default::default()
            })
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn update_book_validates_and_normalises_without_touching_files() {
    let shelf = Shelf::new();
    let path = shelf.write("A - B.pdf", &simple_pdf("<< /Title (B) >>"));
    shelf.library.sync().unwrap();
    let before = std::fs::read(&path).unwrap();
    let id = shelf.library.books(&BookFilter::default()).unwrap()[0].id;
    let bad = BookUpdate {
        status: "lost".into(),
        ..Default::default()
    };
    assert!(matches!(
        shelf.library.update_book(id, &bad),
        Err(Error::Invalid(_))
    ));
    shelf
        .library
        .update_book(
            id,
            &BookUpdate {
                status: "finished".into(),
                tags: " a ,A, b ".into(),
                notes: " n ".into(),
            },
        )
        .unwrap();
    let book = shelf.library.book(id).unwrap().book;
    assert_eq!(
        (
            book.status.as_str(),
            book.tags.as_str(),
            book.notes.as_str()
        ),
        ("finished", "a, b", "n")
    );
    assert_eq!(
        std::fs::read(&path).unwrap(),
        before,
        "status/tags/notes never rewrite the book"
    );
    assert!(matches!(
        shelf.library.update_book(9999, &BookUpdate::default()),
        Err(Error::NotFound(_))
    ));
}

#[test]
fn tag_filter_counts_and_bulk_edits() {
    let shelf = Shelf::new();
    for name in ["a.pdf", "b.pdf", "c.pdf"] {
        shelf.write(name, b"x");
    }
    shelf.library.sync().unwrap();
    let ids: Vec<i64> = shelf
        .library
        .books(&BookFilter::default())
        .unwrap()
        .iter()
        .map(|b| b.id)
        .collect();
    shelf
        .library
        .bulk_tag(&ids[..1], &["Programming".into(), "Design".into()], &[])
        .unwrap();
    shelf
        .library
        .bulk_tag(
            &ids[1..2],
            &["programming".into(), "Game Design".into()],
            &[],
        )
        .unwrap();

    let titles = |tag: &str| -> Vec<String> {
        shelf
            .library
            .books(&BookFilter {
                tag: tag.into(),
                ..Default::default()
            })
            .unwrap()
            .into_iter()
            .map(|b| b.title)
            .collect()
    };
    assert_eq!(
        titles("design"),
        vec!["a"],
        "exact match: must not hit Game Design"
    );
    assert_eq!(titles("PROGRAMMING"), vec!["a", "b"]);
    assert_eq!(titles(tags::UNTAGGED), vec!["c"]);
    let counts: Vec<(String, u32)> = shelf
        .library
        .tags()
        .unwrap()
        .into_iter()
        .map(|t| (t.name, t.count))
        .collect();
    assert_eq!(
        counts,
        vec![
            ("Design".into(), 1),
            ("Game Design".into(), 1),
            ("Programming".into(), 2)
        ]
    );

    // Remove first, then add; duplicate ids are ignored; unchanged books not counted.
    let updated = shelf
        .library
        .bulk_tag(
            &[ids[0], ids[0], ids[2]],
            &["Technical".into()],
            &["DESIGN".into()],
        )
        .unwrap();
    assert_eq!(updated, 2);
    assert_eq!(
        shelf.library.book(ids[0]).unwrap().book.tags,
        "Programming, Technical"
    );
    assert_eq!(
        shelf.library.book(ids[1]).unwrap().book.tags,
        "programming, Game Design"
    );

    assert!(matches!(
        shelf.library.bulk_tag(&[], &["x".into()], &[]),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        shelf.library.bulk_tag(&ids, &[" , ".into()], &[]),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        shelf.library.bulk_tag(&[ids[0], 9999], &["x".into()], &[]),
        Err(Error::Conflict(_))
    ));
    assert_eq!(
        shelf.library.book(ids[0]).unwrap().book.tags,
        "Programming, Technical",
        "failed request changes nothing"
    );
}

#[test]
fn a_library_is_open_in_one_process_only() {
    let shelf = Shelf::new();
    assert!(matches!(
        Library::open(shelf.dir.path(), None),
        Err(Error::Locked)
    ));
}

struct BusyProbe {
    library: Mutex<Option<Arc<Library>>>,
    seen_busy: Mutex<bool>,
    events: Mutex<Vec<Event>>,
}

impl Observer for BusyProbe {
    fn on_event(&self, event: Event) {
        if matches!(event, Event::JobStarted { .. })
            && let Some(library) = self.library.lock().unwrap().as_ref()
        {
            // Another file-changing operation while sync runs must fail fast.
            *self.seen_busy.lock().unwrap() =
                matches!(library.delete_books(&[1]), Err(Error::Busy(_)));
        }
        self.events.lock().unwrap().push(event);
    }
}

#[test]
fn jobs_report_progress_and_exclude_each_other() {
    let dir = tempfile::TempDir::new().unwrap();
    std::fs::write(dir.path().join("a.pdf"), b"x").unwrap();
    let library = Arc::new(Library::open(dir.path(), None).unwrap());
    let probe = Arc::new(BusyProbe {
        library: Mutex::new(Some(library.clone())),
        seen_busy: Mutex::new(false),
        events: Mutex::new(vec![]),
    });
    library.set_observer(Some(probe.clone()));
    library.sync().unwrap();
    assert!(
        *probe.seen_busy.lock().unwrap(),
        "delete during sync must report Busy"
    );
    let events = probe.events.lock().unwrap().clone();
    assert!(matches!(events.first(), Some(Event::JobStarted { .. })));
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::JobFinished { error: None, .. }))
    );
    assert!(library.current_job().is_none());
    *probe.library.lock().unwrap() = None;
}

#[test]
fn adopts_a_legacy_catalogue_and_refuses_newer_schemas() {
    let dir = tempfile::TempDir::new().unwrap();
    std::fs::create_dir_all(dir.path().join(".book-manager")).unwrap();
    let db = dir.path().join(".book-manager/catalog.sqlite");
    {
        // The oldest Go schema: no fingerprint/available/metadata_version, no series.
        let connection = rusqlite::Connection::open(&db).unwrap();
        connection
            .execute_batch(
                "CREATE TABLE books (id INTEGER PRIMARY KEY, path TEXT NOT NULL UNIQUE, folder TEXT NOT NULL, filename TEXT NOT NULL, title TEXT NOT NULL, author TEXT NOT NULL DEFAULT '', format TEXT NOT NULL, size INTEGER NOT NULL, modified_at TEXT NOT NULL, status TEXT NOT NULL DEFAULT '', tags TEXT NOT NULL DEFAULT '', notes TEXT NOT NULL DEFAULT '', last_synced_at TEXT NOT NULL);
                 CREATE TABLE book_metadata (book_id INTEGER PRIMARY KEY, publisher TEXT NOT NULL DEFAULT '', published_at TEXT NOT NULL DEFAULT '', isbn TEXT NOT NULL DEFAULT '', language TEXT NOT NULL DEFAULT '', description TEXT NOT NULL DEFAULT '', refreshed_at TEXT NOT NULL);
                 INSERT INTO books (path, folder, filename, title, format, size, modified_at, last_synced_at, tags, notes) VALUES ('x.pdf', '.', 'x.pdf', 'Kept', 'pdf', 1, '', '', 'mine', 'note');",
            )
            .unwrap();
    }
    {
        let library = Library::open(dir.path(), None).unwrap();
        let book = &library.books(&BookFilter::default()).unwrap()[0];
        assert_eq!(
            (book.title.as_str(), book.tags.as_str(), book.notes.as_str()),
            ("Kept", "mine", "note")
        );
    }
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch("PRAGMA user_version = 99")
        .unwrap();
    assert!(matches!(
        Library::open(dir.path(), None),
        Err(Error::Invalid(_))
    ));
}
