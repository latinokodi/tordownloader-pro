//! Metasearch client (Jackett / Prowlarr JSON APIs).
//!
//! **Deviation from the original, by design:** the Electron app spawned a Python
//! plugin runner (`qbit-runner.py`) that scraped latino sites. This Rust port
//! talks to a **Jackett v2.0 `/api/v2.0/indexers/all/results`** endpoint (JSON,
//! no XML parser needed) and/or a Prowlarr `/api/v1/search` endpoint. Rationale:
//! pure Rust, no child processes, no scraping of site-specific HTML, and the
//! user already runs Jackett in the original setup.
//!
//! Result normalisation ports the original rules (§1.4): dedupe by
//! `info_hash || link` keeping the highest seeders, then sort seeders desc.

use serde::Deserialize;

use crate::debrid::info_hash_from_magnet;
use crate::error::Result;

/// One search hit, normalised across indexers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchResult {
    pub title: String,
    pub size_bytes: u64,
    pub seeders: u32,
    pub peers: u32,
    pub indexer: String,
    /// Magnet URI when the indexer supplied one.
    pub magnet: Option<String>,
    /// `.torrent` download URL otherwise.
    pub link: Option<String>,
    pub info_hash: Option<String>,
}

impl SearchResult {
    /// Human size, same formatting rules as the original (`1.5 GB`).
    pub fn size_human(&self) -> String {
        format_size(self.size_bytes)
    }

    /// A stable dedupe key: hash first, then link.
    pub fn dedupe_key(&self) -> String {
        self.info_hash
            .clone()
            .or_else(|| self.magnet.as_deref().and_then(info_hash_from_magnet))
            .or_else(|| self.link.clone())
            .unwrap_or_else(|| self.title.to_ascii_lowercase())
    }

    /// The value to hand to the debrid "add" call.
    pub fn add_target(&self) -> Option<String> {
        self.magnet
            .clone()
            .filter(|m| m.starts_with("magnet:"))
            .or_else(|| self.link.clone())
    }
}

/// `1.5 GB` style formatting.
pub fn format_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    let value = bytes as f64;
    if value >= KB * KB * KB {
        format!("{:.1} GB", value / (KB * KB * KB))
    } else if value >= KB * KB {
        format!("{:.1} MB", value / (KB * KB))
    } else if value >= KB {
        format!("{:.1} KB", value / KB)
    } else {
        format!("{bytes} B")
    }
}

/// Indexer configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Indexer {
    /// Jackett: `{base}/api/v2.0/indexers/all/results?apikey=…&Query=…`
    Jackett { base: String },
    /// Prowlarr: `{base}/api/v1/search?apikey=…&query=…`
    Prowlarr { base: String },
}

/// Metasearch client.
pub struct MetasearchClient {
    client: reqwest::Client,
}

impl MetasearchClient {
    pub fn new(client: reqwest::Client) -> Self {
        Self { client }
    }

    /// Query one indexer.
    pub async fn search(
        &self,
        indexer: &Indexer,
        api_key: &str,
        query: &str,
    ) -> Result<Vec<SearchResult>> {
        let (url, is_jackett) = match indexer {
            Indexer::Jackett { base } => (
                format!(
                    "{}/api/v2.0/indexers/all/results?apikey={}&Query={}",
                    base.trim_end_matches('/'),
                    urlencoding::encode(api_key),
                    urlencoding::encode(query)
                ),
                true,
            ),
            Indexer::Prowlarr { base } => (
                format!(
                    "{}/api/v1/search?apikey={}&query={}&type=search",
                    base.trim_end_matches('/'),
                    urlencoding::encode(api_key),
                    urlencoding::encode(query)
                ),
                false,
            ),
        };

        let response = self.client.get(&url).send().await?;
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(crate::http::api_error("metasearch", status.as_u16(), &body));
        }

        let parsed = if is_jackett {
            parse_jackett(&body)?
        } else {
            parse_prowlarr(&body)?
        };
        Ok(normalise(parsed))
    }
}

/// Dedupe + sort, as the original runner did.
pub fn normalise(results: Vec<SearchResult>) -> Vec<SearchResult> {
    let mut best: Vec<SearchResult> = Vec::new();
    for candidate in results {
        match best
            .iter_mut()
            .find(|existing| existing.dedupe_key() == candidate.dedupe_key())
        {
            Some(existing) => {
                if candidate.seeders > existing.seeders {
                    *existing = candidate;
                }
            }
            None => best.push(candidate),
        }
    }
    best.sort_by(|a, b| b.seeders.cmp(&a.seeders));
    best
}

#[derive(Debug, Deserialize)]
struct JackettEnvelope {
    #[serde(default, alias = "Results")]
    results: Vec<JackettItem>,
}

#[derive(Debug, Deserialize)]
struct JackettItem {
    #[serde(default, alias = "Title")]
    title: String,
    #[serde(default, alias = "Size")]
    size: u64,
    #[serde(default, alias = "Seeders")]
    seeders: Option<u32>,
    #[serde(default, alias = "Peers")]
    peers: Option<u32>,
    #[serde(default, alias = "MagnetUri")]
    magnet_uri: Option<String>,
    #[serde(default, alias = "Link")]
    link: Option<String>,
    #[serde(default, alias = "InfoHash")]
    info_hash: Option<String>,
    #[serde(default, alias = "Tracker")]
    tracker: Option<String>,
    #[serde(default, alias = "Indexer")]
    indexer: Option<String>,
}

fn parse_jackett(body: &str) -> Result<Vec<SearchResult>> {
    let envelope: JackettEnvelope = serde_json::from_str(body)?;
    Ok(envelope
        .results
        .into_iter()
        .map(|item| {
            let magnet = item.magnet_uri.filter(|m| m.starts_with("magnet:"));
            let info_hash = item
                .info_hash
                .map(|h| h.trim().to_ascii_lowercase())
                .filter(|h| !h.is_empty())
                .or_else(|| magnet.as_deref().and_then(info_hash_from_magnet));
            SearchResult {
                title: item.title,
                size_bytes: item.size,
                seeders: item.seeders.unwrap_or(0),
                peers: item.peers.unwrap_or(0),
                indexer: item
                    .indexer
                    .or(item.tracker)
                    .unwrap_or_else(|| "jackett".to_string()),
                magnet,
                link: item.link.filter(|l| l.starts_with("http")),
                info_hash,
            }
        })
        .collect())
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProwlarrItem {
    #[serde(default)]
    title: String,
    #[serde(default)]
    size: u64,
    #[serde(default)]
    seeders: Option<u32>,
    #[serde(default)]
    leechers: Option<u32>,
    #[serde(default)]
    magnet_url: Option<String>,
    #[serde(default)]
    download_url: Option<String>,
    #[serde(default)]
    info_hash: Option<String>,
    #[serde(default)]
    indexer: Option<String>,
}

fn parse_prowlarr(body: &str) -> Result<Vec<SearchResult>> {
    let items: Vec<ProwlarrItem> = serde_json::from_str(body)?;
    Ok(items
        .into_iter()
        .map(|item| {
            let magnet = item.magnet_url.filter(|m| m.starts_with("magnet:"));
            let info_hash = item
                .info_hash
                .map(|h| h.trim().to_ascii_lowercase())
                .filter(|h| !h.is_empty())
                .or_else(|| magnet.as_deref().and_then(info_hash_from_magnet));
            SearchResult {
                title: item.title,
                size_bytes: item.size,
                seeders: item.seeders.unwrap_or(0),
                peers: item.leechers.unwrap_or(0),
                indexer: item.indexer.unwrap_or_else(|| "prowlarr".to_string()),
                magnet,
                link: item.download_url.filter(|l| l.starts_with("http")),
                info_hash,
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(title: &str, hash: Option<&str>, link: Option<&str>, seeders: u32) -> SearchResult {
        SearchResult {
            title: title.into(),
            size_bytes: 1024,
            seeders,
            peers: 1,
            indexer: "test".into(),
            magnet: hash.map(|h| format!("magnet:?xt=urn:btih:{h}")),
            link: link.map(str::to_string),
            info_hash: hash.map(str::to_string),
        }
    }

    #[test]
    fn jackett_json_parses_and_normalises() {
        let body = r#"{
            "Results": [
                {"Title":"Show.S01E01.1080p","Size":1610612736,"Seeders":10,"Peers":2,
                 "MagnetUri":"magnet:?xt=urn:btih:AABBCCDDEEFF00112233445566778899AABBCCDD",
                 "Tracker":"latino","InfoHash":"AABBCCDDEEFF00112233445566778899AABBCCDD"},
                {"Title":"Show.S01E01.720p","Size":536870912,"Seeders":40,"Peers":5,
                 "MagnetUri":"magnet:?xt=urn:btih:AABBCCDDEEFF00112233445566778899AABBCCDD"}
            ]
        }"#;
        let parsed = parse_jackett(body).unwrap();
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].indexer, "latino");
        assert_eq!(
            parsed[0].info_hash.as_deref(),
            Some("aabbccddeeff00112233445566778899aabbccdd"),
            "hash is lowercased"
        );

        let normalised = normalise(parsed);
        assert_eq!(normalised.len(), 1, "same info hash dedupes to one entry");
        assert_eq!(normalised[0].seeders, 40, "the healthiest duplicate wins");
        assert_eq!(normalised[0].title, "Show.S01E01.720p");
    }

    #[test]
    fn prowlarr_json_parses() {
        let body = r#"[{"title":"Movie.2024.1080p","size":1073741824,"seeders":12,
            "leechers":3,"magnetUrl":"magnet:?xt=urn:btih:00112233445566778899AABBCCDDEEFF00112233",
            "indexer":"cinecalidad"}]"#;
        let parsed = parse_prowlarr(body).unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].seeders, 12);
        assert_eq!(parsed[0].peers, 3);
        assert_eq!(parsed[0].indexer, "cinecalidad");
        assert!(parsed[0].add_target().unwrap().starts_with("magnet:"));
    }

    #[test]
    fn dedupe_falls_back_to_link_when_no_hash() {
        let a = result("A", None, Some("https://x/a.torrent"), 5);
        let b = result("B", None, Some("https://x/a.torrent"), 9);
        let c = result("C", None, Some("https://x/c.torrent"), 1);
        let normalised = normalise(vec![a, b, c]);
        assert_eq!(normalised.len(), 2);
        assert_eq!(normalised[0].seeders, 9, "sorted by seeders desc");
    }

    #[test]
    fn size_formatting_matches_original_style() {
        assert_eq!(format_size(1536), "1.5 KB");
        assert_eq!(format_size(1024 * 1024), "1.0 MB");
        assert_eq!(format_size(1024 * 1024 * 1024), "1.0 GB");
        assert_eq!(format_size(42), "42 B");
    }

    #[test]
    fn add_target_prefers_magnet_then_link() {
        let with_magnet = result(
            "A",
            Some("AABBCCDDEEFF00112233445566778899AABBCCDD"),
            None,
            1,
        );
        assert!(with_magnet.add_target().unwrap().starts_with("magnet:"));
        let only_link = result("B", None, Some("https://x/b.torrent"), 1);
        assert_eq!(only_link.add_target().unwrap(), "https://x/b.torrent");
        let neither = SearchResult {
            title: "C".into(),
            size_bytes: 0,
            seeders: 0,
            peers: 0,
            indexer: "x".into(),
            magnet: None,
            link: None,
            info_hash: None,
        };
        assert!(neither.add_target().is_none());
    }
}
