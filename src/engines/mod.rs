//! Shared helpers for torrent search sources.
//!
//! Originally the app shipped a set of qBittorrent-format *search plugins* (one
//! scraper per tracker). That is **not** what this app does: it is debrid-only
//! and searches exclusively through Stremio-style addons (Comet and Torrentio,
//! see [`crate::sources`]). What remains here are the parsing helpers those
//! sources and their tests share: size strings, info hashes, magnets, labels.

pub mod util;

pub use util::{clean_text, extract_hash, magnet_from_hash, parse_count, parse_size};
