//! Comet ("Cometa") Stremio addon client.
//!
//! The app is pinned to the user's Comet manifest — the encoded configuration in
//! the URL defines the language (`la` required/preferred), size limits and result
//! format, so it must be used verbatim rather than rebuilt.
//!
//! Protocol (Stremio addon):
//! * `GET <manifest-url>` → `{ name, version, id, types, resources }`
//! * `GET <base>/stream/{type}/{imdbId}.json` (movie)
//! * `GET <base>/stream/series/{imdbId}:{season}:{episode}.json`
//!
//! `base` is the manifest URL without its trailing `/manifest.json`.

use serde::Serialize;

use crate::error::{AppError, Result};
use crate::layout::MediaKind;

/// The Comet manifest this build uses (single source of truth).
pub const DEFAULT_MANIFEST_URL: &str = "https://cometa.stremx.net/eyJtYXhSZXN1bHRzUGVyUmVzb2x1dGlvbiI6MCwibWF4U2l6ZSI6MjE0NzQ4MzY0ODAsImNhY2hlZE9ubHkiOmZhbHNlLCJzb3J0Q2FjaGVkVW5jYWNoZWRUb2dldGhlciI6ZmFsc2UsInJlbW92ZVRyYXNoIjp0cnVlLCJyZXN1bHRGb3JtYXQiOlsiYWxsIl0sImRlYnJpZFNlcnZpY2VzIjpbXSwiZW5hYmxlVG9ycmVudCI6dHJ1ZSwiZGVkdXBsaWNhdGVTdHJlYW1zIjpmYWxzZSwic2NyYXBlRGVicmlkQWNjb3VudFRvcnJlbnRzIjpmYWxzZSwiZGVicmlkU3RyZWFtUHJveHlQYXNzd29yZCI6IiIsImxhbmd1YWdlcyI6eyJyZXF1aXJlZCI6WyJsYSJdLCJhbGxvd2VkIjpbXSwiZXhjbHVkZSI6W10sInByZWZlcnJlZCI6WyJsYSJdfSwicmVzb2x1dGlvbnMiOnsicjQ4MHAiOmZhbHNlLCJyMzYwcCI6ZmFsc2UsInIyNDBwIjpmYWxzZX0sIm9wdGlvbnMiOnsicmVtb3ZlX3JhbmtzX3VuZGVyIjotMTAwMDAwMDAwMDAsImFsbG93X2VuZ2xpc2hfaW5fbGFuZ3VhZ2VzIjp0cnVlLCJyZW1vdmVfdW5rbm93bl9sYW5ndWFnZXMiOmZhbHNlfX0=/manifest.json";

/// Parsed Comet manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CometManifest {
    pub name: String,
    pub version: String,
    pub id: String,
    pub types: Vec<String>,
    /// True when the addon declares the `stream` resource.
    pub has_streams: bool,
}

/// One stream (release) offered by Comet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CometStream {
    /// Release/file name shown to the user.
    pub title: String,
    /// Provider label from the addon (`[TORRENT🧲] Comet 2160p`).
    pub name: String,
    pub description: Option<String>,
    pub info_hash: Option<String>,
    pub file_idx: Option<u32>,
    pub size: Option<u64>,
}

impl CometStream {
    /// `magnet:` URI for this release, when the addon supplied a torrent hash.
    pub fn magnet(&self) -> Option<String> {
        let hash = self.info_hash.as_deref()?.trim();
        if hash.is_empty() {
            return None;
        }
        let mut magnet = format!("magnet:?xt=urn:btih:{hash}");
        if !self.title.is_empty() {
            magnet.push_str("&dn=");
            magnet.push_str(&urlencoding::encode(&self.title));
        }
        Some(magnet)
    }
}

/// Comet addon client.
pub struct CometClient {
    client: reqwest::Client,
    manifest_url: String,
}

impl CometClient {
    pub fn new(client: reqwest::Client, manifest_url: impl Into<String>) -> Self {
        Self {
            client,
            manifest_url: manifest_url.into(),
        }
    }

    /// Client bound to the manifest this build ships with.
    pub fn production(client: reqwest::Client) -> Self {
        Self::new(client, DEFAULT_MANIFEST_URL)
    }

    pub fn manifest_url(&self) -> &str {
        &self.manifest_url
    }

    /// Addon base URL: the manifest URL without `/manifest.json`.
    pub fn base_url(&self) -> String {
        let trimmed = self.manifest_url.trim_end_matches('/');
        trimmed
            .strip_suffix("/manifest.json")
            .unwrap_or(trimmed)
            .to_string()
    }

    /// Stremio resource path for a movie or an episode.
    pub fn stream_path(
        kind: MediaKind,
        imdb_id: &str,
        season: Option<u32>,
        episode: Option<u32>,
    ) -> String {
        match (kind, season, episode) {
            (MediaKind::Series, Some(season), Some(episode)) => {
                format!("/stream/series/{imdb_id}:{season}:{episode}.json")
            }
            (MediaKind::Series, _, _) => format!("/stream/series/{imdb_id}.json"),
            (MediaKind::Movie, _, _) => format!("/stream/movie/{imdb_id}.json"),
        }
    }

    /// Fetch and parse the manifest (also used as the "is Comet configured?" probe).
    pub async fn manifest(&self) -> Result<CometManifest> {
        let response = self.client.get(&self.manifest_url).send().await?;
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(crate::http::api_error("cometa", status.as_u16(), &body));
        }
        parse_manifest(&body)
    }

    /// Fetch the releases for one movie/episode.
    pub async fn streams(
        &self,
        kind: MediaKind,
        imdb_id: &str,
        season: Option<u32>,
        episode: Option<u32>,
    ) -> Result<Vec<CometStream>> {
        let url = format!(
            "{}{}",
            self.base_url(),
            Self::stream_path(kind, imdb_id, season, episode)
        );
        let response = self.client.get(&url).send().await?;
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(crate::http::api_error("cometa", status.as_u16(), &body));
        }
        parse_streams(&body)
    }
}

/// Parse a manifest body.
pub fn parse_manifest(body: &str) -> Result<CometManifest> {
    let value: serde_json::Value = serde_json::from_str(body)?;
    let name = value
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("Comet")
        .to_string();
    if value.get("id").is_none() && value.get("version").is_none() {
        return Err(AppError::Validation(
            "el manifiesto de Comet no tiene el formato esperado".to_string(),
        ));
    }
    let types = value
        .get("types")
        .and_then(|v| v.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let has_streams = value
        .get("resources")
        .and_then(|v| v.as_array())
        .map(|items| {
            items.iter().any(|item| match item {
                serde_json::Value::String(name) => name == "stream",
                other => other.get("name").and_then(|n| n.as_str()) == Some("stream"),
            })
        })
        .unwrap_or(false);

    Ok(CometManifest {
        name,
        version: value
            .get("version")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string(),
        id: value
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string(),
        types,
        has_streams,
    })
}

/// Parse a stream response body.
///
/// Real payload shape (observed from the pinned manifest):
/// ```json
/// {"name":"[TORRENT🧲] Comet 2160p",
///  "description":"📄 File.mkv\n👤 0 💾 8.3 GB …",
///  "behaviorHints":{"filename":"File.mkv","videoSize":8916391742},
///  "infoHash":"7297…","fileIdx":0}
/// ```
pub fn parse_streams(body: &str) -> Result<Vec<CometStream>> {
    let value: serde_json::Value = serde_json::from_str(body)?;
    let entries = value
        .get("streams")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let mut streams = Vec::with_capacity(entries.len());
    for entry in entries {
        let hints = entry.get("behaviorHints");
        let filename = hints
            .and_then(|h| h.get("filename"))
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let title = filename
            .clone()
            .or_else(|| {
                entry
                    .get("title")
                    .and_then(|v| v.as_str())
                    .map(str::to_string)
            })
            .unwrap_or_else(|| "Release de Comet".to_string());

        let info_hash = entry
            .get("infoHash")
            .and_then(|v| v.as_str())
            .map(|hash| hash.trim().to_ascii_lowercase())
            .filter(|hash| !hash.is_empty());

        streams.push(CometStream {
            title,
            name: entry
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("Comet")
                .to_string(),
            description: entry
                .get("description")
                .and_then(|v| v.as_str())
                .map(str::to_string),
            info_hash,
            file_idx: entry
                .get("fileIdx")
                .and_then(|v| v.as_u64())
                .map(|idx| idx as u32),
            size: hints
                .and_then(|h| h.get("videoSize"))
                .and_then(|v| v.as_u64()),
        });
    }

    // Biggest first: Comet returns mixed resolutions and the user wants the best.
    streams.sort_by(|a, b| b.size.unwrap_or(0).cmp(&a.size.unwrap_or(0)));
    Ok(streams)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST_FIXTURE: &str = r#"{
        "id": "stremio.cometa.fast",
        "version": "2.0.0",
        "name": "Cometa",
        "description": "Stremio Addon for debrid",
        "types": ["movie", "series", "anime", "other"],
        "resources": ["stream"],
        "behaviorHints": {"configurable": true, "configurationRequired": false}
    }"#;

    const STREAMS_FIXTURE: &str = r#"{
        "streams": [
            {
                "name": "[TORRENT🧲] Comet 2160p",
                "description": "📄 House.of.the.Dragon.S01E01.4k.dual-lat.mkv\n👤 0 💾 8.3 GB",
                "behaviorHints": {
                    "bingeGroup": "comet|torrent|7297b0044eff44f2d8b89da893536ad7beed8e02",
                    "filename": "House.of.the.Dragon.S01E01.4k.dual-lat.mkv",
                    "videoSize": 8916391742
                },
                "infoHash": "7297B0044EFF44F2D8B89DA893536AD7BEED8E02",
                "fileIdx": 0
            },
            {
                "name": "[TORRENT🧲] Comet 1080p",
                "behaviorHints": {"filename": "House.of.the.Dragon.S01E01.1080p.mkv", "videoSize": 1200000000},
                "infoHash": "00112233445566778899aabbccddeeff00112233"
            },
            {"name": "sin hash"}
        ]
    }"#;

    #[test]
    fn default_manifest_url_is_the_pinned_comet_config() {
        assert!(DEFAULT_MANIFEST_URL.starts_with("https://cometa.stremx.net/"));
        assert!(DEFAULT_MANIFEST_URL.ends_with("/manifest.json"));
        // The encoded config carries the latin-american language preference.
        assert!(DEFAULT_MANIFEST_URL.contains("eyJtYXhSZXN1bHRzUGVyUmVzb2x1dGlvbiI6"));
    }

    #[test]
    fn base_url_strips_the_manifest_suffix() {
        let client = CometClient::new(reqwest::Client::new(), DEFAULT_MANIFEST_URL);
        let base = client.base_url();
        assert!(base.starts_with("https://cometa.stremx.net/"));
        assert!(!base.ends_with("/manifest.json"));
        assert!(!base.ends_with('/'));
    }

    #[test]
    fn stream_paths_follow_the_stremio_protocol() {
        assert_eq!(
            CometClient::stream_path(MediaKind::Movie, "tt11198330", None, None),
            "/stream/movie/tt11198330.json"
        );
        assert_eq!(
            CometClient::stream_path(MediaKind::Series, "tt11198330", Some(1), Some(1)),
            "/stream/series/tt11198330:1:1.json"
        );
        // A series without episode context still produces a valid path.
        assert_eq!(
            CometClient::stream_path(MediaKind::Series, "tt11198330", None, None),
            "/stream/series/tt11198330.json"
        );
    }

    #[test]
    fn parses_the_real_manifest() {
        let manifest = parse_manifest(MANIFEST_FIXTURE).expect("manifest");
        assert_eq!(manifest.name, "Cometa");
        assert_eq!(manifest.version, "2.0.0");
        assert_eq!(manifest.id, "stremio.cometa.fast");
        assert!(manifest.has_streams);
        assert_eq!(manifest.types, vec!["movie", "series", "anime", "other"]);
    }

    #[test]
    fn parses_real_streams_sorted_by_size() {
        let streams = parse_streams(STREAMS_FIXTURE).expect("streams");
        assert_eq!(streams.len(), 3);
        assert_eq!(
            streams[0].size,
            Some(8_916_391_742),
            "biggest release first"
        );
        assert_eq!(
            streams[0].title, "House.of.the.Dragon.S01E01.4k.dual-lat.mkv",
            "filename is preferred over the addon label"
        );
        assert_eq!(
            streams[0].info_hash.as_deref(),
            Some("7297b0044eff44f2d8b89da893536ad7beed8e02"),
            "hash is lowercased"
        );
        assert_eq!(streams[2].info_hash, None);
    }

    #[test]
    fn magnet_is_built_from_the_hash_and_filename() {
        let streams = parse_streams(STREAMS_FIXTURE).expect("streams");
        let magnet = streams[0].magnet().expect("magnet");
        assert!(magnet.starts_with("magnet:?xt=urn:btih:7297b0044eff44f2d8b89da893536ad7beed8e02"));
        assert!(magnet.contains("&dn=House.of.the.Dragon.S01E01.4k.dual-lat.mkv"));
        assert!(streams[2].magnet().is_none(), "no hash, no magnet");
    }

    #[test]
    fn empty_or_foreign_bodies_do_not_panic() {
        assert_eq!(parse_streams(r#"{"streams":[]}"#).unwrap().len(), 0);
        assert_eq!(parse_streams(r#"{}"#).unwrap().len(), 0);
        assert!(parse_streams("not json").is_err());
        assert!(parse_manifest("not json").is_err());
    }
}
