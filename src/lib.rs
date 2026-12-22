//! paperlit — local-first literature asset manager.
//!
//! M1 scope: Rust skeleton, catalog, read-only ingest, exact search, doctor,
//! stats, and tests.  Semantic search, PDF conversion, remote search, and the
//! agent skill are M3–M5.

pub mod attachments;
pub mod chunk;
pub mod cli;
pub mod config;
pub mod convert;
pub mod db;
pub mod error;
pub mod groups;
pub mod ingest;
pub mod maintenance;
pub mod metadata;
pub mod model;
pub mod query;
pub mod read;
pub mod remote;
pub mod schema;
pub mod semantic;
pub mod text;
mod tui;
pub mod versions;
