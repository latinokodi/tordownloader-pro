//! Torrent **search sources**: Comet and Torrentio.
//!
//! This app is debrid-only, so "search" means: turn a title into an IMDb id
//! (TMDB), ask the Stremio-style addons for releases, and return magnets/hashes.
//! The magnet is then handed to TorBox / Real-Debrid, which downloads in its own
//! cloud; nothing here joins a swarm.
//!
//! Source failures are tolerated individually — if Torrentio is down, Comet
//! results still come back, and the caller gets a warning-free partial list.

use serde::{Deserialize, Serialize};

use crate::comet::CometClient;
use crate::error::Result;
use crate::layout::MediaKind;
use crate::torrentio::TorrentioClient;

/// Label used for Comet results in the UI.
pub const SOURCE_COMET: &str = "Cometa";
/// Label used for Torrentio results in the UI.
pub const SOURCE_TORRENTIO: &str = "Torrentio";

/// One search hit, normalised across sources.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SearchResult {
    pub title: String,
    pub size_bytes: Option<u64>,
    pub seeders: Option<u32>,
    pub peers: Option<u32>,
    /// Which source produced it (`Cometa`, `Torrentio`).
    pub indexer: String,
    /// Magnet URI when the addon supplied an info hash.
    pub magnet: Option<String>,
    pub info_hash: Option<String>,
    /// Direct link, when the addon offers one instead of a hash.
    pub link: Option<String>,
}

impl SearchResult {
    fn dedupe_key(&self) -> String {
        self.info_hash
            .as_deref()
            .map(|hash| format!("hash:{hash}"))
            .unwrap_or_else(|| format!("name:{}", self.title.to_ascii_lowercase()))
    }
}

/// Both sources, queried together.
pub struct SourceSet {
    comet: CometClient,
    torrentio: TorrentioClient,
}

impl SourceSet {
    /// Both sources bound to the manifests this build ships with.
    pub fn production(http: &reqwest::Client) -> Self {
        Self {
            comet: CometClient::production(http.clone()),
            torrentio: TorrentioClient::production(http.clone()),
        }
    }

    /// Source names, for the UI footer/status line.
    pub fn names(&self) -> [&'static str; 2] {
        [SOURCE_COMET, SOURCE_TORRENTIO]
    }

    /// Query both sources for one movie/episode and merge the results.
    pub async fn search(
        &self,
        imdb_id: &str,
        kind: MediaKind,
        season: Option<u32>,
        episode: Option<u32>,
    ) -> Vec<SearchResult> {
        let (comet, torrentio) = tokio::join!(
            self.comet.streams(kind, imdb_id, season, episode),
            self.torrentio.streams(kind, imdb_id, season, episode),
        );

        let mut hits: Vec<SearchResult> = Vec::new();

        match comet {
            Ok(streams) => {
                tracing::debug!(count = streams.len(), "comet results");
                hits.extend(streams.into_iter().map(|stream| {
                    let magnet = stream.magnet();
                    SearchResult {
                        title: stream.title,
                        size_bytes: stream.size,
                        seeders: None,
                        peers: None,
                        indexer: SOURCE_COMET.to_string(),
                        magnet,
                        info_hash: stream.info_hash,
                        link: None,
                    }
                }));
            }
            Err(error) => tracing::warn!(%error, "comet search failed"),
        }

        match torrentio {
            Ok(streams) => {
                tracing::debug!(count = streams.len(), "torrentio results");
                hits.extend(streams.into_iter().map(|stream| {
                    let magnet = stream.magnet();
                    SearchResult {
                        title: stream.title,
                        size_bytes: stream.size,
                        seeders: stream.seeders,
                        peers: None,
                        indexer: SOURCE_TORRENTIO.to_string(),
                        magnet,
                        info_hash: stream.info_hash,
                        link: None,
                    }
                }));
            }
            Err(error) => tracing::warn!(%error, "torrentio search failed"),
        }

        merge(hits)
    }
}

/// Kinds tried for a free-text search, in order.
///
/// The Electron build searches by name and never asks the user for a type, so
/// the same behaviour is kept: a title is resolved against TMDB as both a series
/// and a movie, and whichever matches contributes results.
pub fn search_kinds(kind: Option<MediaKind>) -> Vec<MediaKind> {
    match kind {
        Some(kind) => vec![kind],
        None => vec![MediaKind::Series, MediaKind::Movie],
    }
}

/// Resolve a free-text title through TMDB (series first, then movie) and query
/// both sources for every match. No season/episode is required: without them the
/// addons return the whole show.
pub async fn search_by_title(
    http: &reqwest::Client,
    tmdb_key: &str,
    tmdb_api: &str,
    title: &str,
    kind: Option<MediaKind>,
    season: Option<u32>,
    episode: Option<u32>,
) -> Result<Vec<SearchResult>> {
    let tmdb = crate::tmdb::TmdbClient::new(
        http.clone(),
        tmdb_api.to_string(),
        Some(tmdb_key.to_string()),
    );
    let mut collected: Vec<SearchResult> = Vec::new();
    for candidate in search_kinds(kind) {
        match tmdb.imdb_id(title, candidate).await {
            Ok(Some(imdb_id)) => {
                collected.extend(search_by_imdb(http, &imdb_id, candidate, season, episode).await);
            }
            Ok(None) => {}
            Err(error) => tracing::debug!(%error, ?candidate, "tmdb lookup failed"),
        }
    }
    // Direct tracker scrapes (native ports of the qBittorrent-format plugins).
    let engine_hits = crate::engines::EngineSearch::registry(http.clone())
        .search(title)
        .await
        .unwrap_or_default();
    tracing::debug!(count = engine_hits.len(), "engine hits");
    collected.extend(engine_hits.into_iter().map(|hit| {
        let info_hash = hit.magnet.as_deref().and_then(crate::parse::extract_hash);
        let indexer = hit.engine.clone();
        SearchResult {
            title: hit.name,
            size_bytes: hit.size_bytes,
            seeders: hit.seeds,
            peers: hit.peers,
            indexer,
            magnet: hit.magnet,
            info_hash,
            link: hit.torrent_url,
        }
    }));

    if collected.is_empty() {
        return Err(crate::error::AppError::Validation(format!(
            "no se encontró nada para «{title}» en Comet, Torrentio ni los trackers"
        )));
    }
    Ok(merge(collected))
}
/// Query both sources for an already-resolved IMDb id.
pub async fn search_by_imdb(
    http: &reqwest::Client,
    imdb_id: &str,
    kind: MediaKind,
    season: Option<u32>,
    episode: Option<u32>,
) -> Vec<SearchResult> {
    SourceSet::production(http)
        .search(imdb_id, kind, season, episode)
        .await
}

/// Dedupe by hash (fallback: title) keeping the entry with most seeds, then sort.
pub fn merge(hits: Vec<SearchResult>) -> Vec<SearchResult> {
    use std::collections::HashMap;
    let mut best: HashMap<String, SearchResult> = HashMap::new();
    for hit in hits {
        let key = hit.dedupe_key();
        match best.get(&key) {
            Some(existing) if existing.seeders.unwrap_or(0) >= hit.seeders.unwrap_or(0) => {}
            _ => {
                best.insert(key, hit);
            }
        }
    }
    let mut out: Vec<SearchResult> = best.into_values().collect();
    out.sort_by(|a, b| {
        b.seeders
            .unwrap_or(0)
            .cmp(&a.seeders.unwrap_or(0))
            .then(b.size_bytes.unwrap_or(0).cmp(&a.size_bytes.unwrap_or(0)))
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(title: &str, hash: Option<&str>, seeds: Option<u32>, size: Option<u64>) -> SearchResult {
        SearchResult {
            title: title.to_string(),
            size_bytes: size,
            seeders: seeds,
            peers: None,
            indexer: SOURCE_COMET.to_string(),
            magnet: hash.map(|value| format!("magnet:?xt=urn:btih:{value}")),
            info_hash: hash.map(str::to_string),
            link: None,
        }
    }

    #[test]
    fn merge_keeps_the_healthiest_copy_and_sorts_by_seeds() {
        let merged = merge(vec![
            hit("A", Some("abcd1234"), Some(3), Some(100)),
            hit("A (torrentio)", Some("abcd1234"), Some(90), Some(100)),
            hit("B", None, Some(10), Some(900)),
        ]);
        assert_eq!(merged.len(), 2);
        assert_eq!(
            merged[0].seeders,
            Some(90),
            "same hash collapses to the best copy"
        );
        assert_eq!(merged[1].title, "B", "lower seed entry sorts last");
    }

    #[test]
    fn merge_prefers_larger_release_on_equal_seeds() {
        let merged = merge(vec![
            hit("small", None, Some(5), Some(1024)),
            hit("big", None, Some(5), Some(9_000_000_000)),
        ]);
        assert_eq!(merged[0].title, "big");
    }

    #[test]
    fn a_title_search_tries_series_and_movie() {
        assert_eq!(
            search_kinds(None),
            vec![MediaKind::Series, MediaKind::Movie],
            "no type selector: both kinds are tried"
        );
        assert_eq!(search_kinds(Some(MediaKind::Movie)), vec![MediaKind::Movie]);
    }

    #[test]
    fn source_labels_are_the_ones_the_ui_shows() {
        assert_eq!(SOURCE_COMET, "Cometa");
        assert_eq!(SOURCE_TORRENTIO, "Torrentio");
    }
}
