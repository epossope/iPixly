//! iPixly core: the parts of the archive that must be correct before any
//! interface exists (ТЗ §5).
//!
//! - [`store`]: safe, verifiable writes of originals into a plain folder.
//! - [`catalog`]: the SQLite index tying a source device, an asset and a
//!   resource to a relative path and a SHA-256.
//! - [`jobs`]: the unique import queue with lease/retry/pause states.
//!
//! Nothing here talks to a phone. Adapters (`apple_usb`, `apple_wifi`,
//! `localsend`, `safari`) feed this core; the core never lies about
//! verification: a file is `done` only after its bytes were streamed, hashed,
//! flushed and atomically published.

pub mod catalog;
pub mod jobs;
pub mod store;
pub mod apple_metadata;

pub mod metadata;

pub mod apple_archive_bindings;
