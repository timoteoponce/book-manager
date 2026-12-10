//! Cover images.
//!
//! EPUB covers come from the archive. PDF covers are best rendered from page 1 by the
//! platform (PDFKit/QuickLook on macOS), so the UI renders them and stores the result
//! with [`Library::store_cover`]; the cache lives in `.book-manager/covers/pdf-<id>`
//! (the legacy app's naming) and is ignored once the book file is newer.
//! [`Library::embedded_pdf_cover`] is the renderer-free fallback.

use crate::error::{Error, Result};
use crate::fsutil::{atomic_write, sniff_image};
use crate::library::{APP_DATA_DIR, Library};
use crate::metadata::{epub, pdf};
use crate::model::Cover;
use std::path::PathBuf;

impl Library {
    fn cover_cache(&self, id: i64) -> PathBuf {
        self.root()
            .join(APP_DATA_DIR)
            .join("covers")
            .join(format!("pdf-{id}"))
    }

    /// EPUB cover from the file, or a cached PDF render that is still current.
    pub fn cover(&self, id: i64) -> Result<Option<Cover>> {
        let detail = self.book(id)?;
        if !detail.book.available {
            return Ok(None);
        }
        let path = self.absolute(&detail.book.path);
        match detail.book.format.as_str() {
            "epub" => Ok(epub::cover(&path)
                .ok()
                .map(|(bytes, media_type)| Cover { bytes, media_type })),
            "pdf" => {
                let cache = self.cover_cache(id);
                let fresh = match (std::fs::metadata(&cache), std::fs::metadata(&path)) {
                    (Ok(cached), Ok(book)) => cached.modified()? >= book.modified()?,
                    _ => false,
                };
                if !fresh {
                    return Ok(None);
                }
                let bytes = std::fs::read(cache)?;
                Ok(Some(Cover {
                    media_type: sniff_image(&bytes).to_string(),
                    bytes,
                }))
            }
            _ => Ok(None),
        }
    }

    /// Cache a rendered PDF cover.
    pub fn store_cover(&self, id: i64, bytes: &[u8]) -> Result<()> {
        if bytes.is_empty() {
            return Err(Error::Invalid("empty cover image".into()));
        }
        atomic_write(&self.cover_cache(id), bytes)
    }

    /// The largest JPEG on page 1, when no renderer is available.
    pub fn embedded_pdf_cover(&self, id: i64) -> Result<Option<Cover>> {
        let detail = self.book(id)?;
        if !detail.book.available || detail.book.format != "pdf" {
            return Ok(None);
        }
        Ok(pdf::embedded_cover(&self.absolute(&detail.book.path))
            .ok()
            .map(|bytes| Cover {
                media_type: sniff_image(&bytes).to_string(),
                bytes,
            }))
    }
}
