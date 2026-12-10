//! Optional `Author/Title/Title.ext` layout with collision checks and undo.

use crate::error::{Error, Result};
use crate::library::Library;
use crate::metadata::naming::{go_ext, sanitize_path_part, stem};
use crate::model::{Event, OrganizationProposal, OrganizeOutcome};
use crate::timefmt;
use crate::trash::Move;
use rusqlite::OptionalExtension;
use std::collections::HashSet;
use std::fs;

pub fn organization_target(title: &str, author: &str, filename: &str, format: &str) -> String {
    let author = if author.is_empty() {
        "Unknown Author"
    } else {
        author
    };
    let title = if title.is_empty() {
        stem(filename)
    } else {
        title
    };
    let mut ext = go_ext(filename).to_lowercase();
    if ext.is_empty() && !format.is_empty() {
        ext = format!(".{}", format.to_lowercase());
    }
    let (author, title) = (sanitize_path_part(author), sanitize_path_part(title));
    format!("{author}/{title}/{title}{ext}")
}

impl Library {
    /// Proposed paths for every available book. Nothing is moved.
    pub fn organization_preview(&self) -> Result<Vec<OrganizationProposal>> {
        let connection = self.connection()?;
        let mut statement = connection.prepare(
            "SELECT id, path, filename, title, author, format FROM books WHERE available = 1 ORDER BY title COLLATE NOCASE",
        )?;
        let mut used: HashSet<String> = HashSet::new();
        let mut proposals = Vec::new();
        for row in statement.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
            ))
        })? {
            let (id, current, filename, title, author, format) = row?;
            let proposed = organization_target(&title, &author, &filename, &format);
            let key = proposed.to_lowercase();
            let collision =
                used.contains(&key) || (current != proposed && self.absolute(&proposed).exists());
            used.insert(key);
            proposals.push(OrganizationProposal {
                id,
                current,
                proposed,
                collision,
            });
        }
        Ok(proposals)
    }

    /// Perform the proposed moves, re-sync, and record the run for undo. Refuses if
    /// any proposal collides; rolls every move back if anything fails.
    pub fn apply_organization(&self) -> Result<OrganizeOutcome> {
        let _guard = self.exclusive()?;
        let proposals = self.organization_preview()?;
        if proposals.iter().any(|p| p.collision) {
            return Err(Error::Conflict(
                "organization stopped: resolve all collisions in the preview first".into(),
            ));
        }
        let mut moves: Vec<Move> = Vec::new();
        for proposal in proposals.iter().filter(|p| p.current != p.proposed) {
            let (source, target) = (
                self.absolute(&proposal.current),
                self.absolute(&proposal.proposed),
            );
            let failure = if !source.exists() {
                Some(Error::Conflict(
                    "organization stopped: a source file is no longer available; sync first".into(),
                ))
            } else if fs::symlink_metadata(&target).is_ok() {
                Some(Error::Conflict(
                    "organization stopped: a target appeared after preview".into(),
                ))
            } else {
                target
                    .parent()
                    .map_or(Ok(()), fs::create_dir_all)
                    .and_then(|_| fs::rename(&source, &target))
                    .err()
                    .map(Error::from)
            };
            if let Some(error) = failure {
                self.rollback(&moves);
                return Err(error);
            }
            moves.push(Move {
                original: proposal.current.clone(),
                new: proposal.proposed.clone(),
            });
        }
        if moves.is_empty() {
            return Ok(OrganizeOutcome::default());
        }
        if let Err(error) = self.sync_locked() {
            self.rollback(&moves);
            return Err(Error::other(format!(
                "organization rolled back because sync failed: {error}"
            )));
        }
        let run_id = timefmt::run_id();
        let recorded = (|| -> Result<()> {
            let mut connection = self.connection()?;
            let transaction = connection.transaction()?;
            for item in &moves {
                transaction.execute(
                    "INSERT INTO organization_moves (run_id, original_path, new_path, created_at) VALUES (?1, ?2, ?3, ?4)",
                    rusqlite::params![run_id, item.original, item.new, timefmt::now_nano()],
                )?;
            }
            transaction.commit()?;
            Ok(())
        })();
        if let Err(error) = recorded {
            self.rollback(&moves);
            let _ = self.sync_locked();
            return Err(Error::other(format!(
                "organization rolled back because its undo record could not be saved: {error}"
            )));
        }
        self.emit(Event::CatalogChanged);
        Ok(OrganizeOutcome {
            moved: moves.len() as u32,
            run_id,
        })
    }

    /// Undo the most recent organization run that has not been undone yet.
    pub fn undo_organization(&self) -> Result<OrganizeOutcome> {
        let _guard = self.exclusive()?;
        let connection = self.connection()?;
        let run_id: String = connection
            .query_row(
                "SELECT run_id FROM organization_moves WHERE undone_at = '' ORDER BY created_at DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .optional()?
            .ok_or_else(|| Error::NotFound("no organization run to undo".into()))?;
        let mut statement =
            connection.prepare("SELECT original_path, new_path FROM organization_moves WHERE run_id = ?1 ORDER BY rowid DESC")?;
        let moves: Vec<Move> = statement
            .query_map([&run_id], |r| {
                Ok(Move {
                    original: r.get(0)?,
                    new: r.get(1)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        for item in &moves {
            if !self.absolute(&item.new).exists() {
                return Err(Error::Conflict(
                    "undo stopped: an organized file is missing".into(),
                ));
            }
            if fs::symlink_metadata(self.absolute(&item.original)).is_ok() {
                return Err(Error::Conflict(
                    "undo stopped: an original path is occupied".into(),
                ));
            }
        }
        let mut undone: Vec<Move> = Vec::new();
        for item in &moves {
            let (from, to) = (self.absolute(&item.new), self.absolute(&item.original));
            if let Err(error) = to
                .parent()
                .map_or(Ok(()), fs::create_dir_all)
                .and_then(|_| fs::rename(&from, &to))
            {
                self.rollback(&undone);
                return Err(error.into());
            }
            undone.push(Move {
                original: item.new.clone(),
                new: item.original.clone(),
            });
        }
        if let Err(error) = connection.execute(
            "UPDATE organization_moves SET undone_at = ?1 WHERE run_id = ?2",
            rusqlite::params![timefmt::now_nano(), run_id],
        ) {
            self.rollback(&undone);
            return Err(error.into());
        }
        self.sync_locked()
            .map_err(|e| Error::other(format!("undo completed but sync failed: {e}")))?;
        Ok(OrganizeOutcome {
            moved: moves.len() as u32,
            run_id,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::organization_target;

    #[test]
    fn target_is_human_readable_and_safe() {
        assert_eq!(
            organization_target("Dune", "Frank Herbert", "x.EPUB", "epub"),
            "Frank Herbert/Dune/Dune.epub"
        );
        assert_eq!(
            organization_target("", "", "Notes.pdf", "pdf"),
            "Unknown Author/Notes/Notes.pdf"
        );
        assert_eq!(
            organization_target("A/B: C?", "X", "f", "cbz"),
            "X/A_B_ C_/A_B_ C_.cbz"
        );
    }
}
