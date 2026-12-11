//! Destructive paths: delete-to-trash, restore, purge, cleanup, organize and undo.
//! Ported from the legacy Go tests, plus the all-or-nothing restore.

mod common;
use book_manager_core::{BookFilter, CleanupReason, Error};
use common::*;

fn ids(shelf: &Shelf) -> Vec<i64> {
    shelf
        .library
        .books(&BookFilter::default())
        .unwrap()
        .iter()
        .map(|b| b.id)
        .collect()
}

#[test]
fn delete_list_restore_and_purge_trash() {
    let shelf = Shelf::new();
    shelf.write("Shelf/A - One.pdf", b"one");
    shelf.write("Shelf/B - Two.pdf", b"two");
    shelf.library.sync().unwrap();
    let outcome = shelf.library.delete_books(&ids(&shelf)).unwrap();
    assert_eq!(outcome.moved_to_trash, 2);
    assert!(!exists(&shelf.path("Shelf/A - One.pdf")));
    assert!(exists(&shelf.path(&format!(
        ".book-manager/trash/{}/Shelf/A - One.pdf",
        outcome.trash_run
    ))));
    assert!(
        shelf
            .library
            .books(&BookFilter::default())
            .unwrap()
            .is_empty()
    );
    // Trash is never indexed.
    assert_eq!(shelf.library.sync().unwrap().indexed, 0);

    let trash = shelf.library.trash().unwrap();
    assert_eq!(
        (trash.runs.len(), trash.total_files, trash.total_bytes),
        (1, 2, 6)
    );

    assert_eq!(
        shelf.library.restore_trash_run(&outcome.trash_run).unwrap(),
        2
    );
    assert_eq!(
        std::fs::read(shelf.path("Shelf/B - Two.pdf")).unwrap(),
        b"two"
    );
    assert!(
        !exists(&shelf.path(&format!(".book-manager/trash/{}", outcome.trash_run))),
        "emptied run removed"
    );
    assert_eq!(
        shelf.library.books(&BookFilter::default()).unwrap().len(),
        2,
        "restore re-syncs"
    );

    let second = shelf.library.delete_books(&ids(&shelf)[..1]).unwrap();
    shelf.library.delete_trash_run(&second.trash_run).unwrap();
    assert!(shelf.library.trash().unwrap().runs.is_empty());
    assert!(matches!(
        shelf.library.restore_trash_run(&second.trash_run),
        Err(Error::NotFound(_))
    ));
}

#[test]
fn restore_is_all_or_nothing_when_a_path_is_occupied() {
    let shelf = Shelf::new();
    shelf.write("a.pdf", b"a");
    shelf.write("b.pdf", b"b");
    shelf.library.sync().unwrap();
    let run = shelf.library.delete_books(&ids(&shelf)).unwrap().trash_run;
    shelf.write("b.pdf", b"new b");
    let error = shelf.library.restore_trash_run(&run).unwrap_err();
    assert!(
        matches!(error, Error::Conflict(ref m) if m.contains("b.pdf")),
        "{error}"
    );
    assert!(
        !exists(&shelf.path("a.pdf")),
        "nothing restored when any target is occupied"
    );
    assert_eq!(shelf.library.trash().unwrap().total_files, 2);
    assert_eq!(std::fs::read(shelf.path("b.pdf")).unwrap(), b"new b");
}

#[test]
fn trash_rejects_unsafe_run_ids() {
    let shelf = Shelf::new();
    shelf.write("keep.pdf", b"x");
    for bad in ["../..", "..", "a/b", "", "x..y", "../keep.pdf"] {
        assert!(
            matches!(shelf.library.restore_trash_run(bad), Err(Error::Invalid(_))),
            "{bad}"
        );
        assert!(
            matches!(shelf.library.delete_trash_run(bad), Err(Error::Invalid(_))),
            "{bad}"
        );
    }
    assert!(exists(&shelf.path("keep.pdf")));
}

#[test]
fn deleting_a_stale_selection_moves_nothing() {
    let shelf = Shelf::new();
    shelf.write("a.pdf", b"a");
    shelf.library.sync().unwrap();
    let error = shelf
        .library
        .delete_books(&[ids(&shelf)[0], 9999])
        .unwrap_err();
    assert!(matches!(error, Error::Conflict(_)));
    assert!(
        exists(&shelf.path("a.pdf")),
        "the first move was rolled back"
    );
    assert_eq!(
        shelf.library.books(&BookFilter::default()).unwrap().len(),
        1
    );
}

#[test]
fn cleanup_finds_duplicates_and_missing_records() {
    let shelf = Shelf::new();
    shelf.write("Original - Book.pdf", b"same bytes");
    shelf.write("copy/Original - Book.pdf", b"same bytes");
    shelf.write("x/Author - Title.epub", b"one");
    shelf.write("y/Author - Title.epub", b"two");
    shelf.write("isbn-a.pdf", b"isbn a");
    shelf.write("isbn-b.pdf", b"isbn b");
    shelf.write("gone.pdf", b"gone");
    shelf.library.sync().unwrap();
    shelf.exec("INSERT INTO book_metadata (book_id, refreshed_at, isbn) SELECT id, '', '9780306406157' FROM books WHERE path LIKE 'isbn-%'");
    std::fs::remove_file(shelf.path("gone.pdf")).unwrap();
    shelf.library.sync().unwrap();

    let candidates = shelf.library.cleanup_candidates().unwrap();
    let reasons: Vec<(CleanupReason, String)> = candidates
        .iter()
        .map(|c| (c.reason.clone(), c.path.clone()))
        .collect();
    assert!(
        reasons.contains(&(
            CleanupReason::ExactDuplicate,
            "copy/Original - Book.pdf".into()
        )) || reasons.contains(&(CleanupReason::ExactDuplicate, "Original - Book.pdf".into()))
    );
    assert!(reasons.iter().any(|(r, _)| *r == CleanupReason::SameIsbn));
    assert!(
        reasons
            .iter()
            .any(|(r, p)| *r == CleanupReason::PossibleDuplicate
                && p.ends_with("Author - Title.epub"))
    );
    assert!(reasons.contains(&(CleanupReason::UnavailableRecord, "gone.pdf".into())));
    assert_eq!(
        candidates
            .iter()
            .filter(|c| c.reason == CleanupReason::ExactDuplicate)
            .count(),
        1
    );

    let duplicate = candidates
        .iter()
        .find(|c| c.reason == CleanupReason::ExactDuplicate)
        .unwrap();
    let missing = candidates
        .iter()
        .find(|c| c.reason == CleanupReason::UnavailableRecord)
        .unwrap();
    let outcome = shelf
        .library
        .delete_cleanup_candidates(&[duplicate.id, missing.id])
        .unwrap();
    assert_eq!((outcome.moved_to_trash, outcome.forgotten), (1, 1));
    assert!(exists(&shelf.path(&format!(
        ".book-manager/trash/{}/{}",
        outcome.trash_run, duplicate.path
    ))));
    assert!(
        shelf
            .library
            .cleanup_candidates()
            .unwrap()
            .iter()
            .all(|c| c.reason != CleanupReason::ExactDuplicate)
    );
    assert!(matches!(
        shelf.library.delete_cleanup_candidates(&[duplicate.id]),
        Err(Error::Conflict(_))
    ));
}

#[test]
fn forget_only_removes_unavailable_records() {
    let shelf = Shelf::new();
    shelf.write("here.pdf", b"x");
    shelf.library.sync().unwrap();
    let id = ids(&shelf)[0];
    assert!(matches!(
        shelf.library.forget_unavailable(id),
        Err(Error::Conflict(_))
    ));
    std::fs::remove_file(shelf.path("here.pdf")).unwrap();
    shelf.library.sync().unwrap();
    shelf.library.forget_unavailable(id).unwrap();
    assert!(
        shelf
            .library
            .books(&BookFilter::default())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn organization_apply_and_undo() {
    let shelf = Shelf::new();
    shelf.write("Messy/Jane Doe - A Book.pdf", b"a");
    shelf.write("Other/Unknown.pdf", b"b");
    shelf.library.sync().unwrap();
    let id = ids(&shelf)[0];
    shelf
        .library
        .bulk_tag(&[id], &["keep".into()], &[])
        .unwrap();

    let preview = shelf.library.organization_preview().unwrap();
    let proposed: Vec<&str> = preview.iter().map(|p| p.proposed.as_str()).collect();
    assert_eq!(
        proposed,
        [
            "Jane Doe/A Book/A Book.pdf",
            "Unknown Author/Unknown/Unknown.pdf"
        ]
    );
    assert!(
        exists(&shelf.path("Messy/Jane Doe - A Book.pdf")),
        "preview moves nothing"
    );

    let applied = shelf.library.apply_organization().unwrap();
    assert_eq!(applied.moved, 2);
    assert!(exists(&shelf.path("Jane Doe/A Book/A Book.pdf")));
    assert_eq!(
        shelf.library.book(id).unwrap().book.tags,
        "keep",
        "metadata follows the move"
    );

    let undone = shelf.library.undo_organization().unwrap();
    assert_eq!(undone.run_id, applied.run_id);
    assert!(exists(&shelf.path("Messy/Jane Doe - A Book.pdf")));
    assert!(!exists(&shelf.path("Jane Doe/A Book/A Book.pdf")));
    assert!(matches!(
        shelf.library.undo_organization(),
        Err(Error::NotFound(_))
    ));
}

#[test]
fn organization_refuses_collisions() {
    let shelf = Shelf::new();
    shelf.write("x/Jane - Same.pdf", b"1");
    shelf.write("y/Jane - Same.pdf", b"2");
    shelf.library.sync().unwrap();
    assert!(
        shelf
            .library
            .organization_preview()
            .unwrap()
            .iter()
            .any(|p| p.collision)
    );
    assert!(matches!(
        shelf.library.apply_organization(),
        Err(Error::Conflict(_))
    ));
    assert!(exists(&shelf.path("x/Jane - Same.pdf")) && exists(&shelf.path("y/Jane - Same.pdf")));
}

#[test]
fn covers_epub_and_cached_pdf_renders() {
    let shelf = Shelf::new();
    shelf.write(
        "a.epub",
        &epub_bytes(&[
            ("META-INF/container.xml", CONTAINER.as_bytes()),
            ("content.opf", br#"<package><metadata><title>A</title></metadata><manifest><item id="c" href="cover.png" media-type="image/png" properties="cover-image"/></manifest></package>"#),
            ("cover.png", b"\x89PNG fake"),
        ]),
    );
    shelf.write("b.pdf", &simple_pdf("<< /Title (B) >>"));
    shelf.library.sync().unwrap();
    let books = shelf.library.books(&BookFilter::default()).unwrap();
    let (epub_id, pdf_id) = (books[0].id, books[1].id);
    let cover = shelf.library.cover(epub_id).unwrap().unwrap();
    assert_eq!(
        (cover.bytes.as_slice(), cover.media_type.as_str()),
        (&b"\x89PNG fake"[..], "image/png")
    );
    assert!(
        shelf.library.cover(pdf_id).unwrap().is_none(),
        "no render cached yet"
    );
    shelf
        .library
        .store_cover(pdf_id, b"\xFF\xD8\xFF rendered")
        .unwrap();
    let cached = shelf.library.cover(pdf_id).unwrap().unwrap();
    assert_eq!(cached.media_type, "image/jpeg");
    assert!(shelf.library.embedded_pdf_cover(pdf_id).unwrap().is_none());
}
