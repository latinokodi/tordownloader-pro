//! Torrentio — the Stremio addon that aggregates public trackers.
//!
//! The app is **debrid-only**: this client never joins a swarm. It turns an IMDb
//! id into releases, and each release's info hash is handed to TorBox /
//! Real-Debrid, which downloads on its own cloud.
//!
//! Protocol (Stremio addon):
//! * `GET {base}/{config}/stream/movie/{imdbId}.json`
//! * `GET {base}/{config}/stream/series/{imdbId}:{season}:{episode}.json`
//! * `{config}` is an optional path prefix (`providers=cinecalidad`); it is
//!   omitted entirely when empty so the URL never grows a double slash.
//!
//! Real payload shape (observed, 500 streams for one movie):
//! ```json
//! {"name":"Torrentio\n4k DV | HDR",
//!  "title":"Release.2024.2160p…-FLUX\n👤 448 💾 7.62 GB ⚙️ ThePirateBay\n🇬🇧 / 🇪🇸 …",
//!  "infoHash":"d748…","fileIdx":0,
//!  "behaviorHints":{"filename":"Release…-FLUX.mkv","bingeGroup":"torrentio|4k|…"}}
//! ```
//! Seeder count and size only exist inside the human-readable `title` text
//! (`👤 N`, `💾 X GB`); `behaviorHints.videoSize` is usually absent, so both are
//! parsed defensively and left `None` when the addon omits them.

use std::time::Duration;

use once_cell::sync::Lazy;
use regex::Regex;
use serde::Serialize;

use crate::engines::{magnet_from_hash, parse_size};
use crate::error::{AppError, Result};
use crate::layout::MediaKind;

/// Public Torrentio instance this build talks to by default.
pub const DEFAULT_BASE: &str = "https://torrentio.strem.fun";

/// Metadata-call deadline (Torrentio is slow on a cold cache).
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

/// `👤 448` — seeders, sometimes written `👤 1,234`.
static SEEDERS_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"👤\s*([0-9][0-9.,\s]*)").expect("seeders regex"));

/// `💾 7.62 GB` — size token inside the title text.
static SIZE_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"💾\s*([0-9]+(?:[.,][0-9]+)?\s*[KMGTP]i?B)").expect("size regex"));

/// One release offered by Torrentio.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TorrentioStream {
    /// Release name (the file name when the addon supplied one).
    pub title: String,
    /// Addon/provider label, e.g. `Torrentio · 4k DV | HDR`.
    pub name: String,
    /// Raw title text with the seeder/size/provider hints.
    pub description: Option<String>,
    /// Info hash, lowercase hex — the value the debrid service needs.
    pub info_hash: Option<String>,
    /// File index inside the torrent.
    pub file_idx: Option<u32>,
    /// Size in bytes when parseable.
    pub size: Option<u64>,
    /// Seeders when the addon reported them.
    pub seeders: Option<u32>,
}

impl TorrentioStream {
    /// `magnet:` URI for this release, when an info hash is known.
    pub fn magnet(&self) -> Option<String> {
        let hash = self.info_hash.as_deref()?;
        magnet_from_hash(hash, &self.title)
    }
}

/// Torrentio addon client.
pub struct TorrentioClient {
    client: reqwest::Client,
    base: String,
    config: String,
}

impl TorrentioClient {
    /// Client for an explicit instance and optional config path prefix.
    pub fn new(
        client: reqwest::Client,
        base: impl Into<String>,
        config: impl Into<String>,
    ) -> Self {
        Self {
            client,
            base: base.into(),
            config: config.into(),
        }
    }

    /// Client bound to the public instance, with no config prefix.
    pub fn production(client: reqwest::Client) -> Self {
        Self::new(client, DEFAULT_BASE, "")
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    pub fn config(&self) -> &str {
        &self.config
    }

    /// Stream endpoint for this client's base + config.
    pub fn stream_url(
        &self,
        kind: MediaKind,
        imdb_id: &str,
        season: Option<u32>,
        episode: Option<u32>,
    ) -> Result<String> {
        stream_url(&self.base, &self.config, kind, imdb_id, season, episode)
    }

    /// Fetch the releases for one movie/episode.
    pub async fn streams(
        &self,
        kind: MediaKind,
        imdb_id: &str,
        season: Option<u32>,
        episode: Option<u32>,
    ) -> Result<Vec<TorrentioStream>> {
        let url = self.stream_url(kind, imdb_id, season, episode)?;
        let response = self
            .client
            .get(&url)
            .timeout(REQUEST_TIMEOUT)
            .send()
            .await?;
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(crate::http::api_error("torrentio", status.as_u16(), &body));
        }
        parse_streams(&body)
    }
}

/// Build `{base}/{config}/stream/{movie|series}/{id}.json`.
///
/// The config segment is omitted when empty, and leading/trailing slashes on
/// both parts are normalised so the result never contains `//` after the host.
pub fn stream_url(
    base: &str,
    config: &str,
    kind: MediaKind,
    imdb_id: &str,
    season: Option<u32>,
    episode: Option<u32>,
) -> Result<String> {
    let imdb_id = imdb_id.trim();
    if !is_imdb_id(imdb_id) {
        return Err(AppError::Validation(format!(
            "id de IMDb inválido: «{imdb_id}»"
        )));
    }

    let (resource, media_id) = match kind {
        MediaKind::Movie => ("movie", imdb_id.to_string()),
        MediaKind::Series => match (season, episode) {
            (Some(season), Some(episode)) => ("series", format!("{imdb_id}:{season}:{episode}")),
            // Torrentio answers `/stream/series/{id}.json` with every release of
            // the show; rejecting that shape silently dropped the whole source
            // for plain title searches (the Buscar box sends no season/episode).
            _ => ("series", imdb_id.to_string()),
        },
    };

    let base = base.trim().trim_end_matches('/');
    if base.is_empty() {
        return Err(AppError::Validation(
            "falta la URL base de Torrentio".to_string(),
        ));
    }
    let config = config.trim().trim_matches('/');
    let prefix = if config.is_empty() {
        String::new()
    } else {
        format!("/{config}")
    };

    Ok(format!("{base}{prefix}/stream/{resource}/{media_id}.json"))
}

/// Parse a Torrentio stream response body. Never panics.
///
/// Entries without an info hash are kept (the addon can offer direct links);
/// `magnet()` simply returns `None` for them. Sorted biggest release first.
pub fn parse_streams(body: &str) -> Result<Vec<TorrentioStream>> {
    let value: serde_json::Value = serde_json::from_str(body)?;
    let entries = value.get("streams").and_then(|v| v.as_array());
    let mut streams: Vec<TorrentioStream> =
        Vec::with_capacity(entries.map_or(0, |items| items.len()));

    for entry in entries.into_iter().flatten() {
        let hints = entry.get("behaviorHints");
        let raw_title = entry
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .trim();

        let info_hash = entry
            .get("infoHash")
            .and_then(|v| v.as_str())
            .map(|hash| hash.trim().to_ascii_lowercase())
            .filter(|hash| !hash.is_empty());

        let filename = hints
            .and_then(|h| h.get("filename"))
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|name| !name.is_empty());

        let (size_from_title, seeders) = parse_stats(raw_title);
        let size = hints
            .and_then(|h| h.get("videoSize"))
            .and_then(|v| v.as_u64())
            .or(size_from_title);

        let title = filename
            .map(str::to_string)
            .or_else(|| first_line(raw_title))
            .or_else(|| info_hash.clone())
            .unwrap_or_else(|| "Release de Torrentio".to_string());

        streams.push(TorrentioStream {
            title,
            name: clean_label(entry.get("name").and_then(|v| v.as_str())),
            description: if raw_title.is_empty() {
                None
            } else {
                Some(raw_title.to_string())
            },
            info_hash,
            file_idx: entry
                .get("fileIdx")
                .and_then(|v| v.as_u64())
                .map(|index| index as u32),
            size,
            seeders,
        });
    }

    // Biggest first: the user is picking a release to download, not browsing.
    streams.sort_by(|a, b| b.size.unwrap_or(0).cmp(&a.size.unwrap_or(0)));
    Ok(streams)
}

/// `👤 N` seeders and `💾 size` from a Torrentio title line.
fn parse_stats(title: &str) -> (Option<u64>, Option<u32>) {
    let size = SIZE_RE
        .captures(title)
        .and_then(|captures| captures.get(1))
        .and_then(|matched| parse_size(matched.as_str()));

    let seeders = SEEDERS_RE.captures(title).and_then(|captures| {
        let digits: String = captures
            .get(1)?
            .as_str()
            .chars()
            .filter(|character| character.is_ascii_digit())
            .collect();
        digits.parse::<u32>().ok()
    });

    (size, seeders)
}

/// Addon label on one line (`Torrentio\n4k DV | HDR` → `Torrentio · 4k DV | HDR`).
fn clean_label(raw: Option<&str>) -> String {
    raw.map(str::trim)
        .filter(|label| !label.is_empty())
        .map(|label| {
            label
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
                .collect::<Vec<_>>()
                .join(" · ")
        })
        .unwrap_or_else(|| "Torrentio".to_string())
}

fn first_line(text: &str) -> Option<String> {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(str::to_string)
}

/// `tt` followed by 5–10 digits (same validation the Electron IPC used).
fn is_imdb_id(value: &str) -> bool {
    value.strip_prefix("tt").is_some_and(|digits| {
        (5..=10).contains(&digits.len()) && digits.bytes().all(|byte| byte.is_ascii_digit())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Trimmed from a live `stream/movie/tt11198330.json` (500 streams): two real
    /// entries, language-flag line shortened. Values are exactly as served.
    const MOVIE_FIXTURE: &str = r#"{
        "streams": [
            {
                "name": "Torrentio\n4k DV | HDR",
                "title": "House.of.the.Dragon.S03E08.2160p.HMAX.WEB-DL.DDP5.1.Atmos.DV.HDR.H.265-FLUX\n👤 448 💾 7.62 GB ⚙️ ThePirateBay\n🇬🇧 / 🇪🇸",
                "infoHash": "d748941de3e71b881623695f9f5d09ffbe97dbb1",
                "fileIdx": 0,
                "behaviorHints": {
                    "bingeGroup": "torrentio|4k|DV|HDR|FLUX",
                    "filename": "House.of.the.Dragon.S03E08.2160p.HMAX.WEB-DL.DDP5.1.Atmos.DV.HDR.H.265-FLUX.mkv"
                }
            },
            {
                "name": "Torrentio\n4k DV | HDR",
                "title": "House.of.the.Dragon.S03E06.2160p.HMAX.WEB-DL.DDP5.1.Atmos.DV.HDR.H.265-FLUX\n👤 378 💾 7.61 GB ⚙️ ThePirateBay",
                "infoHash": "141c6c3b4b0076f7e49b72b7dc6953ed3278455f",
                "fileIdx": 0,
                "behaviorHints": {
                    "bingeGroup": "torrentio|4k|DV|HDR|FLUX",
                    "filename": "House.of.the.Dragon.S03E06.2160p.HMAX.WEB-DL.DDP5.1.Atmos.DV.HDR.H.265-FLUX.mkv"
                }
            }
        ]
    }"#;

    /// Trimmed from a live `stream/series/tt11198330:1:1.json` (103 streams).
    const SERIES_FIXTURE: &str = r#"{
        "streams": [
            {
                "name": "Torrentio\n4320p HDR",
                "title": "House of the Dragon - S01 Complete - 8K HDR Ai Upscale 7.1 Atmos MultiSub -Mesc\nHouse of the Dragon - S01E01 - The Heirs of the Dragon - 4320p HDR Ai Upscale -Mesc.mkv\n👤 5 💾 14.73 GB ⚙️ ThePirateBay\nMulti Subs",
                "infoHash": "f80a0867bca38b799656a6a0955c513fcdd872f9",
                "fileIdx": 2,
                "behaviorHints": {
                    "bingeGroup": "torrentio|f80a0867bca38b799656a6a0955c513fcdd872f9",
                    "filename": "House of the Dragon - S01E01 - The Heirs of the Dragon - 4320p HDR Ai Upscale -Mesc.mkv"
                }
            }
        ]
    }"#;

    #[test]
    fn builds_urls_with_and_without_a_config_prefix() {
        let plain = stream_url(DEFAULT_BASE, "", MediaKind::Movie, "tt11198330", None, None)
            .expect("movie url");
        assert_eq!(
            plain,
            "https://torrentio.strem.fun/stream/movie/tt11198330.json"
        );
        assert!(!plain.contains("//stream"), "no double slash in the path");

        let configured = stream_url(
            DEFAULT_BASE,
            "providers=cinecalidad",
            MediaKind::Movie,
            "tt11198330",
            None,
            None,
        )
        .expect("configured url");
        assert_eq!(
            configured,
            "https://torrentio.strem.fun/providers=cinecalidad/stream/movie/tt11198330.json"
        );

        // A trailing base slash and a slash-wrapped config collapse cleanly.
        let series = stream_url(
            "https://torrentio.strem.fun/",
            "/providers=cinecalidad/",
            MediaKind::Series,
            "tt11198330",
            Some(2),
            Some(5),
        )
        .expect("series url");
        assert_eq!(
            series,
            "https://torrentio.strem.fun/providers=cinecalidad/stream/series/tt11198330:2:5.json"
        );
    }

    #[test]
    fn client_defaults_to_the_public_instance() {
        let client = TorrentioClient::production(reqwest::Client::new());
        assert_eq!(client.base(), DEFAULT_BASE);
        assert_eq!(client.config(), "");
        assert_eq!(
            client
                .stream_url(MediaKind::Movie, "tt11198330", None, None)
                .expect("url"),
            "https://torrentio.strem.fun/stream/movie/tt11198330.json"
        );

        let custom = TorrentioClient::new(
            reqwest::Client::new(),
            "https://example.test/",
            "providers=cinecalidad",
        );
        assert_eq!(
            custom
                .stream_url(MediaKind::Series, "tt11198330", Some(1), Some(1))
                .expect("url"),
            "https://example.test/providers=cinecalidad/stream/series/tt11198330:1:1.json"
        );
    }

    #[test]
    fn rejects_bad_ids_and_incomplete_series() {
        let bad_id = stream_url(
            DEFAULT_BASE,
            "",
            MediaKind::Movie,
            "house-of-dragon",
            None,
            None,
        );
        assert!(matches!(bad_id, Err(AppError::Validation(_))));

        let short_id = stream_url(DEFAULT_BASE, "", MediaKind::Movie, "tt12", None, None);
        assert!(matches!(short_id, Err(AppError::Validation(_))));

        // Incomplete episode context is NOT an error: Torrentio answers the
        // whole show, which is what a title-only search relies on.
        let no_episode = stream_url(
            DEFAULT_BASE,
            "",
            MediaKind::Series,
            "tt11198330",
            Some(1),
            None,
        );
        assert_eq!(
            no_episode.expect("series without episode"),
            "https://torrentio.strem.fun/stream/series/tt11198330.json"
        );
    }

    #[test]
    fn parses_a_real_movie_response() {
        let streams = parse_streams(MOVIE_FIXTURE).expect("movie streams");
        assert_eq!(streams.len(), 2);

        let best = &streams[0];
        assert_eq!(
            best.title,
            "House.of.the.Dragon.S03E08.2160p.HMAX.WEB-DL.DDP5.1.Atmos.DV.HDR.H.265-FLUX.mkv",
            "behaviorHints.filename wins over the raw title text"
        );
        assert_eq!(
            best.info_hash.as_deref(),
            Some("d748941de3e71b881623695f9f5d09ffbe97dbb1")
        );
        assert_eq!(best.file_idx, Some(0));
        assert_eq!(best.size, Some(8_181_912_699), "7.62 GB from 💾");
        assert_eq!(best.seeders, Some(448), "448 from 👤");
        assert_eq!(best.name, "Torrentio · 4k DV | HDR");
        assert!(
            best.description
                .as_deref()
                .is_some_and(|text| text.contains("⚙️ ThePirateBay")),
            "the raw hint text is kept for the UI"
        );
        assert!(
            best.size.unwrap() > streams[1].size.unwrap(),
            "sorted by size desc"
        );

        let magnet = best.magnet().expect("magnet");
        assert!(magnet.starts_with("magnet:?xt=urn:btih:d748941de3e71b881623695f9f5d09ffbe97dbb1"));
        assert!(magnet.contains("&dn=House.of.the.Dragon.S03E08"));
    }

    #[test]
    fn parses_a_real_series_response() {
        let streams = parse_streams(SERIES_FIXTURE).expect("series streams");
        assert_eq!(streams.len(), 1);

        let release = &streams[0];
        assert_eq!(
            release.title,
            "House of the Dragon - S01E01 - The Heirs of the Dragon - 4320p HDR Ai Upscale -Mesc.mkv"
        );
        assert_eq!(release.file_idx, Some(2));
        assert_eq!(release.size, Some(15_816_217_068), "14.73 GB from 💾");
        assert_eq!(release.seeders, Some(5));
        assert_eq!(release.name, "Torrentio · 4320p HDR");
    }

    #[test]
    fn tolerates_missing_stats_and_hashes() {
        let body = r#"{
            "streams": [
                {"name": "Torrentio", "title": "Only a name"},
                {"name": "Torrentio", "infoHash": "D748941DE3E71B881623695F9F5D09FFBE97DBB1"},
                {"title": "", "infoHash": null, "fileIdx": null}
            ]
        }"#;
        let streams = parse_streams(body).expect("streams");
        assert_eq!(streams.len(), 3);
        assert_eq!(
            streams.iter().filter(|s| s.info_hash.is_some()).count(),
            1,
            "hash is lowercased and missing hashes stay None"
        );
        assert!(
            streams
                .iter()
                .any(|s| s.size.is_none() && s.seeders.is_none()),
            "absent stats are None, never a panic"
        );
        assert!(
            streams
                .iter()
                .all(|s| s.magnet().is_none() || s.info_hash.is_some())
        );
    }

    #[test]
    fn empty_and_malformed_bodies_do_not_panic() {
        assert_eq!(parse_streams(r#"{"streams":[]}"#).unwrap().len(), 0);
        assert_eq!(parse_streams(r#"{}"#).unwrap().len(), 0);
        assert_eq!(
            parse_streams(r#"{"streams":"not-an-array"}"#)
                .unwrap()
                .len(),
            0
        );
        assert!(parse_streams("not json").is_err());
    }

    #[tokio::test]
    #[ignore = "network: hits the public Torrentio instance"]
    async fn fetches_live_streams() {
        let http = crate::http::build_client().expect("http client");
        let client = TorrentioClient::production(http);

        let movie = client
            .streams(MediaKind::Movie, "tt11198330", None, None)
            .await
            .expect("movie streams");
        assert!(!movie.is_empty(), "live instance returns movie releases");
        assert!(movie.iter().any(|stream| stream.info_hash.is_some()));
        assert!(movie.iter().any(|stream| stream.size.is_some()));

        let series = client
            .streams(MediaKind::Series, "tt11198330", Some(1), Some(1))
            .await
            .expect("series streams");
        assert!(!series.is_empty(), "live instance returns episode releases");
    }
}
