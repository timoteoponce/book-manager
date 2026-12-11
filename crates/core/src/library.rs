//! [`Library`]: the entry point native UIs hold for one bookshelf.
//!
//! Concurrency rules:
//! - One process per library: an exclusive lock on `.book-manager/lock` is held for
//!   the lifetime of the `Library`. A second process gets [`Error::Locked`].
//! - Within the process, every operation that moves or rewrites files, or rebuilds
//!   the index (sync, metadata refresh, delete, cleanup, organize, trash), takes the
//!   job lock and fails fast with [`Error::Busy`] if another job holds it.
//! - Reads and catalogue-only edits (status, tags, notes) never wait for jobs; SQLite
//!   WAL keeps them consistent.

use crate::db;
use crate::error::{Error, Result};
use crate::model::{Event, Job};
use rusqlite::Connection;
use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};

pub const APP_DATA_DIR: &str = ".book-manager";

/// Receives progress and change notifications. Called from the thread running the
/// operation, so UI implementations must hop to their main thread.
pub trait Observer: Send + Sync {
    fn on_event(&self, event: Event);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JobState {
    pub job: Job,
    pub current: u32,
    pub total: u32,
    pub failed: u32,
}

pub struct Library {
    root: PathBuf,
    db_path: PathBuf,
    jobs: Mutex<()>,
    state: Mutex<Option<JobState>>,
    observer: RwLock<Option<Arc<dyn Observer>>>,
    _lock_file: File,
}

impl Library {
    /// Open (and create if needed) the catalogue for the bookshelf at `root`.
    /// `db_path` defaults to `<root>/.book-manager/catalog.sqlite`, the location the
    /// packaged legacy binary used, so an existing catalogue is adopted as is.
    pub fn open(root: impl AsRef<Path>, db_path: Option<PathBuf>) -> Result<Library> {
        let root = root.as_ref();
        if !root.is_dir() {
            return Err(Error::NotFound(format!(
                "bookshelf folder not found: {}",
                root.display()
            )));
        }
        let root = root.canonicalize()?;
        let data_dir = root.join(APP_DATA_DIR);
        std::fs::create_dir_all(&data_dir)?;
        let lock_file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(data_dir.join("lock"))?;
        match lock_file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Err(Error::Locked),
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }
        let db_path = db_path.unwrap_or_else(|| data_dir.join("catalog.sqlite"));
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        db::migrate(&db::connect(&db_path)?)?;
        Ok(Library {
            root,
            db_path,
            jobs: Mutex::new(()),
            state: Mutex::new(None),
            observer: RwLock::new(None),
            _lock_file: lock_file,
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    pub fn set_observer(&self, observer: Option<Arc<dyn Observer>>) {
        *self.observer.write().unwrap() = observer;
    }

    /// The job currently running, if any, with its progress.
    pub fn current_job(&self) -> Option<JobState> {
        *self.state.lock().unwrap()
    }

    pub(crate) fn connection(&self) -> Result<Connection> {
        db::connect(&self.db_path)
    }

    pub(crate) fn emit(&self, event: Event) {
        if let Some(observer) = self.observer.read().unwrap().as_ref() {
            observer.on_event(event);
        }
    }

    /// Take the job lock or fail with `Busy`.
    pub(crate) fn exclusive(&self) -> Result<MutexGuard<'_, ()>> {
        self.jobs.try_lock().map_err(|_| {
            let running = match self.current_job().map(|state| state.job) {
                Some(Job::Sync) => "a sync is in progress",
                Some(Job::RefreshMetadata) => "a metadata refresh is in progress",
                Some(Job::FetchOnlineMetadata) => "an online metadata lookup is in progress",
                None => "another operation is changing the library",
            };
            Error::Busy(format!("{running}; try again when it finishes"))
        })
    }

    pub(crate) fn job_started(&self, job: Job, total: u32) {
        *self.state.lock().unwrap() = Some(JobState {
            job,
            current: 0,
            total,
            failed: 0,
        });
        self.emit(Event::JobStarted { job });
    }

    pub(crate) fn job_progress(&self, job: Job, current: u32, total: u32, failed: u32) {
        *self.state.lock().unwrap() = Some(JobState {
            job,
            current,
            total,
            failed,
        });
        self.emit(Event::JobProgress {
            job,
            current,
            total,
            failed,
        });
    }

    pub(crate) fn job_finished<T>(&self, job: Job, result: &Result<T>) {
        *self.state.lock().unwrap() = None;
        self.emit(Event::JobFinished {
            job,
            error: result.as_ref().err().map(ToString::to_string),
        });
        self.emit(Event::CatalogChanged);
    }

    /// Absolute path for a catalogue-relative path.
    pub(crate) fn absolute(&self, relative: &str) -> PathBuf {
        let mut path = self.root.clone();
        for part in relative.split('/') {
            path.push(part);
        }
        path
    }

    /// Absolute path of a book that is still where the catalogue says, for open/reveal.
    pub fn book_file(&self, id: i64) -> Result<PathBuf> {
        let relative: String = self
            .connection()?
            .query_row("SELECT path FROM books WHERE id = ?1", [id], |row| {
                row.get(0)
            })
            .map_err(|_| Error::NotFound("book not found".into()))?;
        let path = self.absolute(&relative);
        if !path.exists() {
            return Err(Error::NotFound(
                "book is no longer at its indexed path; sync first".into(),
            ));
        }
        Ok(path)
    }
}
