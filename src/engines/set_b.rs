//! Engine set B — ported from lectron/qbit-plugins/engines/.
//!
//! Each engine implements `crate::engines::SearchEngine`; register it in
//! `engines()` below. Use `crate::parse::{parse_size, extract_hash,
//! magnet_from_hash, clean_text, parse_count}` and `urlencoding::encode`.
//!
//! Port notes (verified against the live sites on 2026-11-11):
//! * `torrentscsv`, `torrentdownloads`, `torrentdownload` and `pirateiro` were
//!   reachable and their fixtures are trimmed real responses.
//! * `torrentproject` — only a parked ad-gateway (`.com.se`) / a re-skinned
//!   WordPress landing (`.se`) remains; fixture reconstructed from the plugin DOM.
//! * `glotorrents` — `glodls.to` no longer answers (timeouts); reconstructed.
//! * `torlock` — Cloudflare answers 403 to non-browser clients; reconstructed.
//! * `goggames` — the site announced its shutdown on its landing page; reconstructed.

use std::sync::Arc;

use once_cell::sync::Lazy;
use regex::Regex;

use crate::engines::{EngineHit, SearchEngine};
use crate::parse::{clean_text, extract_hash, magnet_from_hash, parse_count, parse_size};

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

/// `2.5k` / `1.4m` / `10,385` → number.
fn compact_count(text: &str) -> Option<u32> {
    let text = text.trim().to_ascii_lowercase();
    if text.is_empty() {
        return None;
    }
    let (number, factor) = if let Some(value) = text.strip_suffix('k') {
        (value, 1_000.0)
    } else if let Some(value) = text.strip_suffix('m') {
        (value, 1_000_000.0)
    } else {
        (text.as_str(), 1.0)
    };
    let value: f64 = number.replace(',', "").trim().parse().ok()?;
    let scaled = value * factor;
    (scaled >= 0.0 && scaled <= f64::from(u32::MAX)).then(|| scaled.round() as u32)
}

/// Absolute URL for a href found on `base`.
fn absolute(base: &str, href: &str) -> String {
    if href.starts_with("http") {
        href.to_string()
    } else if href.starts_with('/') {
        format!("{}{href}", base.trim_end_matches('/'))
    } else {
        format!("{}/{href}", base.trim_end_matches('/'))
    }
}

fn unique_hash(text: &str) -> Option<String> {
    extract_hash(text)
}

// ---------------------------------------------------------------------------
// 1. torrentscsv — JSON API (https://torrents-csv.com/service/search)
// ---------------------------------------------------------------------------

const TORRENTSCSV_BASE: &str = "https://torrents-csv.com";

struct TorrentsCsv;

impl SearchEngine for TorrentsCsv {
    fn id(&self) -> &'static str {
        "torrentscsv"
    }

    fn label(&self) -> &'static str {
        "torrents-csv"
    }

    fn base_url(&self) -> &'static str {
        TORRENTSCSV_BASE
    }

    fn search_url(&self, query: &str) -> String {
        let base = TORRENTSCSV_BASE;
        format!(
            "{base}/service/search?size=100&q={}",
            urlencoding::encode(query)
        )
    }

    fn parse(&self, body: &str) -> Vec<EngineHit> {
        let Ok(value) = serde_json::from_str::<serde_json::Value>(body) else {
            return Vec::new();
        };
        let Some(items) = value.get("torrents").and_then(|v| v.as_array()) else {
            return Vec::new();
        };
        let mut hits = Vec::new();
        for item in items {
            let Some(name) = item.get("name").and_then(|v| v.as_str()) else {
                continue;
            };
            let name = name.trim();
            if name.is_empty() {
                continue;
            }
            let info_hash = item
                .get("infohash")
                .and_then(|v| v.as_str())
                .map(|hash| hash.trim().to_ascii_lowercase())
                .filter(|hash| !hash.is_empty());
            let magnet = info_hash
                .as_deref()
                .and_then(|hash| magnet_from_hash(hash, name));
            hits.push(EngineHit {
                engine: self.id().to_string(),
                name: name.to_string(),
                magnet,
                torrent_url: None,
                size_bytes: item.get("size_bytes").and_then(|v| v.as_u64()),
                seeds: item
                    .get("seeders")
                    .and_then(|v| v.as_u64())
                    .map(|value| value.min(u64::from(u32::MAX)) as u32),
                peers: item
                    .get("leechers")
                    .and_then(|v| v.as_u64())
                    .map(|value| value.min(u64::from(u32::MAX)) as u32),
                detail_url: None,
            });
        }
        hits
    }
}

// ---------------------------------------------------------------------------
// 2. glotorrents — HTML table rows (https://glodls.to/search_results.php)
// ---------------------------------------------------------------------------

const GLOTORRENTS_BASE: &str = "https://glodls.to/";

static GLO_ROW: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"(?s)<tr\s+class="t-row">.*?</tr>"#).expect("glotorrents row regex"));

static GLO_ITEM: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r##"(?s)title="([^"]*)".*?href="([^"]*)".*?</a>.*?align="center">.*?href="(magnet:[^"]*)".*?([0-9][0-9.,]*\s*(?:TB|GB|MB|KB)).*?<font\s+color="green"><b>([0-9,]+)</b>.*?<font\s+color="#[0-9a-zA-Z]{6}"><b>([0-9,]+)</b>"##,
    )
    .expect("glotorrents item regex")
});

struct GloTorrents;

impl SearchEngine for GloTorrents {
    fn id(&self) -> &'static str {
        "glotorrents"
    }

    fn label(&self) -> &'static str {
        "GloTorrents"
    }

    fn base_url(&self) -> &'static str {
        GLOTORRENTS_BASE
    }

    fn search_url(&self, query: &str) -> String {
        let base = GLOTORRENTS_BASE;
        format!(
            "{base}search_results.php?search={}&cat=0&page=0&incldead=0&inclexternal=0",
            urlencoding::encode(query)
        )
    }

    fn parse(&self, body: &str) -> Vec<EngineHit> {
        let base = GLOTORRENTS_BASE;
        // Sites mix quote styles; attribute matching is easier on one style.
        let normalized = body.replace('\'', "\"").replace("&nbsp;", " ");
        let mut hits = Vec::new();
        for row in GLO_ROW.find_iter(&normalized) {
            let Some(captures) = GLO_ITEM.captures(row.as_str()) else {
                continue;
            };
            let name = clean_text(captures.get(1).map_or("", |m| m.as_str()));
            if name.is_empty() {
                continue;
            }
            let magnet = captures.get(3).map(|m| m.as_str().to_string());
            let Some(magnet) = magnet else { continue };
            if unique_hash(&magnet).is_none() {
                continue;
            }
            let size = captures
                .get(4)
                .and_then(|m| parse_size(m.as_str()))
                .or_else(|| {
                    captures
                        .get(4)
                        .and_then(|m| parse_size(&m.as_str().replace(",", "")))
                });
            hits.push(EngineHit {
                engine: self.id().to_string(),
                name,
                magnet: Some(magnet),
                torrent_url: None,
                size_bytes: size,
                seeds: captures.get(5).and_then(|m| parse_count(m.as_str())),
                peers: captures.get(6).and_then(|m| parse_count(m.as_str())),
                detail_url: captures
                    .get(2)
                    .map(|m| absolute(base, m.as_str()))
                    .filter(|url| !url.is_empty()),
            });
        }
        hits
    }
}

// ---------------------------------------------------------------------------
// 3. torlock — HTML articles (https://www.torlock.com)
// ---------------------------------------------------------------------------

const TORLOCK_BASE: &str = "https://www.torlock.com";

static TL_ANCHOR: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?s)<a\s+href="(/torrent/[^"]*)"([^>]*)>(.*?)</a>"#)
        .expect("torlock anchor regex")
});

static TL_CELL: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?s)<td\s+class="(td|ts|tul|tdl)"[^>]*>(.*?)</td>"#).expect("torlock cell regex")
});

struct Torlock;

impl SearchEngine for Torlock {
    fn id(&self) -> &'static str {
        "torlock"
    }

    fn label(&self) -> &'static str {
        "TorLock"
    }

    fn base_url(&self) -> &'static str {
        TORLOCK_BASE
    }

    fn search_url(&self, query: &str) -> String {
        let base = TORLOCK_BASE;
        let slug = query.trim().replace(' ', "-");
        format!(
            "{base}/all/torrents/{}.html?sort=seeds&page=1",
            urlencoding::encode(&slug)
        )
    }

    fn parse(&self, body: &str) -> Vec<EngineHit> {
        let base = TORLOCK_BASE;
        let mut hits = Vec::new();
        for chunk in body.split("<article").skip(1) {
            let article = chunk.split("</article>").next().unwrap_or(chunk);
            let Some(anchor) = TL_ANCHOR.captures(article) else {
                continue;
            };
            let href = anchor.get(1).map_or("", |m| m.as_str());
            let attrs = anchor.get(2).map_or("", |m| m.as_str());
            // The plugin skips links flagged as malicious (`rel="nofollow"`).
            if attrs.contains("nofollow") {
                continue;
            }
            let name = clean_text(anchor.get(3).map_or("", |m| m.as_str()));
            if name.is_empty() {
                continue;
            }
            let id = href.split('/').nth(2).unwrap_or_default();
            if id.is_empty() {
                continue;
            }

            let mut size_bytes = None;
            let mut seeds = None;
            let mut peers = None;
            for cell in TL_CELL.captures_iter(article) {
                let class = cell.get(1).map_or("", |m| m.as_str());
                let text = clean_text(cell.get(2).map_or("", |m| m.as_str()));
                match class {
                    "ts" => size_bytes = parse_size(&text),
                    "tul" => seeds = parse_count(&text),
                    "tdl" => peers = parse_count(&text),
                    _ => {}
                }
            }

            let torrent_url = format!("{base}/tor/{id}.torrent");
            let magnet = unique_hash(href).and_then(|hash| magnet_from_hash(&hash, &name));
            hits.push(EngineHit {
                engine: self.id().to_string(),
                name,
                magnet,
                torrent_url: Some(torrent_url),
                size_bytes,
                seeds,
                peers,
                detail_url: Some(absolute(base, href)),
            });
        }
        hits
    }
}

// ---------------------------------------------------------------------------
// 4. torrentdownloads — HTML grey_bar3 rows (https://torrentdownloads.pro)
// ---------------------------------------------------------------------------

const TORRENTDOWNLOADS_BASE: &str = "https://torrentdownloads.pro";

static TD_ROW: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?s)<div\s+class="grey_bar3[^"]*">(.*?)</div>"#)
        .expect("torrentdownloads row regex")
});
static TD_NAME: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?s)<a\s+href="(/torrent/[^"]*)"[^>]*>(.*?)</a>"#)
        .expect("torrentdownloads name regex")
});
static TD_SPAN: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?s)<span[^>]*>(.*?)</span>"#).expect("torrentdownloads span regex")
});

struct TorrentDownloads;

impl SearchEngine for TorrentDownloads {
    fn id(&self) -> &'static str {
        "torrentdownloads"
    }

    fn label(&self) -> &'static str {
        "Torrent Downloads"
    }

    fn base_url(&self) -> &'static str {
        TORRENTDOWNLOADS_BASE
    }

    fn search_url(&self, query: &str) -> String {
        let base = TORRENTDOWNLOADS_BASE;
        format!(
            "{base}/search/?new=1&s_cat=0&search={}&page=1",
            urlencoding::encode(query).replace("%20", "+")
        )
    }

    fn parse(&self, body: &str) -> Vec<EngineHit> {
        let base = TORRENTDOWNLOADS_BASE;
        let mut hits = Vec::new();
        for row in TD_ROW.captures_iter(body) {
            let row_html = row.get(1).map_or("", |m| m.as_str());
            let Some(anchor) = TD_NAME.captures(row_html) else {
                continue;
            };
            let href = anchor.get(1).map_or("", |m| m.as_str());
            let name = clean_text(anchor.get(2).map_or("", |m| m.as_str()));
            if name.is_empty() {
                continue;
            }

            let spans: Vec<String> = TD_SPAN
                .captures_iter(row_html)
                .filter_map(|capture| capture.get(1))
                .map(|matched| clean_text(matched.as_str()))
                .filter(|text| !text.is_empty())
                .collect();

            let size_bytes = spans.iter().find_map(|text| parse_size(text));
            // The plugin reads span columns as leech, seeds, size; keep the same
            // order over the spans that are plain counts (ignore the size span).
            let counts: Vec<u32> = spans
                .iter()
                .filter(|text| parse_size(text).is_none())
                .filter_map(|text| parse_count(text))
                .collect();
            let peers = counts.first().copied();
            let seeds = counts.get(1).copied().or_else(|| counts.first().copied());

            let magnet = unique_hash(href).and_then(|hash| magnet_from_hash(&hash, &name));
            hits.push(EngineHit {
                engine: self.id().to_string(),
                name,
                magnet,
                torrent_url: None,
                size_bytes,
                seeds,
                peers,
                detail_url: Some(absolute(base, href)),
            });
        }
        hits
    }
}

// ---------------------------------------------------------------------------
// 5. torrentdownload — HTML table rows (https://www.torrentdownload.info/)
// ---------------------------------------------------------------------------

const TORRENTDOWNLOAD_BASE: &str = "https://www.torrentdownload.info/";

static TD2_ROW: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?s)<tr><td[^>]*>.*?tt-name.*?</tr>"#).expect("torrentdownload row regex")
});
static TD2_ITEM: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r#"(?s)href="/([^"]+)">(.*?)</a>.*?tdnormal">([0-9][0-9.,]*\s*(?:TB|GB|MB|KB)).*?tdseed">([0-9,]+).*?tdleech">([0-9,]+)"#,
    )
    .expect("torrentdownload item regex")
});

struct TorrentDownload;

impl SearchEngine for TorrentDownload {
    fn id(&self) -> &'static str {
        "torrentdownload"
    }

    fn label(&self) -> &'static str {
        "TorrentDownload"
    }

    fn base_url(&self) -> &'static str {
        TORRENTDOWNLOAD_BASE
    }

    fn search_url(&self, query: &str) -> String {
        let base = TORRENTDOWNLOAD_BASE;
        format!("{base}search?q={}&p=1", urlencoding::encode(query))
    }

    fn parse(&self, body: &str) -> Vec<EngineHit> {
        let base = TORRENTDOWNLOAD_BASE;
        let mut hits = Vec::new();
        for row in TD2_ROW.find_iter(body) {
            let Some(captures) = TD2_ITEM.captures(row.as_str()) else {
                continue;
            };
            let path = captures.get(1).map_or("", |m| m.as_str());
            let name = clean_text(captures.get(2).map_or("", |m| m.as_str()));
            if name.is_empty() {
                continue;
            }
            let info_hash = path.split('/').next().and_then(unique_hash);
            let Some(info_hash) = info_hash else { continue };
            let magnet = magnet_from_hash(&info_hash, &name);
            hits.push(EngineHit {
                engine: self.id().to_string(),
                name,
                magnet,
                torrent_url: None,
                size_bytes: captures.get(3).and_then(|m| parse_size(m.as_str())),
                seeds: captures.get(4).and_then(|m| parse_count(m.as_str())),
                peers: captures.get(5).and_then(|m| parse_count(m.as_str())),
                detail_url: Some(absolute(base, path)),
            });
        }
        hits
    }
}

// ---------------------------------------------------------------------------
// 6. goggames — JSON API (https://gog-games.to/search)
// ---------------------------------------------------------------------------

const GOGGAMES_BASE: &str = "https://gog-games.to";

struct GogGames;

impl SearchEngine for GogGames {
    fn id(&self) -> &'static str {
        "goggames"
    }

    fn label(&self) -> &'static str {
        "GOG-Games"
    }

    fn base_url(&self) -> &'static str {
        GOGGAMES_BASE
    }

    fn search_url(&self, query: &str) -> String {
        let base = GOGGAMES_BASE;
        format!(
            "{base}/search?page=1&search={}&sort_by=lastUpdateDescending",
            urlencoding::encode(query)
        )
    }

    fn parse(&self, body: &str) -> Vec<EngineHit> {
        let base = GOGGAMES_BASE;
        let Ok(value) = serde_json::from_str::<serde_json::Value>(body) else {
            return Vec::new();
        };
        let items = value
            .as_array()
            .or_else(|| value.get("data").and_then(|v| v.as_array()));
        let Some(items) = items else {
            return Vec::new();
        };

        let mut hits = Vec::new();
        for item in items {
            let Some(title) = item.get("title").and_then(|v| v.as_str()) else {
                continue;
            };
            let name = title.trim().replace('|', "-");
            if name.is_empty() {
                continue;
            }
            let info_hash = item
                .get("infohash")
                .and_then(|v| v.as_str())
                .map(|hash| hash.trim().to_ascii_lowercase())
                .filter(|hash| !hash.is_empty());
            let slug = item
                .get("slug")
                .and_then(|v| v.as_str())
                .unwrap_or_default();
            let detail_url = (!slug.is_empty()).then(|| format!("{base}/game/{slug}"));

            // The plugin still lists GOG catalogue entries that have no torrent.
            if info_hash.is_none() {
                hits.push(EngineHit {
                    engine: self.id().to_string(),
                    name: format!("{name} - No torrent"),
                    magnet: None,
                    torrent_url: None,
                    size_bytes: None,
                    seeds: None,
                    peers: None,
                    detail_url,
                });
                continue;
            }
            let magnet = info_hash
                .as_deref()
                .and_then(|hash| magnet_from_hash(hash, &name));
            hits.push(EngineHit {
                engine: self.id().to_string(),
                name,
                magnet,
                torrent_url: None,
                size_bytes: None,
                seeds: None,
                peers: None,
                detail_url,
            });
        }
        hits
    }
}

// ---------------------------------------------------------------------------
// 7. pirateiro — HTML result rows (https://pirateiro.io/)
// ---------------------------------------------------------------------------

const PIRATEIRO_BASE: &str = "https://pirateiro.io/";

static PIR_ITEM: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?s)<a\s+href="([^"]+)"[^>]*>\s*<h6[^>]*>(.*?)</h6>\s*</a>"#)
        .expect("pirateiro item regex")
});
static PIR_BADGES: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r#"(?s)btn-seed-home[^>]*>\s*([^<]*)</span>.*?btn-leech-home[^>]*>\s*([^<]*)</span>"#,
    )
    .expect("pirateiro badge regex")
});

struct Pirateiro;

impl SearchEngine for Pirateiro {
    fn id(&self) -> &'static str {
        "pirateiro"
    }

    fn label(&self) -> &'static str {
        "Pirateiro"
    }

    fn base_url(&self) -> &'static str {
        PIRATEIRO_BASE
    }

    fn search_url(&self, query: &str) -> String {
        let base = PIRATEIRO_BASE;
        format!("{base}search?query={}&page=1", urlencoding::encode(query))
    }

    fn parse(&self, body: &str) -> Vec<EngineHit> {
        let mut hits = Vec::new();
        for item in PIR_ITEM.captures_iter(body) {
            let href = item.get(1).map_or("", |m| m.as_str());
            let name = clean_text(item.get(2).map_or("", |m| m.as_str()));
            if name.is_empty() {
                continue;
            }

            // Seed/leech badges follow the anchor (`2.5k` / `1.4k`).
            let start = item.get(0).map_or(0, |m| m.end());
            let window = body
                .get(start..body.len().min(start + 600))
                .unwrap_or_default();
            let (seeds, peers) = PIR_BADGES
                .captures(window)
                .map(|badges| {
                    (
                        badges.get(1).and_then(|m| compact_count(m.as_str())),
                        badges.get(2).and_then(|m| compact_count(m.as_str())),
                    )
                })
                .unwrap_or((None, None));

            let (magnet, detail_url) = if href.starts_with("magnet:") {
                (Some(href.to_string()), None)
            } else {
                let detail = absolute(PIRATEIRO_BASE, href);
                let magnet = unique_hash(href).and_then(|hash| magnet_from_hash(&hash, &name));
                (magnet, Some(detail))
            };

            hits.push(EngineHit {
                engine: self.id().to_string(),
                name,
                magnet,
                torrent_url: None,
                size_bytes: None,
                seeds,
                peers,
                detail_url,
            });
        }
        hits
    }
}

// ---------------------------------------------------------------------------
// 8. torrentproject — HTML result rows (https://torrentproject.com.se)
// ---------------------------------------------------------------------------

const TORRENTPROJECT_BASE: &str = "https://torrentproject.com.se";

static TP_ROW: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r#"(?s)<div(?:\s[^>]*)?>\s*<span[^>]*>\s*<a\s+href="([^"]+)"[^>]*>(.*?)</a>\s*</span>\s*<span[^>]*>\s*<a\s+href="([^"]+)"[^>]*>.*?</a>\s*</span>\s*<span[^>]*>(.*?)</span>\s*<span[^>]*>(.*?)</span>\s*<span[^>]*>(.*?)</span>\s*<span[^>]*>(.*?)</span>"#,
    )
    .expect("torrentproject row regex")
});

struct TorrentProject;

impl SearchEngine for TorrentProject {
    fn id(&self) -> &'static str {
        "torrentproject"
    }

    fn label(&self) -> &'static str {
        "TorrentProject"
    }

    fn base_url(&self) -> &'static str {
        TORRENTPROJECT_BASE
    }

    fn search_url(&self, query: &str) -> String {
        let base = TORRENTPROJECT_BASE;
        format!("{base}/browse?t={}&p=0", urlencoding::encode(query))
    }

    fn parse(&self, body: &str) -> Vec<EngineHit> {
        let base = TORRENTPROJECT_BASE;
        let Some(results_start) = body.find("similarfiles") else {
            return Vec::new();
        };
        let results = &body[results_start..];
        let mut hits = Vec::new();
        for row in TP_ROW.captures_iter(results) {
            let desc_href = row.get(1).map_or("", |m| m.as_str());
            let name = clean_text(row.get(2).map_or("", |m| m.as_str()));
            let torrent_href = row.get(3).map_or("", |m| m.as_str());
            if name.is_empty() {
                continue;
            }
            let info_hash = unique_hash(desc_href).or_else(|| unique_hash(torrent_href));
            let magnet = info_hash
                .as_deref()
                .and_then(|hash| magnet_from_hash(hash, &name));
            hits.push(EngineHit {
                engine: self.id().to_string(),
                name,
                magnet,
                torrent_url: Some(absolute(base, torrent_href)),
                size_bytes: row.get(7).and_then(|m| parse_size(m.as_str())),
                seeds: row.get(4).and_then(|m| parse_count(m.as_str())),
                peers: row.get(5).and_then(|m| parse_count(m.as_str())),
                detail_url: Some(absolute(base, desc_href)),
            });
        }
        hits
    }
}

// ---------------------------------------------------------------------------
// Registration
// ---------------------------------------------------------------------------

/// Engines belonging to this set.
pub fn engines() -> Vec<Arc<dyn SearchEngine>> {
    vec![
        Arc::new(TorrentProject),
        Arc::new(TorrentsCsv),
        Arc::new(GloTorrents),
        Arc::new(Torlock),
        Arc::new(TorrentDownloads),
        Arc::new(TorrentDownload),
        Arc::new(GogGames),
        Arc::new(Pirateiro),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── Real fixtures (trimmed from live responses, 2026-11-11) ────────────

    /// Real `torrents-csv.com/service/search?q=matrix` response (first 3 rows).
    const TORRENTSCSV_FIXTURE: &str = r#"{"torrents":[
        {"infohash":"717bfcabe151f1e26572fac113a41f2e7365aafe","name":"KMS Matrix v7.0 (Activate Windows & Office) lifetime 2026 (New)","size_bytes":28548810,"created_unix":1790830045,"seeders":45719,"leechers":30468},
        {"infohash":"d7a46713eaee18c746b3254b7d1492a50fd9d6ce","name":"The Matrix (1999) 1080p BrRip x264 - 1.85GB - YIFY","size_bytes":1992277407,"created_unix":1339543961,"seeders":1023,"leechers":191}
    ]}"#;

    /// Real `torrentdownloads.pro/search/?...search=matrix` rows (trimmed).
    const TORRENTDOWNLOADS_FIXTURE: &str = r#"<div class="grey_bar3 back_none"><p><img style="display: block" src="/templates/new/images/movie_icon.jpg" alt=""><a href="/torrent/227117/The-Matrix-Trilogy-1080p" title="View torrent info : The Matrix Trilogy 1080p">The Matrix Trilogy 1080p</a></p><span class="provider"><a href="/">Bittorrent</a></span><span class="health"><img src="/templates/new/images/health_img2.jpg" alt=""></span><span>75</span><span>756</span><span>23.23&nbsp;GB</span><a class="cloud" rel="nofollow" href="/torrent/The-Matrix#disqus_thread">0</a></div>
    <div class="grey_bar3 back_none"><p><img src="/templates/new/images/movie_icon.jpg" alt=""><a href="/torrent/227118/The-Matrix-1999-1080p" title="View torrent info">The Matrix 1999 1080p</a></p><span class="provider"><a href="/">uTorrent</a></span><span class="health"><img src="/health_img2.jpg" alt=""></span><span>12</span><span>340</span><span>8.5&nbsp;GB</span></div>"#;

    /// Real `www.torrentdownload.info/search?q=matrix&p=1` rows (trimmed).
    const TORRENTDOWNLOAD_FIXTURE: &str = r#"<table class="table2" cellspacing="0">
    <tr><td class="tdleft"><div class="tt-name"><a href="/7F611158A06150769A724E138E1CDDB6EC0C264F/KMS-Matrix-v70-+Activate-Windows-amp-Office+-lifetime-2025-+VIPS+">KMS <span class="na">Matrix</span> v70 (Activate Windows) lifetime 2025 (VIPS)</a> <span class="smallish"> &raquo; Other</span></div><div class="tt-options"></div></td><td class="tdnormal">1 Year+</td><td class="tdnormal">27.23 MB</td><td class="tdseed">10,385</td><td class="tdleech">6,926</td></tr>
    <tr><td class="tdleft"><div class="tt-name"><a href="/E7C2ABFA256C644EFB16D425ED10E45DA1B3A77A/KMS-Matrix-62-+Activates-Office-and-Windows-OS+">KMS <span class="na">Matrix</span> 62 (Activates Office and Windows OS)</a></div><div class="tt-options"></div></td><td class="tdnormal">1 Year+</td><td class="tdnormal">13.03 MB</td><td class="tdseed">5,088</td><td class="tdleech">3,382</td></tr>
    </table>"#;

    /// Real `pirateiro.io/search?query=matrix` rows (trimmed).
    const PIRATEIRO_FIXTURE: &str = r#"<table class="table table-sm">
    <tr class="odd"><td>Movies</td>
    <td ><a href="https://pirateiro.io/torrent/19450"><h6 class="pt-title">The.Matrix.Resurrections.2021.HDRip.XviD.AC3-EVO</h6></a></td>
    <td class="titletd"> <div class="badge-div">
    <span class="badge btn-seed-home badge-pill">2.5k</span>
    <span class="badge btn-leech-home badge-pill">1.4k</span>
    </div></td></tr>
    <tr class="odd"><td>Movies</td>
    <td ><a href="https://pirateiro.io/torrent/335951"><h6 class="pt-title">The.Matrix.Resurrections.2021.1080p.BluRay.DDP5.1.x265.10bit-GalaxyRG265</h6></a></td>
    <td class="titletd"> <div class="badge-div">
    <span class="badge btn-seed-home badge-pill">980</span>
    <span class="badge btn-leech-home badge-pill">120</span>
    </div></td></tr>
    </table>"#;

    // ── Reconstructed fixtures (site dead/blocked; markup from the plugin) ─

    const TORRENTPROJECT_FIXTURE: &str = r#"<div id="similarfiles">
    <div class="gac_bb"></div>
    <div><span><a href="/0E8A6C47AF1FF1D2EDAE5052D547A94CCA7C24E9/Some-Movie-2024-torrent.html">Some.Movie.2024.1080p.WEB-DL.x264</a></span><span><a href="/0E8A6C47AF1FF1D2EDAE5052D547A94CCA7C24E9/Some-Movie-2024-torrent.html">torrent</a></span><span>45</span><span>7</span><span>2025-01-01 10:00:00</span><span>1.4 GB</span></div>
    <div><span><a href="/1111111111111111111111111111111111111111/Other-Movie-torrent.html">Other.Movie.2023.720p</a></span><span><a href="/1111111111111111111111111111111111111111/Other-Movie-torrent.html">torrent</a></span><span>3</span><span>1</span><span>2025-01-02 10:00:00</span><span>800 MB</span></div>
    </div>"#;

    const GLOTORRENTS_FIXTURE: &str = r#"
    <table><tr class='t-row'> <td class='ttable_col1'><a title="Glo.Movie.2024.1080p.WEB-DL" href="/torrent/1234/Glo-Movie-2024"><span>Glo.Movie.2024.1080p.WEB-DL</span></a></td><td align='center'><a href="magnet:?xt=urn:btih:AABBCCDDEEFF00112233445566778899AABBCCDD&amp;dn=Glo"><img src="/images/magnet.gif"/></a></td><td>1.4&nbsp;GB</td><td><font color='green'><b>1,234</b></font></td><td><font color='#aabbcc'><b>56</b></font></td></tr></table>"#;

    const TORLOCK_FIXTURE: &str = r#"
    <article><table><tr><td><h4><a href="/torrent/123456/some-movie-2024">Some.Movie.2024.1080p.WEB-DL</a></h4></td></tr>
    <tr><td class="td">01/02/2025</td><td class="ts">1.4 GB</td><td class="tul">1,234</td><td class="tdl">56</td></tr></table></article>
    <article><table><tr><td><h4><a href="/torrent/999999/bad-link" rel="nofollow">Bad.Link.2024</a></h4></td></tr>
    <tr><td class="td">01/02/2025</td><td class="ts">700 MB</td><td class="tul">2</td><td class="tdl">1</td></tr></table></article>"#;

    const GOGGAMES_FIXTURE: &str = r#"{"data":[
        {"title":"Yakuza Kiwami 2 | Repack","infohash":"AABBCCDDEEFF00112233445566778899AABBCCDD","slug":"yakuza-kiwami-2","torrent_date":"2025-01-02T03:04:05.000000Z"},
        {"title":"Catalogue Only Game","infohash":null,"slug":"catalogue-only-game"}
    ]}"#;

    fn first(engine: &dyn SearchEngine, body: &str) -> EngineHit {
        let hits = engine.parse(body);
        assert!(!hits.is_empty(), "{} produced no hits", engine.id());
        hits.into_iter().next().expect("hit")
    }

    #[test]
    fn registry_lists_the_eight_port_engines() {
        let engines = engines();
        assert_eq!(engines.len(), 8);
        let mut ids: Vec<&str> = engines.iter().map(|engine| engine.id()).collect();
        ids.sort_unstable();
        assert_eq!(
            ids,
            vec![
                "glotorrents",
                "goggames",
                "pirateiro",
                "torlock",
                "torrentdownload",
                "torrentdownloads",
                "torrentproject",
                "torrentscsv",
            ]
        );
        let mut unique = ids.clone();
        unique.dedup();
        assert_eq!(unique.len(), ids.len());
    }

    #[test]
    fn torrentscsv_parses_real_json() {
        let engine = TorrentsCsv;
        assert!(engine.search_url("the matrix").contains("q=the%20matrix"));
        let hit = first(&engine, TORRENTSCSV_FIXTURE);
        assert_eq!(hit.engine, "torrentscsv");
        assert!(hit.name.contains("Matrix"));
        assert_eq!(hit.size_bytes, Some(28_548_810));
        assert_eq!(hit.seeds, Some(45_719));
        assert_eq!(hit.peers, Some(30_468));
        let magnet = hit.magnet.expect("magnet");
        assert!(magnet.contains("btih:717bfcabe151f1e26572fac113a41f2e7365aafe"));
    }

    #[test]
    fn glotorrents_parses_rows() {
        let engine = GloTorrents;
        assert!(engine.search_url("a b").contains("search=a%20b"));
        let hit = first(&engine, GLOTORRENTS_FIXTURE);
        assert_eq!(hit.engine, "glotorrents");
        assert_eq!(hit.name, "Glo.Movie.2024.1080p.WEB-DL");
        assert_eq!(hit.size_bytes, Some(1_503_238_554));
        assert_eq!(hit.seeds, Some(1234));
        assert_eq!(hit.peers, Some(56));
        assert!(
            hit.magnet.as_deref().is_some_and(|magnet| magnet
                .to_ascii_lowercase()
                .contains("btih:aabbccddeeff00112233445566778899aabbccdd")),
            "magnet is taken from the row"
        );
    }

    #[test]
    fn torlock_parses_articles_and_skips_nofollow() {
        let engine = Torlock;
        assert!(engine.search_url("a b").contains("/all/torrents/a-b.html"));
        let hits = engine.parse(TORLOCK_FIXTURE);
        assert_eq!(hits.len(), 1, "rel=nofollow articles are dropped");
        let hit = &hits[0];
        assert_eq!(hit.name, "Some.Movie.2024.1080p.WEB-DL");
        assert_eq!(hit.size_bytes, Some(1_503_238_554));
        assert_eq!(hit.seeds, Some(1234));
        assert_eq!(hit.peers, Some(56));
        assert_eq!(
            hit.torrent_url.as_deref(),
            Some("https://www.torlock.com/tor/123456.torrent")
        );
        assert_eq!(
            hit.detail_url.as_deref(),
            Some("https://www.torlock.com/torrent/123456/some-movie-2024")
        );
    }

    #[test]
    fn torrentdownloads_parses_real_rows() {
        let engine = TorrentDownloads;
        assert!(engine.search_url("a b").contains("search=a+b"));
        let hits = engine.parse(TORRENTDOWNLOADS_FIXTURE);
        assert_eq!(hits.len(), 2);
        let hit = &hits[0];
        assert_eq!(hit.name, "The Matrix Trilogy 1080p");
        assert_eq!(hit.size_bytes, parse_size("23.23 GB"));
        assert_eq!(hit.seeds, Some(756));
        assert_eq!(hit.peers, Some(75));
        assert_eq!(
            hit.detail_url.as_deref(),
            Some("https://torrentdownloads.pro/torrent/227117/The-Matrix-Trilogy-1080p")
        );
    }

    #[test]
    fn torrentdownload_parses_real_rows() {
        let engine = TorrentDownload;
        assert!(engine.search_url("matrix").contains("search?q=matrix"));
        let hits = engine.parse(TORRENTDOWNLOAD_FIXTURE);
        assert_eq!(hits.len(), 2);
        let hit = &hits[0];
        assert!(hit.name.contains("KMS"));
        assert_eq!(hit.size_bytes, parse_size("27.23 MB"));
        assert_eq!(hit.seeds, Some(10_385));
        assert_eq!(hit.peers, Some(6_926));
        let magnet = hit.magnet.clone().expect("magnet");
        assert!(magnet.starts_with("magnet:?xt=urn:btih:7f611158a06150769a724e138e1cddb6ec0c264f"));
        assert!(magnet.contains("dn=KMS%20Matrix"));
    }

    #[test]
    fn goggames_parses_reconstructed_json() {
        let engine = GogGames;
        assert!(
            engine
                .search_url("yakuza")
                .contains("search?page=1&search=yakuza")
        );
        let hits = engine.parse(GOGGAMES_FIXTURE);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].name, "Yakuza Kiwami 2 - Repack");
        assert!(hits[0].magnet.is_some(), "infohash becomes a magnet");
        assert_eq!(
            hits[0].detail_url.as_deref(),
            Some("https://gog-games.to/game/yakuza-kiwami-2")
        );
        assert_eq!(hits[1].magnet, None);
        assert!(hits[1].name.ends_with("- No torrent"));
    }

    #[test]
    fn pirateiro_parses_real_rows() {
        let engine = Pirateiro;
        assert!(engine.search_url("a b").contains("query=a%20b"));
        let hits = engine.parse(PIRATEIRO_FIXTURE);
        assert_eq!(hits.len(), 2);
        assert!(
            hits[0]
                .name
                .starts_with("The.Matrix.Resurrections.2021.HDRip")
        );
        assert_eq!(hits[0].seeds, Some(2500), "2.5k compact count");
        assert_eq!(hits[0].peers, Some(1400));
        assert_eq!(
            hits[0].detail_url.as_deref(),
            Some("https://pirateiro.io/torrent/19450")
        );
        assert_eq!(hits[1].seeds, Some(980));
    }

    #[test]
    fn torrentproject_parses_rows_and_hashes() {
        let engine = TorrentProject;
        assert!(engine.search_url("a b").contains("/browse?t=a%20b&p=0"));
        let hits = engine.parse(TORRENTPROJECT_FIXTURE);
        assert_eq!(hits.len(), 2);
        let hit = &hits[0];
        assert_eq!(hit.name, "Some.Movie.2024.1080p.WEB-DL.x264");
        assert_eq!(hit.size_bytes, Some(1_503_238_554));
        assert_eq!(hit.seeds, Some(45));
        assert_eq!(hit.peers, Some(7));
        assert!(
            hit.magnet
                .as_deref()
                .is_some_and(|magnet| magnet.contains("0e8a6c47af1ff1d2edae5052d547a94cca7c24e9")),
            "hash is taken from the detail href"
        );
    }

    #[test]
    fn malformed_bodies_never_panic() {
        let engines = engines();
        let bodies = [
            "",
            "<html></html>",
            "not json",
            "{\"torrents\":null}",
            "<div></div>",
        ];
        for engine in &engines {
            for body in bodies {
                let _ = engine.parse(body);
            }
        }
    }

    #[tokio::test]
    #[ignore = "network: hits the live tracker sites"]
    async fn live_search_does_not_panic() {
        let client = crate::http::build_client().expect("http client");
        for engine in engines() {
            let url = engine.search_url("matrix");
            let body = match client.get(&url).send().await {
                Ok(response) if response.status().is_success() => {
                    response.text().await.unwrap_or_default()
                }
                _ => continue,
            };
            let hits = engine.parse(&body);
            eprintln!("{}: {} hits", engine.id(), hits.len());
        }
    }
}
