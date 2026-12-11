//! Adding books from outside the bookshelf.
//!
//! [`Library::import_preview`] reads each file and proposes where it should go: the
//! folder that already holds its series or its author, an `Author - Title.ext` name
//! (the convention sync parses back), and tags borrowed from those neighbours.
//! Nothing is written until [`Library::import_books`], which **copies** the files
//! (the originals are never touched), refuses to overwrite anything, removes its own
//! copies again if any copy fails, and then syncs so the books are indexed.

use crate::error::{Error, Result};
use crate::fsutil;
use crate::library::{APP_DATA_DIR, Library};
use crate::metadata::{self, naming};
use crate::model::{Event, ImportItem, ImportOutcome, ImportProposal};
use crate::sync::SUPPORTED_EXTENSIONS;
use crate::tags::{join_tags, parse_tags};
use rusqlite::{OptionalExtension, params};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// Where books with no known series or author go.
pub const DEFAULT_IMPORT_FOLDER: &str = "Uncategorized";

/// Tags that describe one file's state, not its content, so they are never inherited.
const PER_FILE_TAGS: &[&str] = &["fix title", "needs review"];

/// `Author - Title.ext`, or `Title.ext` without a usable author.
pub fn import_filename(title: &str, author: &str, source_name: &str) -> String {
    let ext = naming::go_ext(source_name).to_lowercase();
    let title = if title.trim().is_empty() {
        naming::stem(source_name)
    } else {
        title
    };
    let title = naming::sanitize_path_part(title);
    let author = author.trim();
    if author.is_empty() || author.eq_ignore_ascii_case("unknown") {
        format!("{title}{ext}")
    } else {
        format!("{} - {title}{ext}", naming::sanitize_path_part(author))
    }
}

/// A folder path relative to the root that stays inside it and outside the app data.
fn valid_folder(folder: &str) -> bool {
    if folder == "." {
        return true;
    }
    !folder.is_empty()
        && folder.split('/').all(|part| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && part != APP_DATA_DIR
                && naming::sanitize_path_part(part) == part
        })
}

fn valid_filename(filename: &str, source: &Path) -> bool {
    let source_ext = source
        .file_name()
        .and_then(|n| n.to_str())
        .map(|n| naming::go_ext(n).to_lowercase())
        .unwrap_or_default();
    naming::sanitize_path_part(filename) == filename
        && !filename.starts_with('.')
        && naming::go_ext(filename).to_lowercase() == source_ext
}

fn supported(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    let ext = naming::go_ext(name).to_lowercase();
    SUPPORTED_EXTENSIONS
        .contains(&ext.as_str())
        .then(|| ext.trim_start_matches('.').to_string())
}

/// A series name without an `Author - ` prefix (`Masashi Kishimoto - Naruto` -> `Naruto`).
fn series_name(value: &str) -> String {
    match value.split_once(" - ") {
        Some((_, rest)) if !rest.trim().is_empty() => rest.trim().to_string(),
        _ => value.trim().to_string(),
    }
}

/// Insert ` (2)`, ` (3)`… before the extension until `taken` says the name is free.
fn unique_name(filename: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(filename) {
        return filename.to_string();
    }
    let (stem, ext) = (naming::stem(filename), naming::go_ext(filename));
    (2..)
        .map(|n| format!("{stem} ({n}){ext}"))
        .find(|candidate| !taken(candidate))
        .unwrap()
}

/// The library's existing books, as needed to place new ones.
struct Neighbours {
    /// lowercased series name or series folder name -> (folder, tags) of its books.
    series: HashMap<String, Vec<(String, String)>>,
    /// lowercased author -> (folder, tags) of their books.
    authors: HashMap<String, Vec<(String, String)>>,
    fingerprints: HashMap<String, (i64, String)>,
}

impl Neighbours {
    fn load(library: &Library) -> Result<Self> {
        let connection = library.connection()?;
        let mut statement = connection.prepare(
            "SELECT b.id, b.folder, b.title, b.author, b.tags, b.fingerprint, COALESCE(m.series, '')
             FROM books b LEFT JOIN book_metadata m ON m.book_id = b.id WHERE b.available = 1",
        )?;
        let mut neighbours = Neighbours {
            series: HashMap::new(),
            authors: HashMap::new(),
            fingerprints: HashMap::new(),
        };
        for row in statement.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
            ))
        })? {
            let (id, folder, title, author, tags, fingerprint, series) = row?;
            let entry = (folder.clone(), tags);
            if !series.trim().is_empty() {
                neighbours
                    .series
                    .entry(series.trim().to_lowercase())
                    .or_default()
                    .push(entry.clone());
            }
            // A sub-folder such as `Manga & Comics/Naruto` names a series too.
            if let Some((_, leaf)) = folder.rsplit_once('/') {
                neighbours
                    .series
                    .entry(leaf.to_lowercase())
                    .or_default()
                    .push(entry.clone());
            }
            let author = author.trim().to_lowercase();
            if !author.is_empty() && author != "unknown" {
                neighbours.authors.entry(author).or_default().push(entry);
            }
            if !fingerprint.is_empty() {
                neighbours.fingerprints.insert(fingerprint, (id, title));
            }
        }
        Ok(neighbours)
    }

    /// The most common folder among `books`, and the tags most of that folder's books share.
    fn place(books: &[(String, String)]) -> (String, String) {
        let mut counts: HashMap<&str, usize> = HashMap::new();
        for (folder, _) in books {
            *counts.entry(folder.as_str()).or_default() += 1;
        }
        let folder = counts
            .iter()
            .max_by(|a, b| a.1.cmp(b.1).then_with(|| b.0.cmp(a.0)))
            .map(|(folder, _)| folder.to_string())
            .unwrap_or_default();
        let in_folder: Vec<&String> = books
            .iter()
            .filter(|(f, _)| *f == folder)
            .map(|(_, tags)| tags)
            .collect();
        let mut tag_counts: HashMap<String, (String, usize)> = HashMap::new();
        let mut order = Vec::new();
        for tags in &in_folder {
            for tag in parse_tags(tags) {
                let key = tag.to_lowercase();
                if PER_FILE_TAGS.contains(&key.as_str()) {
                    continue;
                }
                let slot = tag_counts.entry(key.clone()).or_insert_with(|| {
                    order.push(key.clone());
                    (tag, 0)
                });
                slot.1 += 1;
            }
        }
        let shared: Vec<String> = order
            .iter()
            .filter(|key| tag_counts[*key].1 * 2 > in_folder.len())
            .map(|key| tag_counts[key].0.clone())
            .collect();
        (folder, join_tags(&shared))
    }
}

impl Library {
    /// Existing book folders, for a destination picker.
    pub fn folders(&self) -> Result<Vec<String>> {
        let connection = self.connection()?;
        let mut statement = connection.prepare(
            "SELECT DISTINCT folder FROM books WHERE available = 1 ORDER BY folder COLLATE NOCASE",
        )?;
        let folders = statement
            .query_map([], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(folders)
    }

    /// Propose a destination, name and tags for each file. Reads the files; writes nothing.
    pub fn import_preview(&self, sources: &[PathBuf]) -> Result<Vec<ImportProposal>> {
        let neighbours = Neighbours::load(self)?;
        let mut planned: HashSet<String> = HashSet::new();
        let mut proposals = Vec::new();
        for source in sources {
            let source_text = source.display().to_string();
            let Some(format) = supported(source).filter(|_| source.is_file()) else {
                proposals.push(ImportProposal {
                    source: source_text,
                    problem: "not a supported book file".into(),
                    ..ImportProposal::default()
                });
                continue;
            };
            if source
                .canonicalize()
                .is_ok_and(|path| path.starts_with(self.root()))
            {
                proposals.push(ImportProposal {
                    source: source_text,
                    format,
                    problem: "already inside the bookshelf; use Sync instead".into(),
                    ..ImportProposal::default()
                });
                continue;
            }
            let name = source
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default()
                .to_string();
            let (title, author) = metadata::sync_title_author(source, &name, &format);
            // A file already named `Author - Title.ext` was named by a person; embedded
            // metadata is often a converter's (author "KCC", title "Naruto v03 (Digital)").
            let (name_title, name_author) = naming::display_metadata(&name);
            let named = !name_author.is_empty() && !name_title.is_empty();
            let extracted = metadata::extract(source, &format).unwrap_or_default();
            let series_candidates = [
                extracted.series.clone(),
                series_name(&naming::series_from_filename(source).0),
                series_name(&naming::series_from_filename(Path::new(&title)).0),
            ];
            let series = series_candidates
                .iter()
                .find(|s| !s.trim().is_empty())
                .cloned()
                .unwrap_or_default();
            let fingerprint = fsutil::fingerprint(source)?;
            let duplicate = neighbours.fingerprints.get(&fingerprint);

            let by_series = series_candidates.iter().find_map(|s| {
                let key = s.trim().to_lowercase();
                neighbours.series.get(&key).map(|books| (s.trim(), books))
            });
            let by_author = [name_author.as_str(), author.as_str()]
                .into_iter()
                .filter(|a| !a.trim().is_empty())
                .find_map(|a| {
                    neighbours
                        .authors
                        .get(&a.trim().to_lowercase())
                        .map(|books| (a.trim(), books))
                });
            let (folder, tags, reason) = if let Some((series, books)) = by_series {
                let (folder, tags) = Neighbours::place(books);
                (
                    folder,
                    tags,
                    format!("same series as other books ({series})"),
                )
            } else if let Some((author, books)) = by_author {
                let (folder, tags) = Neighbours::place(books);
                (folder, tags, format!("where your other {author} books are"))
            } else {
                (
                    DEFAULT_IMPORT_FOLDER.to_string(),
                    String::new(),
                    "no matching series or author yet".to_string(),
                )
            };
            let base = if named {
                import_filename(&name_title, &name_author, &name)
            } else {
                import_filename(&title, &author, &name)
            };
            let filename = unique_name(&base, |candidate| {
                let relative = if folder == "." {
                    candidate.to_string()
                } else {
                    format!("{folder}/{candidate}")
                };
                planned.contains(&relative.to_lowercase())
                    || fs::symlink_metadata(self.absolute(&relative)).is_ok()
            });
            let relative = if folder == "." {
                filename.clone()
            } else {
                format!("{folder}/{filename}")
            };
            planned.insert(relative.to_lowercase());
            proposals.push(ImportProposal {
                source: source_text,
                title,
                author,
                format,
                series,
                folder,
                filename,
                tags,
                reason,
                duplicate_of: duplicate.map(|(id, _)| *id),
                duplicate_title: duplicate.map(|(_, t)| t.clone()).unwrap_or_default(),
                problem: String::new(),
            });
        }
        Ok(proposals)
    }

    /// Copy the files in, then sync and tag them. Checks every item before copying
    /// anything; a failed copy removes the copies already made. Files identical to a
    /// book already on the shelf are skipped, not copied.
    pub fn import_books(&self, items: &[ImportItem]) -> Result<ImportOutcome> {
        let _guard = self.exclusive()?;
        if items.is_empty() {
            return Err(Error::Invalid("choose at least one book to add".into()));
        }
        let neighbours = Neighbours::load(self)?;
        let mut outcome = ImportOutcome::default();
        let mut plan: Vec<(PathBuf, String, &ImportItem)> = Vec::new();
        let mut targets: HashSet<String> = HashSet::new();
        for item in items {
            let source = PathBuf::from(&item.source);
            if supported(&source).is_none() || !source.is_file() {
                return Err(Error::Invalid(format!(
                    "not a supported book file: {}",
                    item.source
                )));
            }
            if source
                .canonicalize()
                .is_ok_and(|path| path.starts_with(self.root()))
            {
                return Err(Error::Invalid(format!(
                    "already inside the bookshelf: {}",
                    item.source
                )));
            }
            if !valid_folder(&item.folder) {
                return Err(Error::Invalid(format!(
                    "folder names cannot be empty, contain .. or characters like : / ? *: {}",
                    item.folder
                )));
            }
            if !valid_filename(&item.filename, &source) {
                return Err(Error::Invalid(format!(
                    "file names cannot contain characters like : / ? * and must keep the original extension: {}",
                    item.filename
                )));
            }
            let relative = if item.folder == "." {
                item.filename.clone()
            } else {
                format!("{}/{}", item.folder, item.filename)
            };
            if !targets.insert(relative.to_lowercase())
                || fs::symlink_metadata(self.absolute(&relative)).is_ok()
            {
                return Err(Error::Conflict(format!(
                    "{relative} already exists; choose another name"
                )));
            }
            if neighbours
                .fingerprints
                .contains_key(&fsutil::fingerprint(&source)?)
            {
                outcome.skipped.push(item.source.clone());
                continue;
            }
            plan.push((source, relative, item));
        }

        let mut copied: Vec<PathBuf> = Vec::new();
        // Folders this import creates, so a rollback can take them away again.
        let mut created: Vec<PathBuf> = Vec::new();
        for (source, relative, _) in &plan {
            let target = self.absolute(relative);
            let mut missing = target.parent().map(Path::to_path_buf);
            while let Some(dir) = missing.filter(|d| d.starts_with(self.root()) && !d.exists()) {
                missing = dir.parent().map(Path::to_path_buf);
                created.push(dir);
            }
            if let Err(error) = copy_new(source, &target) {
                for path in &copied {
                    let _ = fs::remove_file(path);
                }
                created.sort_by_key(|dir| std::cmp::Reverse(dir.components().count()));
                for dir in &created {
                    let _ = fs::remove_dir(dir); // only succeeds while empty
                }
                return Err(Error::other(format!(
                    "adding books stopped and its copies were removed: {error}"
                )));
            }
            copied.push(target);
        }
        if plan.is_empty() {
            return Ok(outcome);
        }
        self.sync_locked().map_err(|error| {
            Error::other(format!(
                "books were copied in but the sync failed; run Sync: {error}"
            ))
        })?;
        let connection = self.connection()?;
        for (_, relative, item) in &plan {
            let tags = join_tags(&parse_tags(&item.tags));
            let id: Option<i64> = connection
                .query_row("SELECT id FROM books WHERE path = ?1", [relative], |r| {
                    r.get(0)
                })
                .optional()?;
            if let Some(id) = id {
                if !tags.is_empty() {
                    connection.execute(
                        "UPDATE books SET tags = ?1 WHERE id = ?2",
                        params![tags, id],
                    )?;
                }
                outcome.added.push(id);
            }
        }
        outcome.imported = plan.len() as u32;
        self.emit(Event::CatalogChanged);
        Ok(outcome)
    }
}

/// Copy through a temp file in the target directory, then link it into place without
/// ever replacing an existing file. The modification time is kept.
fn copy_new(source: &Path, target: &Path) -> Result<()> {
    let directory = target
        .parent()
        .ok_or_else(|| Error::other("target has no folder"))?;
    fs::create_dir_all(directory)?;
    let mut temp = tempfile::Builder::new()
        .prefix(".book-manager-import-")
        .tempfile_in(directory)?;
    let mut input = fs::File::open(source)?;
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        let read = input.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        temp.as_file_mut().write_all(&buffer[..read])?;
    }
    temp.as_file_mut().flush()?;
    temp.as_file().sync_all()?;
    if let Ok(modified) = fs::metadata(source).and_then(|m| m.modified()) {
        let _ = temp.as_file().set_modified(modified);
    }
    temp.persist_noclobber(target).map_err(|e| e.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filename_follows_the_author_title_convention() {
        assert_eq!(
            import_filename("Dune", "Frank Herbert", "x.EPUB"),
            "Frank Herbert - Dune.epub"
        );
        assert_eq!(import_filename("", "", "notes.pdf"), "notes.pdf");
        assert_eq!(
            import_filename("A/B: C?", "Unknown", "f.pdf"),
            "A_B_ C_.pdf"
        );
        let (title, author) = naming::display_metadata("Frank Herbert - Dune.epub");
        assert_eq!((title.as_str(), author.as_str()), ("Dune", "Frank Herbert"));
    }

    #[test]
    fn folders_stay_inside_the_bookshelf() {
        assert!(valid_folder("Manga & Comics/Naruto"));
        assert!(valid_folder("."));
        for bad in [
            "",
            "..",
            "a/../b",
            "/abs",
            "a//b",
            ".book-manager",
            ".book-manager/trash",
            "a:b",
            "a/",
        ] {
            assert!(!valid_folder(bad), "{bad}");
        }
    }

    #[test]
    fn unique_name_counts_up() {
        let taken = ["a.pdf", "a (2).pdf"];
        assert_eq!(unique_name("a.pdf", |n| taken.contains(&n)), "a (3).pdf");
        assert_eq!(unique_name("b.pdf", |n| taken.contains(&n)), "b.pdf");
    }
}
