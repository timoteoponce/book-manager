//! Scanning the bookshelf into the catalogue.
//!
//! `.book-manager/` is skipped at any depth. The skip is load-bearing: the trash
//! lives there, and indexing it made deleted books reappear, nested trash runs inside
//! trash runs, and re-hashed every trashed file on each scan.
//!
//! Change detection uses `(size, modified_at)`; only changed files are re-hashed and
//! re-read. Fingerprints (SHA-256) carry metadata across renames.

use crate::error::{Error, Result};
use crate::fsutil;
use crate::library::{APP_DATA_DIR, Library};
use crate::metadata::{self, Extracted, PDF_METADATA_VERSION, naming};
use crate::model::{Event, Job, SyncResult};
use crate::timefmt;
use rusqlite::{OptionalExtension, params};
use walkdir::WalkDir;

pub const SUPPORTED_EXTENSIONS: &[&str] = &[
    ".azw", ".azw3", ".cb7", ".cbr", ".cbz", ".epub", ".fb2", ".mobi", ".pdf", ".txt",
];

struct Found {
    path: String,
    folder: String,
    filename: String,
    title: String,
    author: String,
    format: String,
    size: i64,
    modified: String,
    fingerprint: String,
    metadata_version: i64,
}

impl Library {
    /// Scan the bookshelf. Fails with `Busy` if another job is running.
    pub fn sync(&self) -> Result<SyncResult> {
        let _guard = self.exclusive()?;
        self.job_started(Job::Sync, 0);
        let result = self.sync_locked();
        self.job_finished(Job::Sync, &result);
        result
    }

    /// Sync for callers that already hold the job lock.
    pub(crate) fn sync_locked(&self) -> Result<SyncResult> {
        let connection = self.connection()?;
        let mut cached = connection.prepare(
            "SELECT title, author, fingerprint, size, modified_at, metadata_version FROM books WHERE path = ?1",
        )?;
        let walker = WalkDir::new(self.root())
            .sort_by_file_name()
            .into_iter()
            .filter_entry(|entry| {
                !(entry.file_type().is_dir() && entry.file_name() == APP_DATA_DIR)
            });
        let mut found: Vec<Found> = Vec::new();
        // Restore and organize reuse this scan under their own job; only a Sync job
        // reports scan progress. The total is unknown while walking, so it stays 0.
        let report = self
            .current_job()
            .is_some_and(|state| state.job == Job::Sync);
        let mut last_report = std::time::Instant::now();
        for entry in walker {
            let entry = entry.map_err(|e| Error::other(format!("scanning bookshelf: {e}")))?;
            if entry.file_type().is_dir() {
                continue;
            }
            let Some(filename) = entry.file_name().to_str().map(str::to_string) else {
                continue;
            };
            let ext = naming::go_ext(&filename).to_lowercase();
            if !SUPPORTED_EXTENSIONS.contains(&ext.as_str()) {
                continue;
            }
            let info = entry.metadata().map_err(|e| Error::other(e.to_string()))?;
            let relative_path = entry
                .path()
                .strip_prefix(self.root())
                .map_err(|e| Error::other(e.to_string()))?;
            let relative: Vec<&str> = relative_path
                .iter()
                .filter_map(|part| part.to_str())
                .collect();
            let rel = relative.join("/");
            let folder = if relative.len() > 1 {
                relative[..relative.len() - 1].join("/")
            } else {
                ".".to_string()
            };
            let size = info.len() as i64;
            let modified = timefmt::rfc3339_nano(info.modified()?);
            let format = ext.trim_start_matches('.').to_string();
            let cache: Option<(String, String, String, i64, String, i64)> = cached
                .query_row([&rel], |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                    ))
                })
                .optional()?;
            let identity_match = cache.as_ref().is_some_and(
                |(_, _, fingerprint, cached_size, cached_modified, _)| {
                    !fingerprint.is_empty() && *cached_size == size && *cached_modified == modified
                },
            );
            let (title, author, fingerprint, metadata_version) = match cache {
                Some((title, author, fingerprint, _, _, version))
                    if identity_match
                        && naming::metadata_cache_usable(&title, &author)
                        && !(format == "pdf" && version < PDF_METADATA_VERSION) =>
                {
                    (title, author, fingerprint, version)
                }
                cache => {
                    let fingerprint = match cache {
                        Some((_, _, fingerprint, _, _, _)) if identity_match => fingerprint,
                        _ => fsutil::fingerprint(entry.path())?,
                    };
                    let (title, author) =
                        metadata::sync_title_author(entry.path(), &filename, &format);
                    if !identity_match {
                        // New or changed file: write the catalogue's view into it.
                        let desired = Extracted {
                            title: title.clone(),
                            author: author.clone(),
                            ..Extracted::default()
                        };
                        if let Err(error) = metadata::consolidate(entry.path(), &format, &desired) {
                            eprintln!(
                                "metadata consolidation skipped for {}: {error}",
                                entry.path().display()
                            );
                        }
                    }
                    (title, author, fingerprint, PDF_METADATA_VERSION)
                }
            };
            found.push(Found {
                path: rel,
                folder,
                filename,
                title,
                author,
                format,
                size,
                modified,
                fingerprint,
                metadata_version,
            });
            if report && last_report.elapsed() >= std::time::Duration::from_millis(100) {
                self.job_progress(Job::Sync, found.len() as u32, 0, 0);
                last_report = std::time::Instant::now();
            }
        }
        drop(cached);
        found.sort_by_key(|book| book.title.to_lowercase());

        let mut connection = connection;
        let now = timefmt::now_nano();
        let mut result = SyncResult {
            indexed: found.len() as u32,
            ..SyncResult::default()
        };
        let transaction = connection.transaction()?;
        transaction.execute("UPDATE books SET available = 0", [])?;
        for book in &found {
            let by_path: Option<i64> = transaction
                .query_row(
                    "SELECT id FROM books WHERE path = ?1",
                    [&book.path],
                    |row| row.get(0),
                )
                .optional()?;
            match by_path {
                Some(id) => {
                    transaction.execute(
                        "UPDATE books SET folder=?1, filename=?2, title=?3, author=?4, format=?5, size=?6, modified_at=?7, last_synced_at=?8, fingerprint=?9, available=1, metadata_version=?10 WHERE id=?11",
                        params![book.folder, book.filename, book.title, book.author, book.format, book.size, book.modified, now, book.fingerprint, book.metadata_version, id],
                    )?;
                }
                None => {
                    let renamed: Option<i64> = transaction
                        .query_row(
                            "SELECT id FROM books WHERE fingerprint = ?1 AND available = 0 LIMIT 1",
                            [&book.fingerprint],
                            |row| row.get(0),
                        )
                        .optional()?;
                    if let Some(id) = renamed {
                        transaction.execute(
                            "UPDATE books SET path=?1, folder=?2, filename=?3, title=?4, author=?5, format=?6, size=?7, modified_at=?8, last_synced_at=?9, fingerprint=?10, available=1, metadata_version=?11 WHERE id=?12",
                            params![book.path, book.folder, book.filename, book.title, book.author, book.format, book.size, book.modified, now, book.fingerprint, book.metadata_version, id],
                        )?;
                        result.renamed += 1;
                    } else {
                        transaction.execute(
                            "INSERT INTO books (path, folder, filename, title, author, format, size, modified_at, last_synced_at, fingerprint, available, metadata_version) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 1, ?11)",
                            params![book.path, book.folder, book.filename, book.title, book.author, book.format, book.size, book.modified, now, book.fingerprint, book.metadata_version],
                        )?;
                    }
                }
            }
        }
        transaction.commit()?;
        // Defensive: drop rows an older build created by indexing the app data folder.
        connection.execute(
            "DELETE FROM books WHERE path = ?1 OR path LIKE ?2",
            params![APP_DATA_DIR, format!("{APP_DATA_DIR}/%")],
        )?;
        result.unavailable = connection.query_row(
            "SELECT COUNT(*) FROM books WHERE available = 0",
            [],
            |row| row.get(0),
        )?;
        self.emit(Event::CatalogChanged);
        Ok(result)
    }
}
