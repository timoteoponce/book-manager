//! Adding books from outside the bookshelf: placement, copying, and refusals.

mod common;
use book_manager_core::{BookFilter, Error, ImportItem, ImportProposal};
use common::*;
use std::path::PathBuf;

/// A file outside the shelf, in its own temp dir that lives as long as the returned guard.
fn outside(name: &str, bytes: &[u8]) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(name);
    std::fs::write(&path, bytes).unwrap();
    (dir, path)
}

fn item(proposal: &ImportProposal) -> ImportItem {
    ImportItem {
        source: proposal.source.clone(),
        folder: proposal.folder.clone(),
        filename: proposal.filename.clone(),
        tags: proposal.tags.clone(),
    }
}

#[test]
fn places_new_books_next_to_their_series_and_author_and_copies_them() {
    let shelf = Shelf::new();
    shelf.write("Manga & Comics/Naruto/Naruto v01.cbz", b"one");
    shelf.write("Manga & Comics/Naruto/Naruto v02.cbz", b"two");
    shelf.write(
        "Software Development/Kent Beck - Implementation Patterns.pdf",
        b"kb1",
    );
    shelf.library.sync().unwrap();
    shelf.exec(
        "UPDATE books SET tags = 'manga, series: naruto, fix title' WHERE folder LIKE '%Naruto'",
    );
    shelf.exec("UPDATE books SET tags = 'programming' WHERE author = 'Kent Beck'");

    let (_a, naruto) = outside("Naruto v03.cbz", b"three");
    let (_b, beck) = outside("Kent Beck - Test Driven Development.pdf", b"kb2");
    let (_c, other) = outside("Somebody - Something.epub", b"x");
    let proposals = shelf
        .library
        .import_preview(&[naruto.clone(), beck.clone(), other.clone()])
        .unwrap();

    assert_eq!(proposals[0].folder, "Manga & Comics/Naruto");
    assert_eq!(
        proposals[0].tags, "manga, series: naruto",
        "per-file tags are not inherited"
    );
    assert_eq!(proposals[1].folder, "Software Development");
    assert_eq!(
        proposals[1].filename,
        "Kent Beck - Test Driven Development.pdf"
    );
    assert_eq!(proposals[1].tags, "programming");
    assert_eq!(proposals[2].folder, "Uncategorized");
    assert_eq!(proposals[2].tags, "");
    assert!(
        !shelf.path("Uncategorized").exists(),
        "preview writes nothing"
    );

    let items: Vec<ImportItem> = proposals.iter().map(item).collect();
    let outcome = shelf.library.import_books(&items).unwrap();
    assert_eq!((outcome.imported, outcome.added.len()), (3, 3));
    assert!(
        exists(&naruto) && exists(&beck) && exists(&other),
        "originals stay"
    );
    assert_eq!(
        std::fs::read(shelf.path("Manga & Comics/Naruto/Naruto v03.cbz")).unwrap(),
        b"three"
    );
    let book = shelf.library.book(outcome.added[1]).unwrap().book;
    assert_eq!(
        (
            book.path.as_str(),
            book.title.as_str(),
            book.author.as_str(),
            book.tags.as_str()
        ),
        (
            "Software Development/Kent Beck - Test Driven Development.pdf",
            "Test Driven Development",
            "Kent Beck",
            "programming"
        )
    );
    assert_eq!(
        shelf.library.books(&BookFilter::default()).unwrap().len(),
        6
    );
}

#[test]
fn identical_books_are_flagged_and_skipped() {
    let shelf = Shelf::new();
    shelf.write("Kept/A - B.pdf", b"same bytes");
    shelf.library.sync().unwrap();
    let (_d, copy) = outside("Another name.pdf", b"same bytes");
    let proposal = &shelf
        .library
        .import_preview(std::slice::from_ref(&copy))
        .unwrap()[0];
    assert!(proposal.duplicate_of.is_some());
    let outcome = shelf.library.import_books(&[item(proposal)]).unwrap();
    assert_eq!((outcome.imported, outcome.skipped.len()), (0, 1));
    assert_eq!(
        shelf.library.books(&BookFilter::default()).unwrap().len(),
        1
    );
}

#[test]
fn never_overwrites_and_names_collisions_apart() {
    let shelf = Shelf::new();
    shelf.write("Uncategorized/Notes.pdf", b"existing");
    shelf.library.sync().unwrap();
    let (_d1, first) = outside("Notes.pdf", b"new one");
    let (_d2, second) = outside("notes.PDF", b"new two");
    let proposals = shelf.library.import_preview(&[first, second]).unwrap();
    assert_eq!(proposals[0].filename, "Notes (2).pdf");
    assert_eq!(proposals[1].filename, "notes (3).pdf");

    // Forcing the occupied name is refused, and nothing is copied.
    let mut forced = item(&proposals[0]);
    forced.filename = "Notes.pdf".into();
    let error = shelf
        .library
        .import_books(&[item(&proposals[1]), forced])
        .unwrap_err();
    assert!(matches!(error, Error::Conflict(_)), "{error}");
    assert_eq!(
        std::fs::read(shelf.path("Uncategorized/Notes.pdf")).unwrap(),
        b"existing"
    );
    assert!(
        !shelf.path("Uncategorized/notes (3).pdf").exists(),
        "checks run before any copy"
    );
}

#[test]
fn refuses_unsafe_destinations_and_inside_files() {
    let shelf = Shelf::new();
    let inside = shelf.write("Already/Here.pdf", b"x");
    let (_d, source) = outside("Book.pdf", b"y");
    let proposal = &shelf
        .library
        .import_preview(&[source, inside.clone()])
        .unwrap();
    assert!(
        !proposal[1].problem.is_empty(),
        "files inside the shelf are synced, not added"
    );

    for (folder, filename) in [
        ("../escape", "Book.pdf"),
        (".book-manager/trash", "Book.pdf"),
        ("A/.book-manager", "Book.pdf"),
        ("", "Book.pdf"),
        ("Fine", "../Book.pdf"),
        ("Fine", "Book.epub"),
        ("Fine", ".hidden.pdf"),
    ] {
        let mut bad = item(&proposal[0]);
        bad.folder = folder.into();
        bad.filename = filename.into();
        let error = shelf.library.import_books(&[bad]).unwrap_err();
        assert!(
            matches!(error, Error::Invalid(_)),
            "{folder}/{filename}: {error}"
        );
    }
    let mut from_inside = item(&proposal[0]);
    from_inside.source = inside.display().to_string();
    assert!(matches!(
        shelf.library.import_books(&[from_inside]),
        Err(Error::Invalid(_))
    ));
    assert!(!shelf.path("escape").exists() && !shelf.path("Fine").exists());
}

#[test]
fn root_folder_and_folder_list() {
    let shelf = Shelf::new();
    shelf.write("B/one.pdf", b"1");
    shelf.write("a/two.pdf", b"2");
    shelf.library.sync().unwrap();
    assert_eq!(shelf.library.folders().unwrap(), vec!["a", "B"]);
    let (_d, source) = outside("Loose.pdf", b"3");
    let mut root = item(&shelf.library.import_preview(&[source]).unwrap()[0]);
    root.folder = ".".into();
    let outcome = shelf.library.import_books(&[root]).unwrap();
    assert_eq!(
        shelf.library.book(outcome.added[0]).unwrap().book.path,
        "Loose.pdf"
    );
}

#[cfg(unix)]
#[test]
fn a_failed_copy_removes_the_copies_already_made() {
    use std::os::unix::fs::PermissionsExt;
    let shelf = Shelf::new();
    std::fs::create_dir_all(shelf.path("Locked")).unwrap();
    std::fs::set_permissions(shelf.path("Locked"), std::fs::Permissions::from_mode(0o555)).unwrap();
    let (_d1, first) = outside("First.pdf", b"1");
    let (_d2, second) = outside("Second.pdf", b"2");
    let proposals = shelf.library.import_preview(&[first, second]).unwrap();
    let mut items: Vec<ImportItem> = proposals.iter().map(item).collect();
    items[0].folder = "Open".into();
    items[1].folder = "Locked".into();
    let error = shelf.library.import_books(&items).unwrap_err();
    std::fs::set_permissions(shelf.path("Locked"), std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(error.to_string().contains("copies were removed"), "{error}");
    assert!(
        !shelf.path("Open").exists(),
        "folders the import created are removed too"
    );
    assert!(
        shelf
            .library
            .books(&BookFilter::default())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_person_made_filename_beats_converter_metadata() {
    let shelf = Shelf::new();
    shelf.write("Manga/Naruto/Masashi Kishimoto - Naruto v01.epub", b"one");
    shelf.library.sync().unwrap();
    shelf.exec("UPDATE books SET author = 'KCC', tags = 'manga'");
    let opf = r#"<package xmlns="http://www.idpf.org/2007/opf" version="2.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Naruto v73 (Digital) (Group)</dc:title><dc:creator>KCC</dc:creator></metadata></package>"#;
    let (_d, source) = outside("Masashi Kishimoto - Naruto v73.epub", &simple_epub(opf));
    let proposal = &shelf.library.import_preview(&[source]).unwrap()[0];
    assert_eq!(proposal.folder, "Manga/Naruto", "{}", proposal.reason);
    assert_eq!(proposal.filename, "Masashi Kishimoto - Naruto v73.epub");
    assert_eq!(proposal.tags, "manga");
}
