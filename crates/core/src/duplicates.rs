//! Finding the same book in several files, and merging them.
//!
//! [`Library::duplicate_groups`] proposes groups; nothing changes until the user picks,
//! per group, one of:
//! - [`Library::link_editions`]: catalogue only. The files become one book; the others
//!   are hidden from lists while the primary is available, and no file is touched.
//! - [`Library::keep_one`]: the others go to the recoverable trash.
//! - [`Library::not_duplicates`]: remember that these are different books.
//!
//! Both merges combine tags (minus per-file tags such as `fix title`), notes, and the
//! furthest reading status into the book that stays.
//!
//! Matching is deliberately conservative. Two files match when they are identical,
//! share an ISBN, or have the same title (or one title is a longer form of the other,
//! as with subtitles) by overlapping authors. Any difference in numbers (volume 18 vs
//! 19, issue 01 vs 04) or in series index keeps files apart, except edition numbers,
//! which is what makes a 1st and a 2nd edition match.

use crate::catalog::LISTED;
use crate::error::{Error, Result};
use crate::library::Library;
use crate::metadata::naming;
use crate::model::{Book, BookFilter, CleanupOutcome, DuplicateGroup, Event};
use crate::tags::{PER_FILE_TAGS, join_tags, parse_tags};
use crate::timefmt;
use regex::Regex;
use rusqlite::{OptionalExtension, params};
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

static EDITION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)\b(?:(\d+)\s*(?:st|nd|rd|th)?|first|second|third|fourth|fifth)\s*(?:ed\.?|edition)\b|\b(\d+)ed\b",
    )
    .unwrap()
});
static BRACKETS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\([^)]*\)|\[[^\]]*\]").unwrap());
static NUMBER: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\d+").unwrap());
/// Titles that name a container (slides, scans, Word exports) rather than the book.
static PLACEHOLDER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)diapositiva|powerpoint|presentation|presentaci[oó]n|untitled|nuevo ?doc|microsoft (word|powerpoint)|\.indd|\.pdf|\.docx?\b|\.book\b|\.dvi|djvu document|^\[no data\]|camscanner|jpg->pdf").unwrap()
});

const STATUS_RANK: &[&str] = &["", "unread", "paused", "reading", "finished"];

/// Lowercase and drop the accents common in this library (Spanish, French, German).
fn fold(value: &str) -> String {
    value
        .chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'á' | 'à' | 'ä' | 'â' | 'ã' | 'å' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' | 'õ' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            'ñ' => 'n',
            'ç' => 'c',
            '’' | '\'' => '\0',
            c => c,
        })
        .filter(|c| *c != '\0')
        .collect()
}

fn words(value: &str) -> Vec<String> {
    fold(value)
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

/// A title in comparable form: the whole title and, when it has one, the part before
/// the subtitle. Brackets, edition phrases, punctuation and a leading article go.
#[derive(Debug, Clone, PartialEq)]
struct TitleKey {
    full: String,
    main: Option<String>,
}

fn title_key(title: &str) -> Option<TitleKey> {
    if PLACEHOLDER.is_match(title) || !naming::meaningful_title(title) {
        return None;
    }
    let clean = |value: &str| {
        let unbracketed = BRACKETS.replace_all(value, " ");
        let value = EDITION.replace_all(&unbracketed, " ");
        let mut list = words(&value);
        if list
            .first()
            .is_some_and(|w| ["the", "a", "an", "el", "la", "los", "las"].contains(&w.as_str()))
        {
            list.remove(0);
        }
        list.join(" ")
    };
    let full = clean(title);
    if full.is_empty() {
        return None;
    }
    let main = title
        .split_once(':')
        .map(|(head, _)| clean(head))
        .filter(|m| !m.is_empty() && *m != full);
    Some(TitleKey { full, main })
}

/// One title is the other plus more words (a subtitle without a colon). The shorter
/// must be specific enough to mean something on its own.
fn extends(short: &str, long: &str) -> bool {
    let specific = short.split(' ').count() >= 2 || short.len() >= 10;
    specific && long.starts_with(&format!("{short} "))
}

/// Whether two titles name the same book. Two different subtitles under one main
/// title ("Dork Diaries: Holiday Heartbreak", "Dork Diaries: OMG!") do not.
fn titles_match(a: &[TitleKey], b: &[TitleKey]) -> bool {
    a.iter().any(|x| {
        b.iter().any(|y| {
            x.full == y.full
                || x.main.as_deref() == Some(y.full.as_str())
                || y.main.as_deref() == Some(x.full.as_str())
                || extends(&x.full, &y.full)
                || extends(&y.full, &x.full)
        })
    })
}

/// Name words that identify an author (initials and filler dropped).
fn author_words(author: &str) -> HashSet<String> {
    const FILLER: &[&str] = &[
        "and", "the", "with", "phd", "unknown", "editor", "editors", "foreword",
    ];
    words(author)
        .into_iter()
        .filter(|w| {
            w.len() >= 3 && w.chars().all(char::is_alphabetic) && !FILLER.contains(&w.as_str())
        })
        .collect()
}

/// Numbers that tell volumes and issues apart; edition numbers are not among them.
fn numbers(book: &Book) -> Vec<u64> {
    // Bracketed text is release detail ("(2020)", "(Digital)"), not a volume.
    let text = format!("{} {}", book.title, book.author);
    let text = BRACKETS.replace_all(&text, " ");
    let text = EDITION.replace_all(&text, " ");
    let mut list: Vec<u64> = NUMBER
        .find_iter(&text)
        .filter_map(|m| m.as_str().parse().ok())
        .collect();
    list.sort_unstable();
    list
}

fn edition_number(book: &Book) -> u32 {
    EDITION
        .captures(&format!("{} {}", book.title, book.filename))
        .map(|c| {
            if let Some(n) = c.get(1).or_else(|| c.get(2)) {
                return n.as_str().parse().unwrap_or(1);
            }
            match fold(&c[0]).split_whitespace().next() {
                Some("second") => 2,
                Some("third") => 3,
                Some("fourth") => 4,
                Some("fifth") => 5,
                _ => 1,
            }
        })
        .unwrap_or(1)
}

struct Candidate {
    book: Book,
    keys: Vec<TitleKey>,
    authors: HashSet<String>,
    numbers: Vec<u64>,
    fingerprint: String,
    isbn: String,
}

impl Candidate {
    fn new(book: Book, fingerprint: String, isbn: String) -> Self {
        let mut keys: Vec<TitleKey> = title_key(&book.title).into_iter().collect();
        // The file name often carries the real title when the embedded one is a
        // subtitle or a placeholder. Some files are named `Title - Author`, though, so
        // a name-derived title must share a real word with the embedded one.
        let (name_title, _) = naming::display_metadata(&book.filename);
        if let Some(key) = title_key(&name_title) {
            let significant = |k: &TitleKey| -> HashSet<String> {
                k.full
                    .split(' ')
                    .filter(|w| w.len() >= 4)
                    .map(str::to_string)
                    .collect()
            };
            let related = keys
                .first()
                .is_none_or(|own| !significant(own).is_disjoint(&significant(&key)));
            if related && !keys.contains(&key) {
                keys.push(key);
            }
        }
        Candidate {
            authors: author_words(&book.author),
            numbers: numbers(&book),
            keys,
            fingerprint,
            isbn: naming::normalize_isbn(&isbn),
            book,
        }
    }

    /// Why `self` and `other` look like one book, if they do.
    fn matches(&self, other: &Candidate) -> Option<&'static str> {
        if !self.fingerprint.is_empty() && self.fingerprint == other.fingerprint {
            return Some("identical");
        }
        if !self.isbn.is_empty() && self.isbn == other.isbn {
            return Some("isbn");
        }
        if self.numbers != other.numbers {
            return None;
        }
        let (a, b) = (&self.book.series_index, &other.book.series_index);
        if !a.is_empty() && !b.is_empty() && a != b {
            return None;
        }
        if self.authors.is_empty() || other.authors.is_empty() {
            // Without an author to compare, only an exact title is evidence enough.
            let exact = self
                .keys
                .iter()
                .any(|k| other.keys.iter().any(|o| o.full == k.full));
            return (exact && self.authors.is_empty() && other.authors.is_empty())
                .then_some("title");
        }
        if self.authors.is_disjoint(&other.authors) {
            return None;
        }
        titles_match(&self.keys, &other.keys).then_some("title")
    }
}

fn find(parent: &mut [usize], i: usize) -> usize {
    if parent[i] != i {
        let root = find(parent, parent[i]);
        parent[i] = root;
    }
    parent[i]
}

fn has_user_data(book: &Book) -> bool {
    !book.status.is_empty() || !book.notes.is_empty() || {
        let tags = parse_tags(&book.tags);
        tags.iter()
            .any(|t| !PER_FILE_TAGS.contains(&t.to_lowercase().as_str()))
    }
}

fn format_rank(format: &str) -> u8 {
    match format {
        "epub" => 3,
        "pdf" => 2,
        "azw3" | "mobi" | "azw" => 1,
        _ => 0,
    }
}

fn suggest(books: &[Book]) -> i64 {
    books
        .iter()
        .max_by_key(|b| {
            (
                edition_number(b),
                has_user_data(b),
                format_rank(&b.format),
                b.size,
            )
        })
        .map_or(0, |b| b.id)
}

/// The catalogue fields a merge combines, read from the books that will be folded in.
struct Merged {
    status: String,
    tags: String,
    notes: String,
}

fn merge_user_data(keep: &Book, others: &[Book]) -> Merged {
    let mut tags = parse_tags(&keep.tags);
    for other in others {
        tags.extend(
            parse_tags(&other.tags)
                .into_iter()
                .filter(|t| !PER_FILE_TAGS.contains(&t.to_lowercase().as_str())),
        );
    }
    let status = std::iter::once(keep)
        .chain(others)
        .map(|b| b.status.as_str())
        .max_by_key(|s| STATUS_RANK.iter().position(|r| r == s).unwrap_or(0))
        .unwrap_or("")
        .to_string();
    let mut notes: Vec<&str> = Vec::new();
    for note in std::iter::once(keep).chain(others).map(|b| b.notes.trim()) {
        if !note.is_empty() && !notes.contains(&note) {
            notes.push(note);
        }
    }
    Merged {
        status,
        tags: join_tags(&parse_tags(&join_tags(&tags))),
        notes: notes.join("\n\n"),
    }
}

impl Library {
    /// Groups of files that look like one book. Reads only.
    pub fn duplicate_groups(&self) -> Result<Vec<DuplicateGroup>> {
        let books: Vec<Book> = self
            .books(&BookFilter::default())?
            .into_iter()
            .filter(|b| b.available)
            .collect();
        let connection = self.connection()?;
        let mut extra: HashMap<i64, (String, String)> = HashMap::new();
        let mut statement = connection.prepare(
            "SELECT b.id, b.fingerprint, COALESCE(m.isbn, '') FROM books b LEFT JOIN book_metadata m ON m.book_id = b.id",
        )?;
        for row in statement.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get(1)?, r.get(2)?)))? {
            let (id, fingerprint, isbn) = row?;
            extra.insert(id, (fingerprint, isbn));
        }
        let mut dismissed: HashSet<(i64, i64)> = HashSet::new();
        let mut statement = connection.prepare("SELECT book_a, book_b FROM not_duplicates")?;
        for row in statement.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))? {
            dismissed.insert(row?);
        }

        let candidates: Vec<Candidate> = books
            .into_iter()
            .map(|book| {
                let (fingerprint, isbn) = extra.remove(&book.id).unwrap_or_default();
                Candidate::new(book, fingerprint, isbn)
            })
            .collect();
        let mut parent: Vec<usize> = (0..candidates.len()).collect();
        let mut why: HashMap<usize, HashSet<&'static str>> = HashMap::new();
        for i in 0..candidates.len() {
            for j in i + 1..candidates.len() {
                let pair = {
                    let (a, b) = (candidates[i].book.id, candidates[j].book.id);
                    (a.min(b), a.max(b))
                };
                if dismissed.contains(&pair) {
                    continue;
                }
                if let Some(reason) = candidates[i].matches(&candidates[j]) {
                    let (ri, rj) = (find(&mut parent, i), find(&mut parent, j));
                    parent[ri] = rj;
                    why.entry(i).or_default().insert(reason);
                    why.entry(j).or_default().insert(reason);
                }
            }
        }
        let mut members: HashMap<usize, Vec<usize>> = HashMap::new();
        for i in 0..candidates.len() {
            let root = find(&mut parent, i);
            members.entry(root).or_default().push(i);
        }
        let mut groups: Vec<DuplicateGroup> = members
            .into_values()
            .filter(|m| m.len() > 1)
            .map(|m| {
                let reasons: HashSet<&str> =
                    m.iter().flat_map(|i| why[i].iter().copied()).collect();
                let books: Vec<Book> = m.iter().map(|i| candidates[*i].book.clone()).collect();
                let formats: HashSet<&str> = books.iter().map(|b| b.format.as_str()).collect();
                let editions: HashSet<u32> = books.iter().map(edition_number).collect();
                let (reason, confidence) = if reasons == HashSet::from(["identical"]) {
                    ("Identical files", "high")
                } else if reasons.contains("isbn") && !reasons.contains("title") {
                    ("Same ISBN", "high")
                } else if editions.len() > 1 {
                    ("Different editions", "medium")
                } else if formats.len() == books.len() {
                    ("Same book in different formats", "medium")
                } else {
                    ("Same title and author", "medium")
                };
                DuplicateGroup {
                    reason: reason.to_string(),
                    confidence: confidence.to_string(),
                    suggested: suggest(&books),
                    books,
                }
            })
            .collect();
        for group in &mut groups {
            group
                .books
                .sort_by_key(|b| (b.id != group.suggested, b.format.clone(), b.id));
        }
        groups.sort_by(|a, b| {
            (a.confidence != "high", a.books[0].title.to_lowercase())
                .cmp(&(b.confidence != "high", b.books[0].title.to_lowercase()))
        });
        Ok(groups)
    }

    /// Books by id, all of which must be available and listed (not already hidden).
    fn merge_inputs(&self, keep: i64, others: &[i64]) -> Result<(Book, Vec<Book>)> {
        if others.is_empty() {
            return Err(Error::Invalid("choose at least one other file".into()));
        }
        let mut seen = HashSet::from([keep]);
        if others.iter().any(|id| !seen.insert(*id)) {
            return Err(Error::Invalid("a book cannot be merged with itself".into()));
        }
        let load = |id: i64| -> Result<Book> {
            let book = self
                .book(id)
                .map_err(|_| Error::Conflict("the duplicate list is stale; refresh it".into()))?;
            if !book.book.available {
                return Err(Error::Conflict(
                    "a file in this group is no longer available; sync first".into(),
                ));
            }
            Ok(book.book)
        };
        let keep_book = load(keep)?;
        let other_books = others
            .iter()
            .map(|id| load(*id))
            .collect::<Result<Vec<_>>>()?;
        Ok((keep_book, other_books))
    }

    /// Make `others` editions of `primary`: one book in the catalogue, every file kept.
    /// Editions already linked to any of them move to `primary`. Catalogue only.
    pub fn link_editions(&self, primary: i64, others: &[i64]) -> Result<()> {
        let (keep, other_books) = self.merge_inputs(primary, others)?;
        let merged = merge_user_data(&keep, &other_books);
        let mut connection = self.connection()?;
        let transaction = connection.transaction()?;
        let now = timefmt::now_nano();
        // The primary must not itself be someone's edition any more.
        transaction.execute("DELETE FROM book_editions WHERE book_id = ?1", [primary])?;
        for id in others {
            transaction.execute(
                "UPDATE book_editions SET primary_id = ?1 WHERE primary_id = ?2",
                params![primary, id],
            )?;
            transaction.execute(
                "INSERT OR REPLACE INTO book_editions (book_id, primary_id, linked_at) VALUES (?1, ?2, ?3)",
                params![id, primary, now],
            )?;
        }
        transaction.execute(
            "UPDATE books SET status = ?1, tags = ?2, notes = ?3 WHERE id = ?4",
            params![merged.status, merged.tags, merged.notes, primary],
        )?;
        transaction.commit()?;
        self.emit(Event::CatalogChanged);
        Ok(())
    }

    /// Show a linked edition as its own book again. The pair is remembered as
    /// different books, so the duplicate review does not propose it straight back.
    pub fn unlink_edition(&self, id: i64) -> Result<()> {
        let mut connection = self.connection()?;
        let transaction = connection.transaction()?;
        let primary: i64 = transaction
            .query_row(
                "SELECT primary_id FROM book_editions WHERE book_id = ?1",
                [id],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(|| Error::Conflict("this file is not linked to another book".into()))?;
        transaction.execute("DELETE FROM book_editions WHERE book_id = ?1", [id])?;
        transaction.execute(
            "INSERT OR IGNORE INTO not_duplicates (book_a, book_b) VALUES (?1, ?2)",
            params![id.min(primary), id.max(primary)],
        )?;
        transaction.commit()?;
        self.emit(Event::CatalogChanged);
        Ok(())
    }

    /// Keep `keep` and move `others` to the trash, after folding their tags, status and
    /// notes into `keep`. The trash move is all-or-nothing; nothing is merged if it fails.
    pub fn keep_one(&self, keep: i64, others: &[i64]) -> Result<CleanupOutcome> {
        let (keep_book, other_books) = self.merge_inputs(keep, others)?;
        let merged = merge_user_data(&keep_book, &other_books);
        let outcome = self.delete_books(others)?;
        let connection = self.connection()?;
        connection.execute("DELETE FROM book_editions WHERE book_id = ?1", [keep])?;
        connection.execute(
            "UPDATE books SET status = ?1, tags = ?2, notes = ?3 WHERE id = ?4",
            params![merged.status, merged.tags, merged.notes, keep],
        )?;
        self.emit(Event::CatalogChanged);
        Ok(outcome)
    }

    /// Remember that these books are different, so the review stops grouping them.
    pub fn not_duplicates(&self, ids: &[i64]) -> Result<()> {
        if ids.len() < 2 {
            return Err(Error::Invalid("choose at least two books".into()));
        }
        let mut connection = self.connection()?;
        let transaction = connection.transaction()?;
        for (i, a) in ids.iter().enumerate() {
            for b in &ids[i + 1..] {
                if a != b {
                    transaction.execute(
                        "INSERT OR IGNORE INTO not_duplicates (book_a, book_b) VALUES (?1, ?2)",
                        params![a.min(b), a.max(b)],
                    )?;
                }
            }
        }
        transaction.commit()?;
        Ok(())
    }

    /// How many books are hidden as linked editions (for a status line).
    pub fn linked_edition_count(&self) -> Result<u32> {
        Ok(self.connection()?.query_row(
            &format!("SELECT COUNT(*) FROM books b WHERE b.available = 1 AND NOT ({LISTED})"),
            [],
            |r| r.get(0),
        )?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn book(id: i64, title: &str, author: &str, format: &str) -> Book {
        Book {
            id,
            title: title.into(),
            author: author.into(),
            format: format.into(),
            filename: format!("{author} - {title}.{format}"),
            ..Book::default()
        }
    }

    fn same(a: &Book, b: &Book) -> bool {
        let a = Candidate::new(a.clone(), String::new(), String::new());
        let b = Candidate::new(b.clone(), String::new(), String::new());
        a.matches(&b).is_some()
    }

    #[test]
    fn formats_editions_and_subtitles_match() {
        let pairs = [
            (
                ("The Let Them Theory", "Mel Robbins", "pdf"),
                ("The Let Them Theory", "Mel Robbins", "epub"),
            ),
            (
                ("A Philosophy of Software Design", "John Ousterhout", "pdf"),
                (
                    "A Philosophy of Software Design, 2nd Edition",
                    "John K. Ousterhout",
                    "pdf",
                ),
            ),
            (
                (
                    "Superintelligence Paths, Dangers, Strategies",
                    "Nick Bostrom",
                    "pdf",
                ),
                (
                    "Superintelligence: Paths, Dangers, Strategies",
                    "Nick Bostrom",
                    "pdf",
                ),
            ),
            (
                ("I am Malala", "Christina Lamb", "pdf"),
                (
                    "I am Malala: The Story of the Girl",
                    "Malala Yousafzai & Christina Lamb",
                    "epub",
                ),
            ),
            (
                (
                    "Software Architecture: The Hard Parts",
                    "Neal Ford, Mark Richards",
                    "pdf",
                ),
                (
                    "Software Architecture: the Hard Parts",
                    "Ford, Neal;Richards, Mark",
                    "pdf",
                ),
            ),
            (
                ("Quiet Leadership", "Carlo Ancelotti", "epub"),
                (
                    "Quiet Leadership: Winning Hearts, Minds and Matches",
                    "Carlo Ancelotti",
                    "pdf",
                ),
            ),
        ];
        for ((t1, a1, f1), (t2, a2, f2)) in pairs {
            assert!(
                same(&book(1, t1, a1, f1), &book(2, t2, a2, f2)),
                "{t1} / {t2}"
            );
        }
    }

    #[test]
    fn volumes_issues_and_different_books_stay_apart() {
        let pairs = [
            (
                (
                    "Demon Slayer: Kimetsu No Yaiba, Vol. 18",
                    "Koyoharu Gotouge",
                ),
                (
                    "Demon Slayer: Kimetsu No Yaiba, Vol. 19",
                    "Koyoharu Gotouge",
                ),
            ),
            (
                ("Transformers Beast Wars - Ascending", "01 (2007)"),
                ("Transformers Beast Wars - Ascending", "04 (2007)"),
            ),
            (
                ("Naruto v03 (2004) (Digital)", "KCC"),
                ("Naruto v04 (2004) (Digital)", "KCC"),
            ),
            (
                ("Antologia", "Poesia y vida"),
                ("Antologia", "Poemas que cuentan historias"),
            ),
            (
                ("COUSINS - DONDE ESTA EL PANDA DE MAISY", "Lucy Cousins"),
                ("COUSINS - La nochebuena de Maisy", "Lucy Cousins"),
            ),
            (("Diapositiva 1", "Jacinta"), ("Diapositiva 1", "Jacinta")),
            (
                ("Clean Code", "Robert C. Martin"),
                ("Clean Architecture", "Robert C. Martin"),
            ),
            (
                ("Dork Diaries 11", "Rachel Renée Russell"),
                ("Dork Diaries 12", "Rachel Renée Russell"),
            ),
            (
                (
                    "Dork Diaries OMG!: All About Me Diary!",
                    "Russell, Rachel Renée",
                ),
                ("Dork Diaries: Holiday Heartbreak", "Rachel Renee Russell"),
            ),
        ];
        for ((t1, a1), (t2, a2)) in pairs {
            assert!(
                !same(&book(1, t1, a1, "pdf"), &book(2, t2, a2, "pdf")),
                "{t1} / {t2}"
            );
        }
    }

    #[test]
    fn title_first_file_names_do_not_link_unrelated_books() {
        let mut rory = book(1, "Rory Branagan", "Ralph Lazar", "epub");
        rory.filename = "Rory Branagan (Detective) - Andrew Clover.epub".into();
        let mut squad = book(2, "The Dog Squad", "Ralph Lazar", "epub");
        squad.filename = "The Dog Squad - Andrew Clover.epub".into();
        assert!(!same(&rory, &squad));
        // ...while a real title in the file name still counts.
        let mut habits = book(
            3,
            "An Easy & Proven Way to Build Good Habits",
            "James Clear",
            "epub",
        );
        habits.filename = "James Clear - Atomic Habits Tiny Changes, Remarkable Results An Easy & Proven Way to Build Good Habits.epub".into();
        assert!(same(
            &habits,
            &book(
                4,
                "Atomic Habits: Tiny Changes, Remarkable Results",
                "James Clear",
                "pdf"
            )
        ));
    }

    #[test]
    fn suggestion_prefers_newer_editions_then_epub() {
        let first = book(1, "Design", "X", "epub");
        let second = book(2, "Design, 2nd Edition", "X", "pdf");
        assert_eq!(suggest(&[first.clone(), second]), 2);
        let pdf = book(3, "Design", "X", "pdf");
        assert_eq!(suggest(&[pdf, first]), 1);
    }

    #[test]
    fn merging_combines_user_data() {
        let mut keep = book(1, "T", "A", "epub");
        keep.tags = "programming, fix title".into();
        keep.notes = "mine".into();
        keep.status = "unread".into();
        let mut other = book(2, "T", "A", "pdf");
        other.tags = "Programming, agile, needs review".into();
        other.notes = "other".into();
        other.status = "finished".into();
        let merged = merge_user_data(&keep, &[other]);
        assert_eq!(merged.tags, "programming, fix title, agile");
        assert_eq!(merged.status, "finished");
        assert_eq!(merged.notes, "mine\n\nother");
    }
}
