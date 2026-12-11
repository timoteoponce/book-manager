//! Book Manager core: an OS-independent library that catalogues a bookshelf in place.
//!
//! The filesystem is the source of truth. The SQLite catalogue indexes it and also
//! holds what only the user knows (reading status, tags, notes, organize history).
//! Native UIs hold one [`Library`] per bookshelf. Nothing here touches the network
//! except the two explicit Open Library actions.
//!
//! Design rules: never move, rename or delete a book without an explicit request;
//! deletions go to a recoverable trash; book files are only rewritten atomically.

pub mod catalog;
pub mod cleanup;
pub mod covers;
pub mod duplicates;
pub mod error;
pub mod fsutil;
pub mod import;
pub mod library;
pub mod metadata;
pub mod model;
pub mod online;
pub mod organize;
pub mod sync;
pub mod tags;
pub mod timefmt;
pub mod trash;

mod db;

pub use error::{Error, Result};
pub use library::{JobState, Library, Observer};
pub use model::*;
