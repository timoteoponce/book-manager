//! Tags: a catalogue-only label list per book.
//!
//! Stored in `books.tags` as a `", "`-joined string, normalised on every write:
//! trimmed, inner whitespace collapsed, case-insensitive duplicates dropped (first
//! spelling kept). Tags are never written into book files.

use crate::error::{Error, Result};
use crate::library::Library;
use crate::model::{Event, TagCount};
use rusqlite::OptionalExtension;
use std::collections::HashMap;

/// Tags about one file's state rather than its content: never inherited by new
/// books, nor carried over when files are merged.
pub const PER_FILE_TAGS: &[&str] = &["fix title", "needs review"];

/// Tag filter value selecting books without any tag.
pub const UNTAGGED: &str = "__none__";

pub fn parse_tags(value: &str) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    value
        .split(',')
        .map(|part| part.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|tag| !tag.is_empty() && seen.insert(tag.to_lowercase()))
        .collect()
}

pub fn join_tags(tags: &[String]) -> String {
    tags.join(", ")
}

pub fn matches_tag_filter(stored: &str, filter: &str) -> bool {
    let tags = parse_tags(stored);
    if filter == UNTAGGED {
        return tags.is_empty();
    }
    tags.iter()
        .any(|tag| tag.to_lowercase() == filter.to_lowercase())
}

impl Library {
    /// Every tag with its book count. Case variants are merged under the most common
    /// spelling (ties: the alphabetically first). Sorted case-insensitively.
    pub fn tags(&self) -> Result<Vec<TagCount>> {
        let connection = self.connection()?;
        let mut statement = connection.prepare(&format!(
            "SELECT b.tags FROM books b WHERE b.tags != '' AND {} ORDER BY b.id",
            crate::catalog::LISTED
        ))?;
        let mut counts: HashMap<String, u32> = HashMap::new();
        let mut spellings: HashMap<String, HashMap<String, u32>> = HashMap::new();
        for stored in statement.query_map([], |row| row.get::<_, String>(0))? {
            for tag in parse_tags(&stored?) {
                let key = tag.to_lowercase();
                *counts.entry(key.clone()).or_default() += 1;
                *spellings.entry(key).or_default().entry(tag).or_default() += 1;
            }
        }
        let mut result: Vec<TagCount> = counts
            .into_iter()
            .map(|(key, count)| {
                let name = spellings[&key]
                    .iter()
                    .max_by(|(a, an), (b, bn)| an.cmp(bn).then_with(|| b.cmp(a)))
                    .map(|(name, _)| name.clone())
                    .unwrap_or(key);
                TagCount { name, count }
            })
            .collect();
        result.sort_by_key(|tag| tag.name.to_lowercase());
        Ok(result)
    }

    /// Add and remove tags on several books at once (remove first, then add).
    /// Catalogue only; book files are untouched. Returns how many books changed.
    pub fn bulk_tag(&self, ids: &[i64], add: &[String], remove: &[String]) -> Result<u32> {
        let add = parse_tags(&add.join(","));
        let remove: Vec<String> = parse_tags(&remove.join(","))
            .iter()
            .map(|t| t.to_lowercase())
            .collect();
        if ids.is_empty() {
            return Err(Error::Invalid("select at least one book".into()));
        }
        if add.is_empty() && remove.is_empty() {
            return Err(Error::Invalid("choose tags to add or remove".into()));
        }
        let mut connection = self.connection()?;
        let transaction = connection.transaction()?;
        let mut updated = 0;
        let mut seen = std::collections::HashSet::new();
        for id in ids {
            if !seen.insert(*id) {
                continue;
            }
            let stored: String = transaction
                .query_row("SELECT tags FROM books WHERE id = ?1", [id], |row| {
                    row.get(0)
                })
                .optional()?
                .ok_or_else(|| {
                    Error::Conflict("book selection is stale; refresh the catalogue".into())
                })?;
            let mut next: Vec<String> = parse_tags(&stored)
                .into_iter()
                .filter(|tag| !remove.contains(&tag.to_lowercase()))
                .collect();
            next.extend(add.iter().cloned());
            let value = join_tags(&parse_tags(&join_tags(&next)));
            if value != stored {
                transaction.execute(
                    "UPDATE books SET tags = ?1 WHERE id = ?2",
                    rusqlite::params![value, id],
                )?;
                updated += 1;
            }
        }
        transaction.commit()?;
        if updated > 0 {
            self.emit(Event::CatalogChanged);
        }
        Ok(updated)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_normalises_and_deduplicates() {
        assert_eq!(
            join_tags(&parse_tags(
                " Programming ,  design  patterns,, programming,PARENTING , "
            )),
            "Programming, design patterns, PARENTING"
        );
    }

    #[test]
    fn filter_is_exact_and_case_insensitive() {
        assert!(matches_tag_filter("Programming, Design", "design"));
        assert!(!matches_tag_filter("Game Design", "design"));
        assert!(matches_tag_filter("", UNTAGGED));
        assert!(!matches_tag_filter("x", UNTAGGED));
    }
}
