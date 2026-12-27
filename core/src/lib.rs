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

#[cfg(feature = "experimental-resume-staging")]
pub mod resume_staging;
pub mod embedded_date;
pub mod apple_face_crop;

#[cfg(feature = "experimental-cloud-reconciliation")]
pub mod cloud_reconciliation;

#[cfg(feature = "experimental-cloud-reconciliation")]
pub mod cloud_schedule;

#[cfg(all(windows, feature = "experimental-cloud-session-envelope"))]
pub mod cloud_session_envelope;

#[cfg(all(windows, target_pointer_width = "64", feature = "experimental-cloud-owner-dialog"))]
pub mod cloud_owner_dialog;

#[cfg(all(windows, target_pointer_width = "64", feature = "experimental-cloud-owner-dialog"))]
pub mod cloud_owner_wire;

#[cfg(all(windows, target_pointer_width = "64", feature = "experimental-cloud-worker-factory"))]
pub mod cloud_worker_factory;

#[cfg(all(windows, target_pointer_width = "64", feature = "experimental-cloud-v4-archive"))]
pub mod cloud_journal;

#[cfg(all(test,feature="experimental-cloud-rendition-ledger"))]
mod cloud_rendition_ledger_fixture;

pub mod service_paths;
