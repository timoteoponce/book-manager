//! PDF Info dictionary reading and writing, and embedded-image covers.
//!
//! Metadata is read from the Info dictionary through lopdf, never by scanning raw
//! bytes for `/Title`: outline (bookmark) entries also carry `/Title` and a regex
//! picks those up. lopdf handles object streams and empty-password encryption.
//!
//! Writing appends an incremental update (new Info object, xref section, trailer with
//! `/Prev`) after the original bytes, which stay untouched. Files whose cross-reference
//! table had to be reconstructed are refused: an update without a valid `/Prev`
//! chain would hide the rest of the document.

use super::Extracted;
use crate::error::{Error, Result};
use crate::fsutil::atomic_rewrite;
use lopdf::{Dictionary, Document, IncrementalDocument, Object, text_string};
use std::path::Path;

/// Trimmed `(title, author)` from the Info dictionary; empty when unreadable.
///
/// The fast path reads only the trailer and Info dictionary. Some producers store the
/// values as indirect references (`/Title 12 0 R`), which that reader does not follow,
/// so a missing value falls back to a full load that dereferences them.
pub fn title_author(path: &Path) -> (String, String) {
    let (mut title, mut author) = match Document::load_metadata(path) {
        Ok(metadata) => (
            metadata.title.unwrap_or_default().trim().to_string(),
            metadata.author.unwrap_or_default().trim().to_string(),
        ),
        Err(_) => (String::new(), String::new()),
    };
    if (title.is_empty() || author.is_empty())
        && let Ok(document) = Document::load(path)
    {
        let (full_title, full_author, _) = info_fields(&document);
        if title.is_empty() {
            title = full_title;
        }
        if author.is_empty() {
            author = full_author;
        }
    }
    (title, author)
}

/// Trimmed Title, Author and Subject, following indirect references.
fn info_fields(document: &Document) -> (String, String, String) {
    let Some(info) = document
        .trailer
        .get(b"Info")
        .and_then(Object::as_reference)
        .and_then(|id| document.get_dictionary(id))
        .ok()
    else {
        return Default::default();
    };
    let read = |key: &[u8]| {
        let mut object = info.get(key).ok();
        for _ in 0..8 {
            match object {
                Some(Object::Reference(id)) => object = document.get_object(*id).ok(),
                _ => break,
            }
        }
        object
            .and_then(|object| lopdf::decode_text_string(object).ok())
            .map(|value| value.trim().to_string())
            .unwrap_or_default()
    };
    (read(b"Title"), read(b"Author"), read(b"Subject"))
}

pub fn extract(path: &Path) -> Result<Extracted> {
    let (title, author) = title_author(path);
    Ok(Extracted {
        title,
        author,
        ..Extracted::default()
    })
}

/// Write Title, Author and Subject (the description) when they differ from the file.
pub fn consolidate(path: &Path, desired: &Extracted) -> Result<bool> {
    let mut properties: Vec<(&str, &str)> = Vec::new();
    if !desired.title.is_empty() {
        properties.push(("Title", &desired.title));
    }
    if !desired.author.is_empty() {
        properties.push(("Author", &desired.author));
    }
    if !desired.description.is_empty() {
        properties.push(("Subject", &desired.description));
    }
    if properties.is_empty() {
        return Ok(false);
    }
    let bytes = std::fs::read(path)?;
    let document = Document::load_mem(&bytes).map_err(|e| Error::other(format!("pdf: {e}")))?;
    if document.xref_start == 0 || document.xref_recovery.is_some() {
        return Err(Error::other(
            "pdf cross-reference table is damaged; metadata not written",
        ));
    }
    let info_id = document
        .trailer
        .get(b"Info")
        .and_then(Object::as_reference)
        .ok();
    let current = info_fields(&document);
    let unchanged = properties.iter().all(|(key, value)| match *key {
        "Title" => current.0 == *value,
        "Author" => current.1 == *value,
        _ => current.2 == *value,
    });
    if unchanged {
        return Ok(false);
    }
    let mut incremental = IncrementalDocument::create_from(bytes, document);
    let id = match info_id {
        Some(id) => {
            incremental
                .opt_clone_object_to_new_document(id)
                .map_err(|e| Error::other(format!("pdf: {e}")))?;
            id
        }
        None => {
            let id = incremental.new_document.add_object(Dictionary::new());
            incremental
                .new_document
                .trailer
                .set("Info", Object::Reference(id));
            id
        }
    };
    let info = incremental
        .new_document
        .get_object_mut(id)
        .and_then(Object::as_dict_mut)
        .map_err(|_| Error::other("pdf Info entry is not a dictionary"))?;
    for (key, value) in properties {
        info.set(key, text_string(value));
    }
    atomic_rewrite(path, |temp| {
        incremental
            .save_to(temp)
            .map_err(|e| Error::other(format!("pdf: {e}")))
    })?;
    Ok(true)
}

/// The largest JPEG drawn on page 1: the fallback cover when no renderer is available.
pub fn embedded_cover(path: &Path) -> Result<Vec<u8>> {
    let document = Document::load(path).map_err(|e| Error::other(format!("pdf: {e}")))?;
    let page = *document
        .get_pages()
        .get(&1)
        .ok_or_else(|| Error::NotFound("pdf has no pages".into()))?;
    let images = document
        .get_page_images(page)
        .map_err(|e| Error::other(format!("pdf: {e}")))?;
    images
        .into_iter()
        .filter(|image| {
            image
                .filters
                .as_ref()
                .is_some_and(|filters| filters.iter().any(|f| f == "DCTDecode"))
        })
        .map(|image| image.content.to_vec())
        .max_by_key(Vec::len)
        .ok_or_else(|| Error::NotFound("no JPEG images on the first page".into()))
}
