//! Deletion and the recoverable trash.
//!
//! Deleting never unlinks a book: files move to
//! `.book-manager/trash/<run-id>/<original relative path>`. Restoring moves them back
//! and refuses if any original path is occupied. Only an explicit "delete run" removes
//! files for good; there is no automatic retention.

use crate::error::{Error, Result};
use crate::library::{APP_DATA_DIR, Library};
use crate::model::{CleanupOutcome, Event, TrashRun, TrashSummary};
use crate::timefmt;
use rusqlite::OptionalExtension;

use std::fs;
use std::path::{Path, PathBuf};

/// A file move between two catalogue-relative paths, kept so it can be undone.
#[derive(Debug, Clone)]
pub(crate) struct Move {
    pub original: String,
    pub new: String,
}

/// Run ids become path segments: allow only `[A-Za-z0-9._-]`, never `..`.
pub fn valid_run_id(run_id: &str) -> bool {
    !run_id.is_empty()
        && run_id.len() <= 64
        && run_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        && !run_id.contains("..")
}

fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

impl Library {
    pub(crate) fn trash_root(&self) -> PathBuf {
        self.root().join(APP_DATA_DIR).join("trash")
    }

    pub(crate) fn rollback(&self, moves: &[Move]) {
        for item in moves.iter().rev() {
            let _ = fs::rename(self.absolute(&item.new), self.absolute(&item.original));
        }
    }

    /// Move one catalogue-relative file into a trash run.
    pub(crate) fn move_to_trash(&self, run_id: &str, relative: &str) -> Result<Move> {
        let source = self.absolute(relative);
        if !source.exists() {
            return Err(Error::Conflict(
                "book file is unavailable; sync first".into(),
            ));
        }
        let trash_relative = format!("{APP_DATA_DIR}/trash/{run_id}/{relative}");
        let target = self.absolute(&trash_relative);
        if exists(&target) {
            return Err(Error::Conflict(
                "trash destination already exists; try again".into(),
            ));
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::rename(&source, &target)?;
        Ok(Move {
            original: relative.to_string(),
            new: trash_relative,
        })
    }

    /// Remove catalogue rows for moved books, undoing the moves if that fails.
    pub(crate) fn forget_after_moves(&self, ids: &[i64], moves: &[Move]) -> Result<()> {
        let outcome = (|| -> Result<()> {
            let mut connection = self.connection()?;
            let transaction = connection.transaction()?;
            for id in ids {
                transaction.execute("DELETE FROM books WHERE id = ?1", [id])?;
            }
            transaction.commit()?;
            Ok(())
        })();
        if let Err(error) = outcome {
            self.rollback(moves);
            return Err(Error::other(format!("delete rolled back: {error}")));
        }
        Ok(())
    }

    /// Move books to a new trash run and drop them from the catalogue.
    pub fn delete_books(&self, ids: &[i64]) -> Result<CleanupOutcome> {
        if ids.is_empty() {
            return Err(Error::Invalid("select at least one book".into()));
        }
        let _guard = self.exclusive()?;
        let run_id = timefmt::run_id();
        let connection = self.connection()?;
        let mut moves = Vec::new();
        let mut seen = Vec::new();
        for id in ids {
            if seen.contains(id) {
                continue;
            }
            seen.push(*id);
            let row: Option<(String, i64)> = connection
                .query_row(
                    "SELECT path, available FROM books WHERE id = ?1",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            let relative = match row {
                Some((path, 1)) => path,
                _ => {
                    self.rollback(&moves);
                    return Err(Error::Conflict(
                        "book selection is stale; refresh the catalogue".into(),
                    ));
                }
            };
            match self.move_to_trash(&run_id, &relative) {
                Ok(item) => moves.push(item),
                Err(error) => {
                    self.rollback(&moves);
                    return Err(error);
                }
            }
        }
        self.forget_after_moves(&seen, &moves)?;
        self.emit(Event::CatalogChanged);
        Ok(CleanupOutcome {
            moved_to_trash: moves.len() as u32,
            forgotten: 0,
            trash_run: run_id,
        })
    }

    /// Trash runs, newest first, with file counts and sizes.
    pub fn trash(&self) -> Result<TrashSummary> {
        let root = self.trash_root();
        let entries = match fs::read_dir(&root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(TrashSummary::default());
            }
            Err(error) => return Err(error.into()),
        };
        let mut summary = TrashSummary::default();
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !entry.file_type().is_ok_and(|t| t.is_dir()) || name.starts_with('.') {
                continue;
            }
            let (mut files, mut bytes) = (0u64, 0u64);
            for item in walkdir::WalkDir::new(entry.path()).into_iter().flatten() {
                if !item.file_type().is_dir()
                    && let Ok(info) = item.metadata()
                {
                    files += 1;
                    bytes += info.len();
                }
            }
            let created_at = entry
                .metadata()
                .and_then(|m| m.modified())
                .map(timefmt::rfc3339)
                .unwrap_or_default();
            summary.total_files += files;
            summary.total_bytes += bytes;
            summary.runs.push(TrashRun {
                id: name,
                files,
                bytes,
                created_at,
            });
        }
        summary.runs.sort_by(|a, b| b.id.cmp(&a.id));
        Ok(summary)
    }

    /// Move a run's files back to their original paths and re-sync.
    pub fn restore_trash_run(&self, run_id: &str) -> Result<u32> {
        if !valid_run_id(run_id) {
            return Err(Error::Invalid("a valid trash run is required".into()));
        }
        let _guard = self.exclusive()?;
        let run_path = self.trash_root().join(run_id);
        if !run_path.is_dir() {
            return Err(Error::NotFound("trash run not found".into()));
        }
        let mut files = Vec::new();
        let mut directories = Vec::new();
        for entry in walkdir::WalkDir::new(&run_path).sort_by_file_name() {
            let entry = entry.map_err(|e| Error::other(e.to_string()))?;
            let relative = entry
                .path()
                .strip_prefix(&run_path)
                .map_err(|e| Error::other(e.to_string()))?;
            let relative: Vec<&str> = relative.iter().filter_map(|p| p.to_str()).collect();
            if relative.is_empty() {
                continue;
            }
            if entry.file_type().is_dir() {
                directories.push(entry.path().to_path_buf());
            } else {
                files.push(relative.join("/"));
            }
        }
        // Check every destination before moving anything, so a conflict never leaves
        // a half-restored run.
        if let Some(occupied) = files
            .iter()
            .find(|relative| exists(&self.absolute(relative)))
        {
            return Err(Error::Conflict(format!(
                "cannot restore: original path already occupied: {occupied}"
            )));
        }
        let mut moves = Vec::new();
        for relative in &files {
            let item = Move {
                original: format!("{APP_DATA_DIR}/trash/{run_id}/{relative}"),
                new: relative.clone(),
            };
            let target = self.absolute(relative);
            let result = target
                .parent()
                .map_or(Ok(()), fs::create_dir_all)
                .and_then(|_| fs::rename(self.absolute(&item.original), &target));
            if let Err(error) = result {
                self.rollback(&moves);
                return Err(Error::other(format!("restore rolled back: {error}")));
            }
            moves.push(item);
        }
        // Drop the emptied directory skeleton deepest-first; the run folder itself last.
        for directory in directories.iter().rev() {
            let _ = fs::remove_dir(directory);
        }
        fs::remove_dir(&run_path).map_err(|e| {
            Error::other(format!(
                "restored files but could not remove the trash run: {e}"
            ))
        })?;
        self.sync_locked()
            .map_err(|e| Error::other(format!("files restored but sync failed: {e}")))?;
        Ok(moves.len() as u32)
    }

    /// Permanently delete a trash run. This is the only operation that unlinks books.
    pub fn delete_trash_run(&self, run_id: &str) -> Result<()> {
        if !valid_run_id(run_id) {
            return Err(Error::Invalid("a valid trash run is required".into()));
        }
        let _guard = self.exclusive()?;
        let run_path = self.trash_root().join(run_id);
        if !run_path.is_dir() {
            return Err(Error::NotFound("trash run not found".into()));
        }
        fs::remove_dir_all(run_path)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::valid_run_id;

    #[test]
    fn run_ids_cannot_escape_the_trash() {
        assert!(valid_run_id("20240101T000000.000000000Z"));
        for bad in ["", "..", "../x", "a/b", "a\\b", "a..b", &"x".repeat(65)] {
            assert!(!valid_run_id(bad), "{bad}");
        }
    }
}
