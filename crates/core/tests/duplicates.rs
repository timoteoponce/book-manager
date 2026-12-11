//! Duplicate review: grouping, linking editions, keeping one, and dismissing.

mod common;
use book_manager_core::{BookFilter, BookUpdate, Error};
use common::*;

fn id_of(shelf: &Shelf, path: &str) -> i64 {
    shelf.sql(&format!("SELECT id FROM books WHERE path = '{path}'"))
}

fn listed(shelf: &Shelf) -> Vec<String> {
    let mut paths: Vec<String> = shelf
        .library
        .books(&BookFilter::default())
        .unwrap()
        .into_iter()
        .map(|b| b.path)
        .collect();
    paths.sort();
    paths
}

fn tag(shelf: &Shelf, id: i64, tags: &str, status: &str, notes: &str) {
    shelf
        .library
        .update_book(
            id,
            &BookUpdate {
                status: status.into(),
                tags: tags.into(),
                notes: notes.into(),
            },
        )
        .unwrap();
}

/// A shelf with one book in two formats, plus an unrelated book.
fn shelf_with_pair() -> (Shelf, i64, i64) {
    let shelf = Shelf::new();
    shelf.write(
        "Self-Help/Mel Robbins - The Let Them Theory.epub",
        b"epub bytes",
    );
    shelf.write(
        "Self-Help/Mel Robbins - The Let Them Theory.pdf",
        b"pdf bytes",
    );
    shelf.write("Other/Someone - Something Else.pdf", b"other");
    shelf.library.sync().unwrap();
    let epub = id_of(&shelf, "Self-Help/Mel Robbins - The Let Them Theory.epub");
    let pdf = id_of(&shelf, "Self-Help/Mel Robbins - The Let Them Theory.pdf");
    (shelf, epub, pdf)
}

#[test]
fn groups_formats_and_suggests_the_epub() {
    let (shelf, epub, pdf) = shelf_with_pair();
    let groups = shelf.library.duplicate_groups().unwrap();
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].reason, "Same book in different formats");
    assert_eq!(groups[0].suggested, epub);
    let ids: Vec<i64> = groups[0].books.iter().map(|b| b.id).collect();
    assert_eq!(ids, vec![epub, pdf], "suggested book first");
}

#[test]
fn linking_hides_the_other_file_and_combines_user_data() {
    let (shelf, epub, pdf) = shelf_with_pair();
    tag(&shelf, epub, "self-help", "", "");
    tag(&shelf, pdf, "favourite, fix title", "finished", "great");
    shelf.library.link_editions(epub, &[pdf]).unwrap();

    assert_eq!(
        listed(&shelf),
        vec![
            "Other/Someone - Something Else.pdf",
            "Self-Help/Mel Robbins - The Let Them Theory.epub"
        ]
    );
    let detail = shelf.library.book(epub).unwrap();
    assert_eq!(detail.book.editions, 1);
    assert_eq!(
        detail.editions.iter().map(|b| b.id).collect::<Vec<_>>(),
        vec![pdf]
    );
    assert_eq!(
        (
            detail.book.tags.as_str(),
            detail.book.status.as_str(),
            detail.book.notes.as_str()
        ),
        ("self-help, favourite", "finished", "great"),
        "per-file tags such as `fix title` are not carried over"
    );
    // The hidden file still knows its book, and both files are untouched on disk.
    assert_eq!(shelf.library.book(pdf).unwrap().editions[0].id, epub);
    assert!(exists(
        &shelf.path("Self-Help/Mel Robbins - The Let Them Theory.pdf")
    ));
    // Hidden editions do not count in tags, nor show up again in reviews.
    let tags = shelf.library.tags().unwrap();
    assert!(tags.iter().all(|t| t.name != "fix title"));
    assert!(shelf.library.duplicate_groups().unwrap().is_empty());
    assert!(shelf.library.cleanup_candidates().unwrap().is_empty());
    // Links survive a sync and a rename of the hidden file.
    std::fs::rename(
        shelf.path("Self-Help/Mel Robbins - The Let Them Theory.pdf"),
        shelf.path("Self-Help/Let Them (scan).pdf"),
    )
    .unwrap();
    shelf.library.sync().unwrap();
    assert_eq!(shelf.library.book(epub).unwrap().book.editions, 1);
    assert_eq!(listed(&shelf).len(), 2);
}

#[test]
fn unlinking_shows_the_file_again_and_remembers_the_decision() {
    let (shelf, epub, pdf) = shelf_with_pair();
    shelf.library.link_editions(epub, &[pdf]).unwrap();
    shelf.library.unlink_edition(pdf).unwrap();
    assert_eq!(listed(&shelf).len(), 3);
    assert!(
        shelf.library.duplicate_groups().unwrap().is_empty(),
        "not proposed straight back"
    );
    assert!(matches!(
        shelf.library.unlink_edition(pdf),
        Err(Error::Conflict(_))
    ));
}

#[test]
fn an_edition_reappears_when_its_primary_goes_away() {
    let (shelf, epub, pdf) = shelf_with_pair();
    shelf.library.link_editions(epub, &[pdf]).unwrap();
    shelf.library.delete_books(&[epub]).unwrap();
    assert!(
        listed(&shelf).contains(&"Self-Help/Mel Robbins - The Let Them Theory.pdf".to_string())
    );
}

#[test]
fn relinking_moves_existing_editions_to_the_new_primary() {
    let shelf = Shelf::new();
    for ext in ["epub", "pdf", "mobi"] {
        shelf.write(
            &format!("A/Nick Bostrom - Superintelligence.{ext}"),
            ext.as_bytes(),
        );
    }
    shelf.library.sync().unwrap();
    let [epub, pdf, mobi] = ["epub", "pdf", "mobi"]
        .map(|e| id_of(&shelf, &format!("A/Nick Bostrom - Superintelligence.{e}")));
    shelf.library.link_editions(pdf, &[mobi]).unwrap();
    shelf.library.link_editions(epub, &[pdf]).unwrap();
    let detail = shelf.library.book(epub).unwrap();
    assert_eq!(detail.book.editions, 2);
    assert_eq!(
        listed(&shelf),
        vec!["A/Nick Bostrom - Superintelligence.epub"]
    );
}

#[test]
fn keeping_one_trashes_the_others_recoverably() {
    let (shelf, epub, pdf) = shelf_with_pair();
    tag(&shelf, pdf, "favourite", "reading", "page 40");
    let outcome = shelf.library.keep_one(epub, &[pdf]).unwrap();
    assert_eq!(outcome.moved_to_trash, 1);
    assert!(!exists(
        &shelf.path("Self-Help/Mel Robbins - The Let Them Theory.pdf")
    ));
    let kept = shelf.library.book(epub).unwrap().book;
    assert_eq!(
        (
            kept.tags.as_str(),
            kept.status.as_str(),
            kept.notes.as_str()
        ),
        ("favourite", "reading", "page 40")
    );
    assert_eq!(listed(&shelf).len(), 2);

    let restored = shelf.library.restore_trash_run(&outcome.trash_run).unwrap();
    assert_eq!(restored, 1);
    assert!(exists(
        &shelf.path("Self-Help/Mel Robbins - The Let Them Theory.pdf")
    ));
}

#[test]
fn stale_or_invalid_merges_change_nothing() {
    let (shelf, epub, pdf) = shelf_with_pair();
    tag(&shelf, pdf, "favourite", "", "");
    std::fs::remove_file(shelf.path("Self-Help/Mel Robbins - The Let Them Theory.pdf")).unwrap();
    shelf.library.sync().unwrap();
    for result in [
        shelf.library.keep_one(epub, &[pdf]).map(|_| ()),
        shelf.library.link_editions(epub, &[pdf]),
    ] {
        assert!(matches!(result, Err(Error::Conflict(_))), "{result:?}");
    }
    assert_eq!(
        shelf.library.book(epub).unwrap().book.tags,
        "",
        "nothing merged"
    );
    assert!(matches!(
        shelf.library.keep_one(epub, &[epub]),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        shelf.library.link_editions(epub, &[]),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        shelf.library.keep_one(epub, &[999]),
        Err(Error::Conflict(_))
    ));
}

#[test]
fn not_duplicates_is_remembered() {
    let (shelf, epub, pdf) = shelf_with_pair();
    shelf.library.not_duplicates(&[epub, pdf]).unwrap();
    assert!(shelf.library.duplicate_groups().unwrap().is_empty());
    assert_eq!(listed(&shelf).len(), 3);
}
