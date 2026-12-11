//! Plain data types returned by the core. Field names serialize in camelCase so the
//! CLI's JSON output matches the legacy HTTP API.

use serde::Serialize;

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Book {
    pub id: i64,
    pub path: String,
    pub folder: String,
    pub filename: String,
    pub title: String,
    pub author: String,
    pub format: String,
    pub size: i64,
    pub modified_at: String,
    pub status: String,
    pub tags: String,
    pub notes: String,
    pub last_synced_at: String,
    pub available: bool,
    pub series: String,
    pub series_index: String,
    /// Other editions or formats linked to this book (they are hidden from lists).
    pub editions: u32,
}

/// A book with the extended metadata stored in `book_metadata`.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BookDetail {
    pub book: Book,
    pub publisher: String,
    pub published_at: String,
    pub isbn: String,
    pub language: String,
    pub description: String,
    /// The other files of this book: its linked editions, or (for a linked edition)
    /// the primary and its siblings.
    pub editions: Vec<Book>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncResult {
    pub indexed: u32,
    pub renamed: u32,
    pub unavailable: u32,
}

/// Filters for [`crate::Library::books`]. Empty strings mean "no filter".
#[derive(Debug, Clone, Default)]
pub struct BookFilter {
    /// Free text matched against title, author, folder, filename, tags and series.
    pub query: String,
    pub format: String,
    /// A reading status, or [`crate::catalog::UNSET`] for books without one.
    pub status: String,
    /// An exact, case-insensitive tag, or [`crate::tags::UNTAGGED`].
    pub tag: String,
}

#[derive(Debug, Clone, Default)]
pub struct BookUpdate {
    pub status: String,
    pub tags: String,
    pub notes: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TagCount {
    pub name: String,
    pub count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CleanupReason {
    ExactDuplicate,
    SameIsbn,
    PossibleDuplicate,
    UnavailableRecord,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanupCandidate {
    pub id: i64,
    pub reason: CleanupReason,
    /// `high` or `medium`.
    pub confidence: String,
    pub path: String,
    pub title: String,
    pub author: String,
    pub format: String,
    pub size: i64,
    pub modified_at: String,
    /// Path of the copy that would be kept, for duplicate reasons.
    pub duplicate_of: String,
    pub available: bool,
    pub isbn: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanupOutcome {
    pub moved_to_trash: u32,
    pub forgotten: u32,
    pub trash_run: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrganizationProposal {
    pub id: i64,
    pub current: String,
    pub proposed: String,
    pub collision: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrashRun {
    pub id: String,
    pub files: u64,
    pub bytes: u64,
    pub created_at: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OnlineCandidate {
    pub id: i64,
    pub book_id: i64,
    pub book_title: String,
    pub provider: String,
    pub external_id: String,
    pub title: String,
    pub author: String,
    pub publisher: String,
    pub published_at: String,
    pub isbn: String,
    pub language: String,
    pub description: String,
    pub series: String,
    pub series_index: String,
    pub cover_url: String,
    pub fetched_at: String,
}

/// Progress of the long-running jobs, pushed to the [`crate::Observer`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Job {
    Sync,
    RefreshMetadata,
    FetchOnlineMetadata,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", tag = "type")]
pub enum Event {
    JobStarted {
        job: Job,
    },
    JobProgress {
        job: Job,
        current: u32,
        total: u32,
        failed: u32,
    },
    JobFinished {
        job: Job,
        error: Option<String>,
    },
    /// Books, tags or files changed; lists should reload.
    CatalogChanged,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TrashSummary {
    pub runs: Vec<TrashRun>,
    pub total_files: u64,
    pub total_bytes: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrganizeOutcome {
    pub moved: u32,
    pub run_id: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RefreshOutcome {
    pub refreshed: u32,
    pub failed: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchOutcome {
    pub books: u32,
    pub candidates: u32,
    pub failed: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyOutcome {
    pub applied: u32,
    /// Books whose catalogue entry was updated but whose file could not be rewritten.
    pub not_written: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cover {
    pub bytes: Vec<u8>,
    pub media_type: String,
}

/// Where a file from outside the bookshelf would go. Nothing is copied yet.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportProposal {
    /// Absolute path of the file to add.
    pub source: String,
    pub title: String,
    pub author: String,
    pub format: String,
    pub series: String,
    /// Suggested folder relative to the bookshelf root (`.` is the root itself).
    pub folder: String,
    /// Suggested file name, `Author - Title.ext`, made unique within the folder.
    pub filename: String,
    /// Suggested tags, borrowed from the books it is placed next to.
    pub tags: String,
    /// Why this folder was suggested.
    pub reason: String,
    /// A book on the shelf with identical contents; such files are skipped.
    pub duplicate_of: Option<i64>,
    pub duplicate_title: String,
    /// Set when the file cannot be added at all.
    pub problem: String,
}

/// One file to add, as confirmed (and possibly edited) by the user.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportItem {
    pub source: String,
    pub folder: String,
    pub filename: String,
    pub tags: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportOutcome {
    pub imported: u32,
    /// Ids of the new books.
    pub added: Vec<i64>,
    /// Sources skipped because an identical book is already on the shelf.
    pub skipped: Vec<String>,
}

/// Files that look like the same book: identical, same ISBN, other formats or editions.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DuplicateGroup {
    /// Why these files were grouped, for display.
    pub reason: String,
    /// `high` (identical files or same ISBN) or `medium` (title and author).
    pub confidence: String,
    pub books: Vec<Book>,
    /// The book to keep, or to show when linked: newest edition, then the one with
    /// your tags, status or notes, then EPUB over PDF, then the larger file.
    pub suggested: i64,
}
