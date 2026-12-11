//! SQLite schema and connections.
//!
//! The schema is the one the legacy Go build created, so an existing
//! `.book-manager/catalog.sqlite` opens unchanged. `PRAGMA user_version` records
//! the schema version from now on; bump [`SCHEMA_VERSION`] with every migration.

use crate::error::{Error, Result};
use rusqlite::{Connection, OptionalExtension};
use std::path::Path;
use std::time::Duration;

pub const SCHEMA_VERSION: i64 = 1;

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS books (
    id INTEGER PRIMARY KEY,
    path TEXT NOT NULL UNIQUE,
    folder TEXT NOT NULL,
    filename TEXT NOT NULL,
    title TEXT NOT NULL,
    author TEXT NOT NULL DEFAULT '',
    format TEXT NOT NULL,
    size INTEGER NOT NULL,
    modified_at TEXT NOT NULL,
    status TEXT NOT NULL DEFAULT '',
    tags TEXT NOT NULL DEFAULT '',
    notes TEXT NOT NULL DEFAULT '',
    last_synced_at TEXT NOT NULL,
    fingerprint TEXT NOT NULL DEFAULT '',
    available INTEGER NOT NULL DEFAULT 1,
    metadata_version INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS books_title_idx ON books(title COLLATE NOCASE);
CREATE INDEX IF NOT EXISTS books_folder_idx ON books(folder COLLATE NOCASE);
CREATE TABLE IF NOT EXISTS organization_moves (
    run_id TEXT NOT NULL,
    original_path TEXT NOT NULL,
    new_path TEXT NOT NULL,
    created_at TEXT NOT NULL,
    undone_at TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS organization_moves_run_idx ON organization_moves(run_id, created_at);
CREATE TABLE IF NOT EXISTS book_metadata (
    book_id INTEGER PRIMARY KEY,
    publisher TEXT NOT NULL DEFAULT '',
    published_at TEXT NOT NULL DEFAULT '',
    isbn TEXT NOT NULL DEFAULT '',
    language TEXT NOT NULL DEFAULT '',
    description TEXT NOT NULL DEFAULT '',
    series TEXT NOT NULL DEFAULT '',
    series_index TEXT NOT NULL DEFAULT '',
    refreshed_at TEXT NOT NULL,
    FOREIGN KEY(book_id) REFERENCES books(id) ON DELETE CASCADE
);
CREATE TABLE IF NOT EXISTS metadata_candidates (
    id INTEGER PRIMARY KEY,
    book_id INTEGER NOT NULL,
    provider TEXT NOT NULL,
    external_id TEXT NOT NULL,
    title TEXT NOT NULL DEFAULT '',
    author TEXT NOT NULL DEFAULT '',
    publisher TEXT NOT NULL DEFAULT '',
    published_at TEXT NOT NULL DEFAULT '',
    isbn TEXT NOT NULL DEFAULT '',
    language TEXT NOT NULL DEFAULT '',
    description TEXT NOT NULL DEFAULT '',
    series TEXT NOT NULL DEFAULT '',
    series_index TEXT NOT NULL DEFAULT '',
    cover_url TEXT NOT NULL DEFAULT '',
    fetched_at TEXT NOT NULL,
    UNIQUE(book_id, provider, external_id),
    FOREIGN KEY(book_id) REFERENCES books(id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS metadata_candidates_book_idx ON metadata_candidates(book_id);
";

/// Columns added by later Go builds; older catalogues may lack them.
const UPGRADE_COLUMNS: &[(&str, &str, &str)] = &[
    ("book_metadata", "series", "TEXT NOT NULL DEFAULT ''"),
    ("book_metadata", "series_index", "TEXT NOT NULL DEFAULT ''"),
    ("metadata_candidates", "series", "TEXT NOT NULL DEFAULT ''"),
    (
        "metadata_candidates",
        "series_index",
        "TEXT NOT NULL DEFAULT ''",
    ),
    ("books", "fingerprint", "TEXT NOT NULL DEFAULT ''"),
    ("books", "available", "INTEGER NOT NULL DEFAULT 1"),
    ("books", "metadata_version", "INTEGER NOT NULL DEFAULT 0"),
];

/// Open a connection with the settings every caller needs.
///
/// `busy_timeout` lets a second connection wait for a writer instead of failing
/// immediately with `SQLITE_BUSY`.
pub fn connect(path: &Path) -> Result<Connection> {
    let connection = Connection::open(path)?;
    connection.busy_timeout(Duration::from_secs(10))?;
    connection.execute_batch("PRAGMA foreign_keys = ON;")?;
    Ok(connection)
}

/// Create or upgrade the schema. Safe to run on every open.
pub fn migrate(connection: &Connection) -> Result<()> {
    let version: i64 = connection.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if version > SCHEMA_VERSION {
        return Err(Error::Invalid(format!(
            "this catalogue was written by a newer Book Manager (schema {version}, this build understands {SCHEMA_VERSION})"
        )));
    }
    connection.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))?;
    connection.execute_batch(SCHEMA)?;
    for (table, column, definition) in UPGRADE_COLUMNS {
        let found: Option<i64> = connection
            .query_row(
                &format!("SELECT 1 FROM pragma_table_info('{table}') WHERE name = ?1"),
                [column],
                |row| row.get(0),
            )
            .optional()?;
        if found.is_none() {
            connection.execute_batch(&format!(
                "ALTER TABLE {table} ADD COLUMN {column} {definition}"
            ))?;
        }
    }
    connection
        .execute_batch("CREATE INDEX IF NOT EXISTS books_fingerprint_idx ON books(fingerprint)")?;
    connection.execute_batch(&format!("PRAGMA user_version = {SCHEMA_VERSION}"))?;
    Ok(())
}
