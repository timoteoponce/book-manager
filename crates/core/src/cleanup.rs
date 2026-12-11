//! Cleanup candidates: exact duplicates, same ISBN, likely duplicates, and records
//! whose file is gone.

use crate::error::{Error, Result};
use crate::library::Library;
use crate::model::{CleanupCandidate, CleanupOutcome, CleanupReason, Event};
use crate::timefmt;
use std::collections::{HashMap, HashSet};

/// A candidate plus its fingerprint.
type Record = (CleanupCandidate, String);
type KeyFn<'a> = &'a dyn Fn(&Record) -> String;

fn cleanup_key(title: &str, author: &str) -> String {
    let normal = |value: &str| {
        value
            .trim()
            .to_lowercase()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
    };
    let title = normal(title);
    if title.is_empty() {
        String::new()
    } else {
        format!("{title}\0{}", normal(author))
    }
}

/// Group records by key, keeping first-appearance order for stable output.
fn groups<'r>(records: &'r [Record], key: KeyFn) -> Vec<Vec<&'r Record>> {
    let mut order: Vec<String> = Vec::new();
    let mut map: HashMap<String, Vec<&'r Record>> = HashMap::new();
    for record in records {
        let k = key(record);
        if k.is_empty() {
            continue;
        }
        if !map.contains_key(&k) {
            order.push(k.clone());
        }
        map.entry(k).or_default().push(record);
    }
    order.into_iter().filter_map(|k| map.remove(&k)).collect()
}

impl Library {
    pub fn cleanup_candidates(&self) -> Result<Vec<CleanupCandidate>> {
        let connection = self.connection()?;
        let mut statement = connection.prepare(
            &format!("SELECT b.id, b.path, b.title, b.author, b.format, b.size, b.modified_at, b.fingerprint, COALESCE(m.isbn, '') FROM books b LEFT JOIN book_metadata m ON m.book_id = b.id WHERE b.available = 1 AND b.fingerprint != '' AND {} ORDER BY b.fingerprint, b.modified_at, b.path", crate::catalog::LISTED),
        )?;
        let records: Vec<Record> = statement
            .query_map([], |row| {
                Ok((
                    CleanupCandidate {
                        id: row.get(0)?,
                        reason: CleanupReason::ExactDuplicate,
                        confidence: "high".into(),
                        path: row.get(1)?,
                        title: row.get(2)?,
                        author: row.get(3)?,
                        format: row.get(4)?,
                        size: row.get(5)?,
                        modified_at: row.get(6)?,
                        duplicate_of: String::new(),
                        available: true,
                        isbn: row.get(8)?,
                    },
                    row.get::<_, String>(7)?,
                ))
            })?
            .collect::<rusqlite::Result<_>>()?;
        let mut candidates = Vec::new();
        let mut flagged: HashSet<i64> = HashSet::new();
        let passes: [(CleanupReason, &str, KeyFn); 3] = [
            (CleanupReason::ExactDuplicate, "high", &|r| r.1.clone()),
            (CleanupReason::SameIsbn, "high", &|r| r.0.isbn.clone()),
            (CleanupReason::PossibleDuplicate, "medium", &|r| {
                cleanup_key(&r.0.title, &r.0.author)
            }),
        ];
        for (reason, confidence, key) in passes {
            for group in groups(&records, key) {
                if group.len() < 2 {
                    continue;
                }
                let keeper = group[0].0.path.clone();
                for (candidate, _) in group.into_iter().skip(1) {
                    if flagged.contains(&candidate.id) {
                        continue;
                    }
                    let mut candidate = candidate.clone();
                    candidate.reason = reason.clone();
                    candidate.confidence = confidence.into();
                    candidate.duplicate_of = keeper.clone();
                    if reason != CleanupReason::PossibleDuplicate {
                        flagged.insert(candidate.id);
                    }
                    candidates.push(candidate);
                }
            }
        }
        let mut missing = connection.prepare(
            "SELECT id, path, title, author, format, size, modified_at FROM books WHERE available = 0 ORDER BY title COLLATE NOCASE, path",
        )?;
        for row in missing.query_map([], |row| {
            Ok(CleanupCandidate {
                id: row.get(0)?,
                reason: CleanupReason::UnavailableRecord,
                confidence: "high".into(),
                path: row.get(1)?,
                title: row.get(2)?,
                author: row.get(3)?,
                format: row.get(4)?,
                size: row.get(5)?,
                modified_at: row.get(6)?,
                duplicate_of: String::new(),
                available: false,
                isbn: String::new(),
            })
        })? {
            candidates.push(row?);
        }
        Ok(candidates)
    }

    /// Move selected duplicate files to trash and forget selected unavailable records.
    pub fn delete_cleanup_candidates(&self, ids: &[i64]) -> Result<CleanupOutcome> {
        if ids.is_empty() {
            return Err(Error::Invalid(
                "select at least one cleanup candidate".into(),
            ));
        }
        let _guard = self.exclusive()?;
        let candidates: HashMap<i64, CleanupCandidate> = self
            .cleanup_candidates()?
            .into_iter()
            .map(|c| (c.id, c))
            .collect();
        let run_id = timefmt::run_id();
        let mut moves = Vec::new();
        let mut forget = Vec::new();
        for id in ids {
            if forget.contains(id) {
                continue;
            }
            let Some(candidate) = candidates.get(id) else {
                self.rollback(&moves);
                return Err(Error::Conflict(
                    "cleanup candidate is stale; refresh the list".into(),
                ));
            };
            if candidate.available {
                match self.move_to_trash(&run_id, &candidate.path) {
                    Ok(item) => moves.push(item),
                    Err(error) => {
                        self.rollback(&moves);
                        return Err(error);
                    }
                }
            }
            forget.push(*id);
        }
        self.forget_after_moves(&forget, &moves)?;
        self.emit(Event::CatalogChanged);
        Ok(CleanupOutcome {
            moved_to_trash: moves.len() as u32,
            forgotten: (forget.len() - moves.len()) as u32,
            trash_run: run_id,
        })
    }

    /// Drop the record of a book whose file is missing. The file is not touched.
    pub fn forget_unavailable(&self, id: i64) -> Result<()> {
        let removed = self
            .connection()?
            .execute("DELETE FROM books WHERE id = ?1 AND available = 0", [id])?;
        if removed == 0 {
            return Err(Error::Conflict(
                "only unavailable catalogue records can be forgotten".into(),
            ));
        }
        self.emit(Event::CatalogChanged);
        Ok(())
    }
}
