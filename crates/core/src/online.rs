//! Metadata refresh from files, and Open Library lookups.
//!
//! The network is used only by [`Library::fetch_online_metadata`] and
//! [`Library::search_metadata`], both explicit user actions. Online results are
//! stored as candidates for review; nothing is applied until the user picks one per
//! book ([`Library::apply_online_metadata`]). Open Library title search is fuzzy, and
//! applying blindly corrupts titles.

use crate::error::{Error, Result};
use crate::library::Library;
use crate::metadata::{self, Extracted, PDF_METADATA_VERSION, naming};
use crate::model::{ApplyOutcome, Event, FetchOutcome, Job, OnlineCandidate, RefreshOutcome};
use crate::timefmt;
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use std::sync::Arc;
use std::time::Duration;

const UPSERT_METADATA: &str = "INSERT INTO book_metadata (book_id, publisher, published_at, isbn, language, description, series, series_index, refreshed_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9) ON CONFLICT(book_id) DO UPDATE SET publisher=CASE WHEN excluded.publisher != '' THEN excluded.publisher ELSE book_metadata.publisher END, published_at=CASE WHEN excluded.published_at != '' THEN excluded.published_at ELSE book_metadata.published_at END, isbn=CASE WHEN excluded.isbn != '' THEN excluded.isbn ELSE book_metadata.isbn END, language=CASE WHEN excluded.language != '' THEN excluded.language ELSE book_metadata.language END, description=CASE WHEN excluded.description != '' THEN excluded.description ELSE book_metadata.description END, series=CASE WHEN excluded.series != '' THEN excluded.series ELSE book_metadata.series END, series_index=CASE WHEN excluded.series_index != '' THEN excluded.series_index ELSE book_metadata.series_index END, refreshed_at=excluded.refreshed_at";

const UPSERT_CANDIDATE: &str = "INSERT INTO metadata_candidates (book_id, provider, external_id, title, author, publisher, published_at, isbn, language, description, series, series_index, cover_url, fetched_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14) ON CONFLICT(book_id, provider, external_id) DO UPDATE SET title=excluded.title, author=excluded.author, publisher=excluded.publisher, published_at=excluded.published_at, isbn=excluded.isbn, language=excluded.language, description=excluded.description, series=excluded.series, series_index=excluded.series_index, cover_url=excluded.cover_url, fetched_at=excluded.fetched_at";

#[derive(Deserialize, Default)]
#[serde(default)]
struct SearchResponse {
    docs: Vec<SearchDoc>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct SearchDoc {
    key: String,
    title: String,
    author_name: Vec<String>,
    publisher: Vec<String>,
    publish_date: Vec<String>,
    first_publish_year: i64,
    isbn: Vec<String>,
    language: Vec<String>,
    series: Vec<String>,
    cover_i: i64,
}

fn first(values: &[String]) -> String {
    values
        .first()
        .map(|v| v.trim().to_string())
        .unwrap_or_default()
}

fn agent() -> ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    // ring rather than aws-lc-rs: no cmake/C toolchain needed to build the core. Its
    // provider is deprecated only for lacking post-quantum key exchange, which does
    // not matter for public book-metadata lookups.
    #[allow(deprecated)]
    let crypto = Arc::new(rustls::crypto::ring::default_provider());
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(15)))
        .user_agent("book-manager/1.0 (local personal library)")
        .tls_config(
            TlsConfig::builder()
                .provider(TlsProvider::Rustls)
                .unversioned_rustls_crypto_provider(crypto)
                .root_certs(RootCerts::WebPki)
                .build(),
        )
        .build()
        .new_agent()
}

/// One Open Library search. By ISBN when known, otherwise by title (and author).
fn lookup(
    agent: &ureq::Agent,
    title: &str,
    author: &str,
    isbn: &str,
) -> Result<Vec<OnlineCandidate>> {
    let mut request = agent
        .get("https://openlibrary.org/search.json")
        .query("limit", "5")
        .query(
            "fields",
            "key,title,author_name,publisher,publish_date,first_publish_year,isbn,language,cover_i",
        );
    if !isbn.is_empty() {
        request = request.query("isbn", isbn);
    } else {
        request = request.query("title", title);
        if !author.is_empty() {
            request = request.query("author", author);
        }
    }
    let mut response = request
        .call()
        .map_err(|e| Error::Network(format!("open library: {e}")))?;
    let body = response
        .body_mut()
        .with_config()
        .limit(4 << 20)
        .read_to_string()
        .map_err(|e| Error::Network(format!("open library: {e}")))?;
    let parsed: SearchResponse =
        serde_json::from_str(&body).map_err(|e| Error::Network(format!("open library: {e}")))?;
    let fetched_at = timefmt::now();
    Ok(parsed
        .docs
        .into_iter()
        .map(|doc| {
            let mut published_at = first(&doc.publish_date);
            if published_at.is_empty() && doc.first_publish_year != 0 {
                published_at = doc.first_publish_year.to_string();
            }
            let isbn = doc
                .isbn
                .iter()
                .map(|v| naming::normalize_isbn(v))
                .find(|v| !v.is_empty())
                .unwrap_or_default();
            let external_id = if doc.key.is_empty() {
                format!("{isbn}:{}", doc.title)
            } else {
                doc.key
            };
            OnlineCandidate {
                provider: "openlibrary".into(),
                external_id,
                title: doc.title,
                author: doc.author_name.join(", "),
                publisher: first(&doc.publisher),
                published_at,
                isbn,
                language: first(&doc.language),
                series: first(&doc.series),
                cover_url: if doc.cover_i != 0 {
                    format!("https://covers.openlibrary.org/b/id/{}-L.jpg", doc.cover_i)
                } else {
                    String::new()
                },
                fetched_at: fetched_at.clone(),
                ..OnlineCandidate::default()
            }
        })
        .collect())
}

fn store_candidates(
    connection: &Connection,
    book_id: i64,
    candidates: &[OnlineCandidate],
) -> Result<()> {
    connection.execute(
        "DELETE FROM metadata_candidates WHERE book_id = ?1",
        [book_id],
    )?;
    for c in candidates {
        connection.execute(
            UPSERT_CANDIDATE,
            params![
                book_id,
                c.provider,
                c.external_id,
                c.title,
                c.author,
                c.publisher,
                c.published_at,
                c.isbn,
                c.language,
                c.description,
                c.series,
                c.series_index,
                c.cover_url,
                c.fetched_at
            ],
        )?;
    }
    Ok(())
}

impl Library {
    /// Re-read metadata from every available file, store it, and write the result back
    /// into EPUB/PDF files. Slow on purpose: it rewrites files that differ.
    pub fn refresh_metadata(&self) -> Result<RefreshOutcome> {
        let _guard = self.exclusive()?;
        let connection = self.connection()?;
        let files: Vec<(i64, String, String)> = connection
            .prepare("SELECT id, path, format FROM books WHERE available = 1 ORDER BY id")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let total = files.len() as u32;
        self.job_started(Job::RefreshMetadata, total);
        let mut outcome = RefreshOutcome::default();
        let result = (|| -> Result<()> {
            for (index, (id, relative, format)) in files.iter().enumerate() {
                let path = self.absolute(relative);
                match metadata::extract(&path, format) {
                    Err(_) => outcome.failed += 1,
                    Ok(mut found) => {
                        if !naming::meaningful_title(&found.title) {
                            let filename = path
                                .file_name()
                                .and_then(|n| n.to_str())
                                .unwrap_or_default();
                            let (title, author) = naming::display_metadata(filename);
                            if naming::meaningful_title(&title) {
                                found.title = title;
                                if found.author.is_empty() {
                                    found.author = author;
                                }
                            }
                        }
                        if found.series.is_empty() {
                            (found.series, found.series_index) =
                                naming::series_from_filename(&path);
                        }
                        connection.execute(
                            "UPDATE books SET title = CASE WHEN ?1 != '' THEN ?1 ELSE title END, author = CASE WHEN ?2 != '' THEN ?2 ELSE author END, metadata_version = ?3 WHERE id = ?4",
                            params![found.title, found.author, PDF_METADATA_VERSION, id],
                        )?;
                        connection.execute(
                            UPSERT_METADATA,
                            params![
                                id,
                                found.publisher,
                                found.published_at,
                                found.isbn,
                                found.language,
                                found.description,
                                found.series,
                                found.series_index,
                                timefmt::now_nano()
                            ],
                        )?;
                        match metadata::consolidate(&path, format, &found) {
                            Ok(_) => outcome.refreshed += 1,
                            Err(error) => {
                                eprintln!("metadata not written to {}: {error}", path.display());
                                outcome.failed += 1;
                            }
                        }
                    }
                }
                self.job_progress(
                    Job::RefreshMetadata,
                    index as u32 + 1,
                    total,
                    outcome.failed,
                );
            }
            Ok(())
        })();
        self.job_finished(Job::RefreshMetadata, &result);
        result.map(|_| outcome)
    }

    /// Look every available book up on Open Library and store candidates for review.
    /// Contacts the network: call only on an explicit user action.
    pub fn fetch_online_metadata(&self) -> Result<FetchOutcome> {
        let _guard = self.exclusive()?;
        let connection = self.connection()?;
        let lookups: Vec<(i64, String, String, String)> = connection
            .prepare("SELECT b.id, b.title, b.author, COALESCE(m.isbn, '') FROM books b LEFT JOIN book_metadata m ON m.book_id = b.id WHERE b.available = 1 ORDER BY b.title COLLATE NOCASE")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let total = lookups.len() as u32;
        self.job_started(Job::FetchOnlineMetadata, total);
        let agent = agent();
        let mut outcome = FetchOutcome {
            books: total,
            ..FetchOutcome::default()
        };
        let result = (|| -> Result<()> {
            for (index, (id, title, author, isbn)) in lookups.iter().enumerate() {
                match lookup(&agent, title, author, isbn) {
                    Ok(found) => {
                        store_candidates(&connection, *id, &found)?;
                        outcome.candidates += found.len() as u32;
                    }
                    Err(_) => outcome.failed += 1,
                }
                self.job_progress(
                    Job::FetchOnlineMetadata,
                    index as u32 + 1,
                    total,
                    outcome.failed,
                );
            }
            Ok(())
        })();
        self.job_finished(Job::FetchOnlineMetadata, &result);
        result.map(|_| outcome)
    }

    /// Search Open Library for one book with free text. Replaces its stored candidates.
    pub fn search_metadata(&self, book_id: i64, query: &str) -> Result<u32> {
        let query = query.trim();
        if query.is_empty() || query.len() > 300 {
            return Err(Error::Invalid("book and search text are required".into()));
        }
        let connection = self.connection()?;
        let exists: Option<i64> = connection
            .query_row(
                "SELECT id FROM books WHERE id = ?1 AND available = 1",
                [book_id],
                |r| r.get(0),
            )
            .optional()?;
        if exists.is_none() {
            return Err(Error::NotFound("book not found".into()));
        }
        let found = lookup(&agent(), query, "", "")?;
        store_candidates(&connection, book_id, &found)?;
        Ok(found.len() as u32)
    }

    /// Stored candidates awaiting review, grouped by book.
    pub fn online_candidates(&self) -> Result<Vec<OnlineCandidate>> {
        let connection = self.connection()?;
        let mut statement = connection.prepare("SELECT c.id, c.book_id, b.title, c.provider, c.external_id, c.title, c.author, c.publisher, c.published_at, c.isbn, c.language, c.description, c.series, c.series_index, c.cover_url, c.fetched_at FROM metadata_candidates c JOIN books b ON b.id = c.book_id ORDER BY c.book_id, c.id")?;
        let candidates = statement
            .query_map([], |r| {
                Ok(OnlineCandidate {
                    id: r.get(0)?,
                    book_id: r.get(1)?,
                    book_title: r.get(2)?,
                    provider: r.get(3)?,
                    external_id: r.get(4)?,
                    title: r.get(5)?,
                    author: r.get(6)?,
                    publisher: r.get(7)?,
                    published_at: r.get(8)?,
                    isbn: r.get(9)?,
                    language: r.get(10)?,
                    description: r.get(11)?,
                    series: r.get(12)?,
                    series_index: r.get(13)?,
                    cover_url: r.get(14)?,
                    fetched_at: r.get(15)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(candidates)
    }

    /// Apply the chosen candidates (at most one per book) and write them into the files.
    pub fn apply_online_metadata(&self, candidate_ids: &[i64]) -> Result<ApplyOutcome> {
        if candidate_ids.is_empty() {
            return Err(Error::Invalid(
                "select at least one metadata candidate".into(),
            ));
        }
        let _guard = self.exclusive()?;
        let mut connection = self.connection()?;
        let transaction = connection.transaction()?;
        let mut books: Vec<i64> = Vec::new();
        for candidate_id in candidate_ids {
            let c: OnlineCandidate = transaction
                .query_row(
                    "SELECT book_id, title, author, publisher, published_at, isbn, language, description, series, series_index FROM metadata_candidates WHERE id = ?1",
                    [candidate_id],
                    |r| {
                        Ok(OnlineCandidate {
                            book_id: r.get(0)?,
                            title: r.get(1)?,
                            author: r.get(2)?,
                            publisher: r.get(3)?,
                            published_at: r.get(4)?,
                            isbn: r.get(5)?,
                            language: r.get(6)?,
                            description: r.get(7)?,
                            series: r.get(8)?,
                            series_index: r.get(9)?,
                            ..OnlineCandidate::default()
                        })
                    },
                )
                .optional()?
                .ok_or_else(|| Error::Conflict("metadata candidate is stale; fetch again".into()))?;
            if books.contains(&c.book_id) {
                return Err(Error::Invalid("select only one candidate per book".into()));
            }
            books.push(c.book_id);
            transaction.execute(
                "UPDATE books SET title = CASE WHEN ?1 != '' THEN ?1 ELSE title END, author = CASE WHEN ?2 != '' THEN ?2 ELSE author END WHERE id = ?3",
                params![c.title, c.author, c.book_id],
            )?;
            transaction.execute(
                UPSERT_METADATA,
                params![
                    c.book_id,
                    c.publisher,
                    c.published_at,
                    c.isbn,
                    c.language,
                    c.description,
                    c.series,
                    c.series_index,
                    timefmt::now_nano()
                ],
            )?;
            transaction.execute(
                "DELETE FROM metadata_candidates WHERE book_id = ?1",
                [c.book_id],
            )?;
        }
        transaction.commit()?;
        let mut outcome = ApplyOutcome {
            applied: books.len() as u32,
            not_written: Vec::new(),
        };
        for id in books {
            if let Err(error) = self.consolidate_book(id) {
                let title = self
                    .book(id)
                    .map(|d| d.book.title)
                    .unwrap_or_else(|_| format!("book {id}"));
                outcome.not_written.push(format!("{title}: {error}"));
            }
        }
        self.emit(Event::CatalogChanged);
        Ok(outcome)
    }

    /// Write the catalogue's metadata for one book into its file.
    pub(crate) fn consolidate_book(&self, id: i64) -> Result<bool> {
        let detail = self.book(id)?;
        if !detail.book.available {
            return Ok(false);
        }
        let desired = Extracted {
            title: detail.book.title,
            author: detail.book.author,
            publisher: detail.publisher,
            published_at: detail.published_at,
            isbn: detail.isbn,
            language: detail.language,
            description: detail.description,
            series: detail.book.series,
            series_index: detail.book.series_index,
        };
        metadata::consolidate(
            &self.absolute(&detail.book.path),
            &detail.book.format,
            &desired,
        )
    }
}
