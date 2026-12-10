//! Metadata extraction and consolidation for the supported formats.
//!
//! `epub` gets a full OPF parse and `pdf` reads the Info dictionary. Other formats
//! return nothing, and callers fall back to filename-derived values.

pub mod epub;
pub mod naming;
pub mod pdf;

use crate::error::Result;
use std::path::Path;

/// Bump when PDF extraction semantics change: sync re-reads rows with an older
/// `metadata_version` without re-hashing or rewriting the file.
pub const PDF_METADATA_VERSION: i64 = 1;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Extracted {
    pub title: String,
    pub author: String,
    pub publisher: String,
    pub published_at: String,
    pub isbn: String,
    pub language: String,
    pub description: String,
    pub series: String,
    pub series_index: String,
}

impl Extracted {
    fn is_empty_for_files(&self) -> bool {
        self.title.is_empty()
            && self.author.is_empty()
            && self.publisher.is_empty()
            && self.published_at.is_empty()
            && self.isbn.is_empty()
            && self.language.is_empty()
            && self.description.is_empty()
            && self.series.is_empty()
    }
}

pub fn extract(path: &Path, format: &str) -> Result<Extracted> {
    match format {
        "epub" => epub::extract(path),
        "pdf" => pdf::extract(path),
        _ => Ok(Extracted::default()),
    }
}

/// Copy catalogue metadata into the book file. Returns whether the file changed.
/// Always goes through an atomic temp-file-and-rename rewrite.
pub fn consolidate(path: &Path, format: &str, metadata: &Extracted) -> Result<bool> {
    if metadata.is_empty_for_files() {
        return Ok(false);
    }
    match format {
        "epub" => epub::consolidate(path, metadata),
        "pdf" => pdf::consolidate(path, metadata),
        _ => Ok(false),
    }
}

/// Title and author exactly as sync derives them: filename first, then the
/// embedded metadata when present.
pub fn sync_title_author(path: &Path, filename: &str, format: &str) -> (String, String) {
    let (mut title, mut author) = naming::display_metadata(filename);
    match format {
        "epub" => {
            let (epub_title, epub_author) = epub::title_author(path);
            if !epub_title.is_empty() {
                (title, author) = (epub_title, epub_author);
            }
        }
        "pdf" => {
            let (pdf_title, pdf_author) = pdf::title_author(path);
            if !pdf_title.is_empty() {
                title = pdf_title;
            }
            if !pdf_author.is_empty() {
                author = pdf_author;
            }
        }
        _ => {}
    }
    (title, author)
}
