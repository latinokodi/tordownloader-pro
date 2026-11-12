//! Native ports of the qBittorrent search plugins the Electron build ships.
//!
//! The app is **debrid-only**: these scrapers never join a swarm. They turn a
//! query into magnet links / info hashes, which are then handed to TorBox or
//! Real-Debrid, which downloads in its own cloud.
//!
//! One Rust type per site (mirroring `electron/qbit-plugins/engines/*.py`), split
//! into three sets so the ports can be written independently:
//! [`set_a`] (general trackers), [`set_b`] (indexers/aggregators),
//! [`set_c`] (latino/scene sites). Each engine is pure: build a URL, parse HTML.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use tokio::task::JoinSet;

use crate::error::Result;

pub mod set_a;
pub mod set_b;
pub mod set_c;

/// One release found by one engine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EngineHit {
    /// Engine id, e.g. `1337x`.
    pub engine: String,
    pub name: String,
    /// `magnet:` URI when the site exposes an info hash.
    pub magnet: Option<String>,
    /// Direct `.torrent` URL when the site only links a download.
    pub torrent_url: Option<String>,
    pub size_bytes: Option<u64>,
    pub seeds: Option<u32>,
    pub peers: Option<u32>,
    /// Site detail page (useful when debugging a parser).
    pub detail_url: Option<String>,
}

impl EngineHit {
    /// Source label for the UI (`1337x`, `PirateBay`, …).
    pub fn id_label(&self) -> String {
        self.engine.clone()
    }

    /// Dedupe key: info hash when present, else the lowercased title.
    pub fn dedupe_key(&self) -> String {
        self.magnet
            .as_deref()
            .and_then(crate::parse::extract_hash)
            .map(|hash| format!("hash:{hash}"))
            .unwrap_or_else(|| format!("name:{}", self.name.to_ascii_lowercase()))
    }
}

/// One tracker scraper. Implementations are pure: build a URL, parse a body.
pub trait SearchEngine: Send + Sync {
    /// Stable id, matching the Electron plugin file name (`1337x`, `piratebay`…).
    fn id(&self) -> &'static str;
    /// Human label used as the row's source in the UI.
    fn label(&self) -> &'static str;
    /// Site base URL.
    fn base_url(&self) -> &'static str;
    /// Search URL for a query (URL-encode the query).
    fn search_url(&self, query: &str) -> String;
    /// Parse a search results page. Must never panic.
    fn parse(&self, body: &str) -> Vec<EngineHit>;
}

/// Runs the whole registry.
pub struct EngineSearch {
    client: reqwest::Client,
    engines: Vec<Arc<dyn SearchEngine>>,
    per_engine_timeout: Duration,
}

impl EngineSearch {
    /// All engines this build knows about.
    pub fn registry(client: reqwest::Client) -> Self {
        let mut engines: Vec<Arc<dyn SearchEngine>> = Vec::new();
        engines.extend(set_a::engines());
        engines.extend(set_b::engines());
        engines.extend(set_c::engines());
        Self {
            client,
            engines,
            per_engine_timeout: Duration::from_secs(15),
        }
    }

    pub fn engine_count(&self) -> usize {
        self.engines.len()
    }

    pub fn ids(&self) -> Vec<&'static str> {
        self.engines.iter().map(|engine| engine.id()).collect()
    }

    /// Search every engine concurrently; a failing site never fails the search.
    pub async fn search(&self, query: &str) -> Result<Vec<EngineHit>> {
        let query = query.trim().to_string();
        if query.is_empty() {
            return Ok(Vec::new());
        }

        let mut tasks: JoinSet<Vec<EngineHit>> = JoinSet::new();
        for engine in &self.engines {
            let client = self.client.clone();
            let engine = Arc::clone(engine);
            let url = engine.search_url(&query);
            let id = engine.id();
            let timeout = self.per_engine_timeout;
            tasks.spawn(async move {
                // Cloudflare challenges are solved through the WebView2 bridge
                // installed by the desktop shell (see `src/cloudflare.rs`).
                let body =
                    match tokio::time::timeout(timeout, crate::cloudflare::fetch(&client, &url))
                        .await
                    {
                        Ok(Ok(body)) => body,
                        Ok(Err(error)) => {
                            tracing::debug!(engine = id, %error, "engine request failed");
                            String::new()
                        }
                        Err(_) => {
                            tracing::debug!(engine = id, "engine request timed out");
                            String::new()
                        }
                    };
                if body.is_empty() {
                    return Vec::new();
                }
                let hits = engine.parse(&body);
                tracing::debug!(engine = id, hits = hits.len(), "engine finished");
                hits
            });
        }

        let mut hits: Vec<EngineHit> = Vec::new();
        while let Some(joined) = tasks.join_next().await {
            match joined {
                Ok(mut found) => hits.append(&mut found),
                Err(error) => tracing::warn!(%error, "engine task failed"),
            }
        }
        Ok(dedupe(hits))
    }
}

/// Collapse duplicates, keeping the entry with the most seeds.
pub fn dedupe(hits: Vec<EngineHit>) -> Vec<EngineHit> {
    let mut best: HashMap<String, EngineHit> = HashMap::new();
    for hit in hits {
        let key = hit.dedupe_key();
        match best.get(&key) {
            Some(existing) if existing.seeds.unwrap_or(0) >= hit.seeds.unwrap_or(0) => {}
            _ => {
                best.insert(key, hit);
            }
        }
    }
    let mut out: Vec<EngineHit> = best.into_values().collect();
    out.sort_by(|a, b| b.seeds.unwrap_or(0).cmp(&a.seeds.unwrap_or(0)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(name: &str, hash: Option<&str>, seeds: u32) -> EngineHit {
        EngineHit {
            engine: "test".into(),
            name: name.into(),
            magnet: hash.map(|value| format!("magnet:?xt=urn:btih:{value}")),
            torrent_url: None,
            size_bytes: None,
            seeds: Some(seeds),
            peers: None,
            detail_url: None,
        }
    }

    #[test]
    fn dedupe_keeps_the_healthiest_copy() {
        let merged = dedupe(vec![
            hit(
                "A 1080p",
                Some("7297b0044eff44f2d8b89da893536ad7beed8e02"),
                3,
            ),
            hit(
                "A 1080p (other)",
                Some("7297B0044EFF44F2D8B89DA893536AD7BEED8E02"),
                40,
            ),
            hit("B", None, 7),
        ]);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].seeds, Some(40));
    }

    #[test]
    fn registry_has_unique_ids() {
        let search = EngineSearch::registry(reqwest::Client::new());
        let mut ids = search.ids();
        let total = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), total, "engine ids must be unique");
    }
}
