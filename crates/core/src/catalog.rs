//! Reading and editing catalogue records.

use crate::error::{Error, Result};
use crate::library::Library;
use crate::model::{Book, BookDetail, BookFilter, BookUpdate, Event};
use crate::tags::{join_tags, matches_tag_filter, parse_tags};
use rusqlite::{OptionalExtension, Row, params_from_iter};

/// Status filter value selecting books without a reading status.
pub const UNSET: &str = "__none__";
pub const STATUSES: &[&str] = &["unread", "reading", "finished", "paused"];

const BOOK_COLUMNS: &str = "b.id, b.path, b.folder, b.filename, b.title, b.author, b.format, b.size, b.modified_at, b.status, b.tags, b.notes, b.last_synced_at, b.available, COALESCE(m.series, ''), COALESCE(m.series_index, ''), (SELECT COUNT(*) FROM book_editions e JOIN books x ON x.id = e.book_id WHERE e.primary_id = b.id AND x.available = 1)";

/// SQL condition (on alias `b`) true for books the catalogue lists: everything except
/// linked editions whose primary is still available.
pub(crate) const LISTED: &str = "NOT EXISTS (SELECT 1 FROM book_editions e JOIN books p ON p.id = e.primary_id WHERE e.book_id = b.id AND p.available = 1)";

fn book_from_row(row: &Row) -> rusqlite::Result<Book> {
    Ok(Book {
        id: row.get(0)?,
        path: row.get(1)?,
        folder: row.get(2)?,
        filename: row.get(3)?,
        title: row.get(4)?,
        author: row.get(5)?,
        format: row.get(6)?,
        size: row.get(7)?,
        modified_at: row.get(8)?,
        status: row.get(9)?,
        tags: row.get(10)?,
        notes: row.get(11)?,
        last_synced_at: row.get(12)?,
        available: row.get::<_, i64>(13)? == 1,
        series: row.get(14)?,
        series_index: row.get(15)?,
        editions: row.get(16)?,
    })
}

impl Library {
    /// Books matching `filter`, ordered by title then author.
    pub fn books(&self, filter: &BookFilter) -> Result<Vec<Book>> {
        let mut sql = format!(
            "SELECT {BOOK_COLUMNS} FROM books b LEFT JOIN book_metadata m ON m.book_id = b.id"
        );
        let mut conditions: Vec<&str> = vec![LISTED];
        let mut args: Vec<String> = Vec::new();
        let query = filter.query.trim();
        if !query.is_empty() {
            conditions.push("(b.title LIKE ? OR b.author LIKE ? OR b.folder LIKE ? OR b.filename LIKE ? OR b.tags LIKE ? OR m.series LIKE ? OR m.series_index LIKE ?)");
            args.extend(std::iter::repeat_n(format!("%{query}%"), 7));
        }
        let format = filter.format.trim().to_lowercase();
        if !format.is_empty() {
            conditions.push("b.format = ?");
            args.push(format);
        }
        let status = filter.status.trim().to_lowercase();
        if status == UNSET {
            conditions.push("b.status = ''");
        } else if !status.is_empty() {
            conditions.push("b.status = ?");
            args.push(status);
        }
        sql.push_str(" WHERE ");
        sql.push_str(&conditions.join(" AND "));
        sql.push_str(" ORDER BY b.title COLLATE NOCASE, b.author COLLATE NOCASE");
        let connection = self.connection()?;
        let mut statement = connection.prepare(&sql)?;
        let tag = filter.tag.trim();
        let books = statement
            .query_map(params_from_iter(args.iter()), book_from_row)?
            .filter(|book| {
                tag.is_empty()
                    || book
                        .as_ref()
                        .is_ok_and(|b| matches_tag_filter(&b.tags, tag))
            })
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(books)
    }

    pub fn book(&self, id: i64) -> Result<BookDetail> {
        let connection = self.connection()?;
        connection
            .query_row(
                &format!("SELECT {BOOK_COLUMNS}, COALESCE(m.publisher,''), COALESCE(m.published_at,''), COALESCE(m.isbn,''), COALESCE(m.language,''), COALESCE(m.description,'') FROM books b LEFT JOIN book_metadata m ON m.book_id = b.id WHERE b.id = ?1"),
                [id],
                |row| {
                    Ok(BookDetail {
                        book: book_from_row(row)?,
                        publisher: row.get(17)?,
                        published_at: row.get(18)?,
                        isbn: row.get(19)?,
                        language: row.get(20)?,
                        description: row.get(21)?,
                        editions: Vec::new(),
                    })
                },
            )
            .optional()?
            .ok_or_else(|| Error::NotFound("book not found".into()))
            .and_then(|mut detail| {
                detail.editions = self.other_editions(id)?;
                Ok(detail)
            })
    }

    /// Every other file linked with `id`, whichever side of the link it is on.
    pub fn other_editions(&self, id: i64) -> Result<Vec<Book>> {
        let connection = self.connection()?;
        let primary: i64 = connection
            .query_row(
                "SELECT primary_id FROM book_editions WHERE book_id = ?1",
                [id],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(id);
        let mut statement = connection.prepare(&format!(
            "SELECT {BOOK_COLUMNS} FROM books b LEFT JOIN book_metadata m ON m.book_id = b.id
             WHERE (b.id = ?1 OR b.id IN (SELECT book_id FROM book_editions WHERE primary_id = ?1)) AND b.id != ?2
             ORDER BY b.id = ?1 DESC, b.format, b.title COLLATE NOCASE"
        ))?;
        let books = statement
            .query_map([primary, id], book_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(books)
    }

    /// Save reading status, tags and notes. Catalogue only: none of these fields are
    /// written into the book file, so the file is never rewritten here.
    pub fn update_book(&self, id: i64, update: &BookUpdate) -> Result<()> {
        let status = update.status.trim();
        if !status.is_empty() && !STATUSES.contains(&status) {
            return Err(Error::Invalid("invalid reading status".into()));
        }
        let changed = self.connection()?.execute(
            "UPDATE books SET status = ?1, tags = ?2, notes = ?3 WHERE id = ?4",
            rusqlite::params![
                status,
                join_tags(&parse_tags(&update.tags)),
                update.notes.trim(),
                id
            ],
        )?;
        if changed == 0 {
            return Err(Error::NotFound("book not found".into()));
        }
        self.emit(Event::CatalogChanged);
        Ok(())
    }

    /// The whole catalogue as JSON (version 1, the legacy export format).
    pub fn export_json(&self) -> Result<String> {
        let books = self.books(&BookFilter::default())?;
        let value = serde_json::json!({
            "version": 1,
            "exportedAt": crate::timefmt::now(),
            "bookshelf": self.root().display().to_string(),
            "books": books,
        });
        serde_json::to_string_pretty(&value).map_err(|e| Error::other(e.to_string()))
    }
}
