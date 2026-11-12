//! TorDownloader PRO — pure-Rust debrid client.
//!
//! Architecture (see `docs/standards/rust-core.md`):
//! ```text
//! Tauri shell (ui/)  ->  app (orchestration)  ->  core (layout, downloader, debrid, db, cache)
//! ```
//! The core modules never touch the UI; the UI never touches the network. All
//! blocking work (SQLite, hashing, filesystem scans) runs inside `spawn_blocking`.

pub mod app;
pub mod cache;
pub mod cloudflare;
pub mod comet;
pub mod db;
pub mod debrid;
pub mod downloader;
pub mod engines;
pub mod error;
pub mod http;
pub mod layout;
pub mod parse;
pub mod paths;
pub mod secrets;
pub mod sources;
pub mod subtitles;
pub mod tmdb;
pub mod torrentio;
pub mod worker;

/// Crate version, surfaced in the UI and in the User-Agent.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
