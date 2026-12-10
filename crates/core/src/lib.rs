//! Book Manager core: an OS-independent library that catalogues a bookshelf in place.
//!
//! The filesystem is the source of truth. The SQLite catalogue indexes it and also
//! holds what only the user knows (reading status, tags, notes, organize history).
//! Native UIs call [`Library`]; nothing here touches the network except the two
//! explicit Open Library actions.

pub mod error;
pub mod fsutil;
pub mod metadata;
pub mod model;
pub mod timefmt;

mod db;

pub use error::{Error, Result};
pub use model::*;
