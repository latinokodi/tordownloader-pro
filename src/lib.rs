//! TorDownloader PRO — pure-Rust debrid client.
//!
//! Architecture (see `docs/standards/rust-core.md`):
//! ```text
//! ui (egui)  ->  app (orchestration)  ->  core (layout, downloader, debrid, db, cache)
//! ```
//! The core modules never touch the GUI; the GUI never touches the network. All
//! blocking work (SQLite, hashing, filesystem scans) runs inside `spawn_blocking`.

pub mod app;
pub mod cache;
pub mod db;
pub mod debrid;
pub mod downloader;
pub mod error;
pub mod http;
pub mod layout;
pub mod metasearch;
pub mod secrets;
pub mod subtitles;
pub mod tmdb;
pub mod worker;

/// Crate version, surfaced in the UI and in the User-Agent.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
