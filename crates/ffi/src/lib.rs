//! UniFFI bindings for native UIs. Swift today; the same definitions generate Kotlin,
//! Python, or C# (via uniffi-bindgen-cs) later.
//!
//! This layer only converts types. Every method blocks: call it off the UI thread.
//! Events arrive on the thread doing the work, so UI observers must hop to their
//! main thread.

use book_manager_core as core;
use std::sync::Arc;

uniffi::setup_scaffolding!();

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum LibraryError {
    /// Another job is running; try again when it finishes.
    #[error("{message}")]
    Busy { message: String },
    /// The request no longer matches the library (stale selection, collision, occupied path).
    #[error("{message}")]
    Conflict { message: String },
    #[error("{message}")]
    NotFound { message: String },
    #[error("{message}")]
    Invalid { message: String },
    /// Another Book Manager process has this library open.
    #[error("{message}")]
    Locked { message: String },
    #[error("{message}")]
    Network { message: String },
    #[error("{message}")]
    Failed { message: String },
}

impl From<core::Error> for LibraryError {
    fn from(error: core::Error) -> Self {
        let message = error.to_string();
        match error {
            core::Error::Busy(_) => Self::Busy { message },
            core::Error::Conflict(_) => Self::Conflict { message },
            core::Error::NotFound(_) => Self::NotFound { message },
            core::Error::Invalid(_) => Self::Invalid { message },
            core::Error::Locked => Self::Locked { message },
            core::Error::Network(_) => Self::Network { message },
            _ => Self::Failed { message },
        }
    }
}

type Result<T> = std::result::Result<T, LibraryError>;

/// Mirror a plain core struct as a UniFFI record with a field-by-field `From`.
macro_rules! record {
    ($name:ident from $core:path { $($field:ident : $ty:ty),* $(,)? }) => {
        #[derive(Debug, Clone, uniffi::Record)]
        pub struct $name { $(pub $field: $ty),* }
        impl From<$core> for $name {
            fn from(value: $core) -> Self { Self { $($field: value.$field.into()),* } }
        }
    };
}

record!(Book from core::Book {
    id: i64, path: String, folder: String, filename: String, title: String, author: String, format: String,
    size: i64, modified_at: String, status: String, tags: String, notes: String, last_synced_at: String,
    available: bool, series: String, series_index: String, editions: u32,
});
record!(SyncResult from core::SyncResult { indexed: u32, renamed: u32, unavailable: u32 });
record!(TagCount from core::TagCount { name: String, count: u32 });
record!(OrganizationProposal from core::OrganizationProposal { id: i64, current: String, proposed: String, collision: bool });
record!(OrganizeOutcome from core::OrganizeOutcome { moved: u32, run_id: String });
record!(TrashRun from core::TrashRun { id: String, files: u64, bytes: u64, created_at: String });
record!(CleanupOutcome from core::CleanupOutcome { moved_to_trash: u32, forgotten: u32, trash_run: String });
record!(RefreshOutcome from core::RefreshOutcome { refreshed: u32, failed: u32 });
record!(FetchOutcome from core::FetchOutcome { books: u32, candidates: u32, failed: u32 });
record!(ApplyOutcome from core::ApplyOutcome { applied: u32, not_written: Vec<String> });
record!(Cover from core::Cover { bytes: Vec<u8>, media_type: String });
record!(ImportProposal from core::ImportProposal {
    source: String, title: String, author: String, format: String, series: String, folder: String,
    filename: String, tags: String, reason: String, duplicate_of: Option<i64>, duplicate_title: String,
    problem: String,
});
record!(ImportOutcome from core::ImportOutcome { imported: u32, added: Vec<i64>, skipped: Vec<String> });

#[derive(Debug, Clone, uniffi::Record)]
pub struct ImportItem {
    pub source: String,
    pub folder: String,
    pub filename: String,
    pub tags: String,
}

impl From<ImportItem> for core::ImportItem {
    fn from(value: ImportItem) -> Self {
        Self {
            source: value.source,
            folder: value.folder,
            filename: value.filename,
            tags: value.tags,
        }
    }
}
record!(OnlineCandidate from core::OnlineCandidate {
    id: i64, book_id: i64, book_title: String, provider: String, external_id: String, title: String, author: String,
    publisher: String, published_at: String, isbn: String, language: String, description: String, series: String,
    series_index: String, cover_url: String, fetched_at: String,
});

#[derive(Debug, Clone, uniffi::Record)]
pub struct BookDetail {
    pub book: Book,
    pub publisher: String,
    pub published_at: String,
    pub isbn: String,
    pub language: String,
    pub description: String,
    /// The other files of this book (linked editions or formats).
    pub editions: Vec<Book>,
}

impl From<core::BookDetail> for BookDetail {
    fn from(value: core::BookDetail) -> Self {
        Self {
            book: value.book.into(),
            publisher: value.publisher,
            published_at: value.published_at,
            isbn: value.isbn,
            language: value.language,
            description: value.description,
            editions: list(value.editions),
        }
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct DuplicateGroup {
    pub reason: String,
    pub confidence: String,
    pub books: Vec<Book>,
    pub suggested: i64,
}

impl From<core::DuplicateGroup> for DuplicateGroup {
    fn from(value: core::DuplicateGroup) -> Self {
        Self {
            reason: value.reason,
            confidence: value.confidence,
            books: list(value.books),
            suggested: value.suggested,
        }
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct TrashSummary {
    pub runs: Vec<TrashRun>,
    pub total_files: u64,
    pub total_bytes: u64,
}

impl From<core::TrashSummary> for TrashSummary {
    fn from(value: core::TrashSummary) -> Self {
        Self {
            runs: value.runs.into_iter().map(Into::into).collect(),
            total_files: value.total_files,
            total_bytes: value.total_bytes,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum CleanupReason {
    ExactDuplicate,
    SameIsbn,
    PossibleDuplicate,
    UnavailableRecord,
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct CleanupCandidate {
    pub id: i64,
    pub reason: CleanupReason,
    pub confidence: String,
    pub path: String,
    pub title: String,
    pub author: String,
    pub format: String,
    pub size: i64,
    pub modified_at: String,
    pub duplicate_of: String,
    pub available: bool,
    pub isbn: String,
}

impl From<core::CleanupCandidate> for CleanupCandidate {
    fn from(value: core::CleanupCandidate) -> Self {
        Self {
            id: value.id,
            reason: match value.reason {
                core::CleanupReason::ExactDuplicate => CleanupReason::ExactDuplicate,
                core::CleanupReason::SameIsbn => CleanupReason::SameIsbn,
                core::CleanupReason::PossibleDuplicate => CleanupReason::PossibleDuplicate,
                core::CleanupReason::UnavailableRecord => CleanupReason::UnavailableRecord,
            },
            confidence: value.confidence,
            path: value.path,
            title: value.title,
            author: value.author,
            format: value.format,
            size: value.size,
            modified_at: value.modified_at,
            duplicate_of: value.duplicate_of,
            available: value.available,
            isbn: value.isbn,
        }
    }
}

#[derive(Debug, Clone, Default, uniffi::Record)]
pub struct BookFilter {
    pub query: String,
    pub format: String,
    /// A reading status, or `"__none__"` for books without one.
    pub status: String,
    /// An exact, case-insensitive tag, or `"__none__"` for untagged books.
    pub tag: String,
}

#[derive(Debug, Clone, Default, uniffi::Record)]
pub struct BookUpdate {
    pub status: String,
    pub tags: String,
    pub notes: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Job {
    Sync,
    RefreshMetadata,
    FetchOnlineMetadata,
}

impl From<core::Job> for Job {
    fn from(job: core::Job) -> Self {
        match job {
            core::Job::Sync => Job::Sync,
            core::Job::RefreshMetadata => Job::RefreshMetadata,
            core::Job::FetchOnlineMetadata => Job::FetchOnlineMetadata,
        }
    }
}

#[derive(Debug, Clone, uniffi::Record)]
pub struct JobProgress {
    pub job: Job,
    pub current: u32,
    pub total: u32,
    pub failed: u32,
}

#[derive(Debug, Clone, uniffi::Enum)]
pub enum LibraryEvent {
    JobStarted {
        job: Job,
    },
    JobProgress {
        progress: JobProgress,
    },
    JobFinished {
        job: Job,
        error: Option<String>,
    },
    /// Books, tags or files changed; reload lists.
    CatalogChanged,
}

impl From<core::Event> for LibraryEvent {
    fn from(event: core::Event) -> Self {
        match event {
            core::Event::JobStarted { job } => Self::JobStarted { job: job.into() },
            core::Event::JobProgress {
                job,
                current,
                total,
                failed,
            } => Self::JobProgress {
                progress: JobProgress {
                    job: job.into(),
                    current,
                    total,
                    failed,
                },
            },
            core::Event::JobFinished { job, error } => Self::JobFinished {
                job: job.into(),
                error,
            },
            core::Event::CatalogChanged => Self::CatalogChanged,
        }
    }
}

/// Implemented by the UI. Called from background threads.
#[uniffi::export(with_foreign)]
pub trait LibraryObserver: Send + Sync {
    fn on_event(&self, event: LibraryEvent);
}

struct ObserverBridge(Arc<dyn LibraryObserver>);

impl core::Observer for ObserverBridge {
    fn on_event(&self, event: core::Event) {
        self.0.on_event(event.into());
    }
}

/// One open bookshelf. Holds the per-library process lock until released.
#[derive(uniffi::Object)]
pub struct BookLibrary {
    inner: core::Library,
}

fn list<T, U: From<T>>(items: Vec<T>) -> Vec<U> {
    items.into_iter().map(Into::into).collect()
}

#[uniffi::export]
impl BookLibrary {
    /// Open the bookshelf at `root`; the catalogue lives in `<root>/.book-manager/`.
    #[uniffi::constructor]
    pub fn open(root: String) -> Result<Arc<Self>> {
        Ok(Arc::new(Self {
            inner: core::Library::open(root, None)?,
        }))
    }

    pub fn root(&self) -> String {
        self.inner.root().display().to_string()
    }

    pub fn set_observer(&self, observer: Option<Arc<dyn LibraryObserver>>) {
        self.inner
            .set_observer(observer.map(|o| Arc::new(ObserverBridge(o)) as Arc<dyn core::Observer>));
    }

    pub fn current_job(&self) -> Option<JobProgress> {
        self.inner.current_job().map(|s| JobProgress {
            job: s.job.into(),
            current: s.current,
            total: s.total,
            failed: s.failed,
        })
    }

    pub fn sync(&self) -> Result<SyncResult> {
        Ok(self.inner.sync()?.into())
    }

    pub fn books(&self, filter: BookFilter) -> Result<Vec<Book>> {
        let filter = core::BookFilter {
            query: filter.query,
            format: filter.format,
            status: filter.status,
            tag: filter.tag,
        };
        Ok(list(self.inner.books(&filter)?))
    }

    pub fn book(&self, id: i64) -> Result<BookDetail> {
        Ok(self.inner.book(id)?.into())
    }

    pub fn update_book(&self, id: i64, update: BookUpdate) -> Result<()> {
        Ok(self.inner.update_book(
            id,
            &core::BookUpdate {
                status: update.status,
                tags: update.tags,
                notes: update.notes,
            },
        )?)
    }

    /// Absolute path of the book file, for opening or revealing it.
    pub fn book_file(&self, id: i64) -> Result<String> {
        Ok(self.inner.book_file(id)?.display().to_string())
    }

    pub fn tags(&self) -> Result<Vec<TagCount>> {
        Ok(list(self.inner.tags()?))
    }

    pub fn bulk_tag(&self, ids: Vec<i64>, add: Vec<String>, remove: Vec<String>) -> Result<u32> {
        Ok(self.inner.bulk_tag(&ids, &add, &remove)?)
    }

    pub fn delete_books(&self, ids: Vec<i64>) -> Result<CleanupOutcome> {
        Ok(self.inner.delete_books(&ids)?.into())
    }

    pub fn trash(&self) -> Result<TrashSummary> {
        Ok(self.inner.trash()?.into())
    }

    pub fn restore_trash_run(&self, run_id: String) -> Result<u32> {
        Ok(self.inner.restore_trash_run(&run_id)?)
    }

    pub fn delete_trash_run(&self, run_id: String) -> Result<()> {
        Ok(self.inner.delete_trash_run(&run_id)?)
    }

    pub fn cleanup_candidates(&self) -> Result<Vec<CleanupCandidate>> {
        Ok(list(self.inner.cleanup_candidates()?))
    }

    pub fn delete_cleanup_candidates(&self, ids: Vec<i64>) -> Result<CleanupOutcome> {
        Ok(self.inner.delete_cleanup_candidates(&ids)?.into())
    }

    pub fn forget_unavailable(&self, id: i64) -> Result<()> {
        Ok(self.inner.forget_unavailable(id)?)
    }

    pub fn organization_preview(&self) -> Result<Vec<OrganizationProposal>> {
        Ok(list(self.inner.organization_preview()?))
    }

    pub fn apply_organization(&self) -> Result<OrganizeOutcome> {
        Ok(self.inner.apply_organization()?.into())
    }

    pub fn undo_organization(&self) -> Result<OrganizeOutcome> {
        Ok(self.inner.undo_organization()?.into())
    }

    /// Existing book folders, for a destination picker.
    pub fn folders(&self) -> Result<Vec<String>> {
        Ok(self.inner.folders()?)
    }

    /// Where each file would go, with suggested name and tags. Reads the files only.
    pub fn import_preview(&self, sources: Vec<String>) -> Result<Vec<ImportProposal>> {
        let sources: Vec<std::path::PathBuf> = sources.into_iter().map(Into::into).collect();
        Ok(list(self.inner.import_preview(&sources)?))
    }

    /// Copy the files into the bookshelf (originals are kept), then sync and tag them.
    pub fn import_books(&self, items: Vec<ImportItem>) -> Result<ImportOutcome> {
        let items: Vec<core::ImportItem> = items.into_iter().map(Into::into).collect();
        Ok(self.inner.import_books(&items)?.into())
    }

    /// Groups of files that look like one book. Reads only.
    pub fn duplicate_groups(&self) -> Result<Vec<DuplicateGroup>> {
        Ok(list(self.inner.duplicate_groups()?))
    }

    /// Show `others` as editions of `primary`. Catalogue only; every file is kept.
    pub fn link_editions(&self, primary: i64, others: Vec<i64>) -> Result<()> {
        Ok(self.inner.link_editions(primary, &others)?)
    }

    pub fn unlink_edition(&self, id: i64) -> Result<()> {
        Ok(self.inner.unlink_edition(id)?)
    }

    /// Keep `keep`; move `others` to the recoverable trash after merging their tags,
    /// status and notes into `keep`.
    pub fn keep_one(&self, keep: i64, others: Vec<i64>) -> Result<CleanupOutcome> {
        Ok(self.inner.keep_one(keep, &others)?.into())
    }

    pub fn not_duplicates(&self, ids: Vec<i64>) -> Result<()> {
        Ok(self.inner.not_duplicates(&ids)?)
    }

    pub fn cover(&self, id: i64) -> Result<Option<Cover>> {
        Ok(self.inner.cover(id)?.map(Into::into))
    }

    pub fn store_cover(&self, id: i64, bytes: Vec<u8>) -> Result<()> {
        Ok(self.inner.store_cover(id, &bytes)?)
    }

    pub fn embedded_pdf_cover(&self, id: i64) -> Result<Option<Cover>> {
        Ok(self.inner.embedded_pdf_cover(id)?.map(Into::into))
    }

    pub fn refresh_metadata(&self) -> Result<RefreshOutcome> {
        Ok(self.inner.refresh_metadata()?.into())
    }

    /// Contacts Open Library. Call only on an explicit user action.
    pub fn fetch_online_metadata(&self) -> Result<FetchOutcome> {
        Ok(self.inner.fetch_online_metadata()?.into())
    }

    /// Contacts Open Library. Call only on an explicit user action.
    pub fn search_metadata(&self, book_id: i64, query: String) -> Result<u32> {
        Ok(self.inner.search_metadata(book_id, &query)?)
    }

    pub fn online_candidates(&self) -> Result<Vec<OnlineCandidate>> {
        Ok(list(self.inner.online_candidates()?))
    }

    pub fn apply_online_metadata(&self, candidate_ids: Vec<i64>) -> Result<ApplyOutcome> {
        Ok(self.inner.apply_online_metadata(&candidate_ids)?.into())
    }

    pub fn export_json(&self) -> Result<String> {
        Ok(self.inner.export_json()?)
    }
}
