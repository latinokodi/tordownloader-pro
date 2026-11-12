//! Engine set A — ported from `electron/qbit-plugins/engines/`.
//!
//! Each engine implements `crate::engines::SearchEngine`; register it in
//! `engines()` below. Use `crate::parse::{parse_size, extract_hash,
//! magnet_from_hash, clean_text, parse_count}` and `urlencoding::encode`.

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::Value;

use crate::engines::{EngineHit, SearchEngine};
use crate::parse::{
    clean_text, decode_entities, extract_hash, magnet_from_hash, parse_count, parse_size,
};

/// Engines belonging to this set, in display order.
pub fn engines() -> Vec<Arc<dyn SearchEngine>> {
    vec![
        Arc::new(X1337),
        Arc::new(PirateBay),
        Arc::new(NyaaSi),
        Arc::new(Eztv),
        Arc::new(LimeTorrents),
        Arc::new(Snowfl),
        Arc::new(SolidTorrents),
        Arc::new(BitSearch),
    ]
}

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

static ANCHOR_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"(?is)<a\b[^>]*>"#).expect("anchor regex"));
static HREF_ATTR_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"(?is)\bhref\s*=\s*"([^"]*)""#).expect("href attribute regex"));
static CLASS_ATTR_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"(?is)\bclass\s*=\s*"([^"]*)""#).expect("class attribute regex"));
static TITLE_ATTR_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"(?is)\btitle\s*=\s*"([^"]*)""#).expect("title attribute regex"));
static SIZE_TOKEN_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)(\d+(?:[.,]\d+)?\s*(?:b|bytes|[kmgt]i?b))\b").expect("size token regex")
});

/// Read and decode one named attribute out of a single open tag (`<a …>`).
fn attr(tag: &str, regex: &Regex) -> Option<String> {
    regex.captures(tag).map(|captures| {
        let value = captures
            .get(1)
            .map(|inner| inner.as_str())
            .unwrap_or_default();
        decode_entities(value)
    })
}

/// Make a site-relative `href` absolute against the engine base URL.
fn absolute(base: &str, href: &str) -> String {
    if href.starts_with("http://") || href.starts_with("https://") {
        return href.to_string();
    }
    let path = href.trim_start_matches('/');
    format!("{}/{path}", base.trim_end_matches('/'))
}

/// Normalise a magnet URI or bare info hash into a canonical magnet URI.
fn magnet(hash_text: &str, name: &str) -> Option<String> {
    extract_hash(hash_text).and_then(|hash| magnet_from_hash(&hash, name))
}

/// Decode the HTML entities used inside magnet/`href` attributes.
fn decode_attr_entities(value: &str) -> String {
    decode_entities(value)
        .replace("&#x3D;", "=")
        .replace("&#x3d;", "=")
        .replace("&#x26;", "&")
        .replace("&#38;", "&")
}

/// First human-readable size found in a fragment (`1.95 GB`, `624.0 MiB`).
fn first_size(text: &str) -> Option<u64> {
    SIZE_TOKEN_RE
        .captures(text)
        .and_then(|captures| captures.get(0))
        .and_then(|value| parse_size(value.as_str()))
}

/// A JSON number or numeric string as `u64`.
fn json_u64(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
}

/// A JSON size as bytes: raw bytes, `"123 B"` or `"1.4 GB"`.
fn json_size(value: &Value) -> Option<u64> {
    json_u64(value).or_else(|| value.as_str().and_then(parse_size))
}

/// Split a page into slices starting at every match of `marker`.
fn marked_blocks<'a>(body: &'a str, marker: &Regex) -> Vec<&'a str> {
    let starts: Vec<usize> = marker.find_iter(body).map(|found| found.start()).collect();
    starts
        .iter()
        .enumerate()
        .map(|(index, start)| {
            let end = starts.get(index + 1).copied().unwrap_or(body.len());
            &body[*start..end]
        })
        .collect()
}

// ---------------------------------------------------------------------------
// 1337x
// ---------------------------------------------------------------------------

/// 1337x (`1337x.to`). Cloudflare blocks non-browser clients from most IPs, so
/// the parser follows the original plugin's table structure.
pub struct X1337;

static X1337_ROW_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"(?is)<tr\b[^>]*>(.*?)</tr>"#).expect("1337x row regex"));
static X1337_LINK_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?is)<a\b[^>]*href\s*=\s*"(/torrent/[^"]*)"[^>]*>(.*?)</a>"#)
        .expect("1337x link regex")
});
static X1337_SIZE_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?is)<td\b[^>]*class\s*=\s*"[^"]*size[^"]*"[^>]*>(.*?)</td>"#)
        .expect("1337x size regex")
});
static X1337_SEEDS_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?is)<td\b[^>]*class\s*=\s*"[^"]*seeds[^"]*"[^>]*>(.*?)</td>"#)
        .expect("1337x seeds regex")
});
static X1337_LEECH_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?is)<td\b[^>]*class\s*=\s*"[^"]*leech[^"]*"[^>]*>(.*?)</td>"#)
        .expect("1337x leech regex")
});

impl SearchEngine for X1337 {
    fn id(&self) -> &'static str {
        "1337x"
    }

    fn label(&self) -> &'static str {
        "1337x"
    }

    fn base_url(&self) -> &'static str {
        "https://1337x.to"
    }

    fn search_url(&self, query: &str) -> String {
        let base = self.base_url();
        let query = urlencoding::encode(query.trim());
        format!("{base}/search/{query}/1/")
    }

    fn parse(&self, body: &str) -> Vec<EngineHit> {
        let mut hits = Vec::new();
        for row_captures in X1337_ROW_RE.captures_iter(body) {
            let Some(row) = row_captures.get(1) else {
                continue;
            };
            let row = row.as_str();
            if !row.contains("/torrent/") {
                continue;
            }

            let mut link = None;
            for anchor in X1337_LINK_RE.captures_iter(row) {
                let name = anchor
                    .get(2)
                    .map(|inner| clean_text(inner.as_str()))
                    .unwrap_or_default();
                if !name.is_empty() {
                    link = anchor.get(1).map(|href| (name, href.as_str().to_string()));
                    break;
                }
            }
            let Some((name, href)) = link else {
                continue;
            };

            let size_bytes = X1337_SIZE_RE
                .captures(row)
                .and_then(|captures| captures.get(1))
                .and_then(|cell| parse_size(&clean_text(cell.as_str())));
            let seeds = X1337_SEEDS_RE
                .captures(row)
                .and_then(|captures| captures.get(1))
                .and_then(|cell| parse_count(&clean_text(cell.as_str())));
            let peers = X1337_LEECH_RE
                .captures(row)
                .and_then(|captures| captures.get(1))
                .and_then(|cell| parse_count(&clean_text(cell.as_str())));

            // The list page has no magnet; like the Python plugin this is the
            // detail page the caller resolves before handing the hash to debrid.
            let detail = absolute(self.base_url(), &href);
            hits.push(EngineHit {
                engine: self.id().to_string(),
                name,
                magnet: None,
                torrent_url: Some(detail.clone()),
                size_bytes,
                seeds,
                peers,
                detail_url: Some(detail),
            });
        }
        hits
    }
}

// ---------------------------------------------------------------------------
// The Pirate Bay (apibay JSON API)
// ---------------------------------------------------------------------------

/// The Pirate Bay, via the `apibay.org` JSON API used by the Python plugin.
pub struct PirateBay;

impl SearchEngine for PirateBay {
    fn id(&self) -> &'static str {
        "piratebay"
    }

    fn label(&self) -> &'static str {
        "The Pirate Bay"
    }

    fn base_url(&self) -> &'static str {
        "https://apibay.org"
    }

    fn search_url(&self, query: &str) -> String {
        let base = self.base_url();
        let query = urlencoding::encode(query.trim());
        format!("{base}/q.php?q={query}")
    }

    fn parse(&self, body: &str) -> Vec<EngineHit> {
        let Ok(Value::Array(records)) = serde_json::from_str::<Value>(body) else {
            return Vec::new();
        };
        let mut hits = Vec::new();
        for record in &records {
            let name = record
                .get("name")
                .and_then(Value::as_str)
                .map(decode_entities)
                .unwrap_or_default();
            let hash = record
                .get("info_hash")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if name.is_empty() || hash == "0000000000000000000000000000000000000000" {
                continue;
            }
            let Some(magnet) = magnet(hash, &name) else {
                continue;
            };
            let detail_url = record
                .get("id")
                .and_then(Value::as_str)
                .map(|id| format!("https://thepiratebay.org/description.php?id={id}"));
            hits.push(EngineHit {
                engine: self.id().to_string(),
                name,
                magnet: Some(magnet),
                torrent_url: None,
                size_bytes: record.get("size").and_then(json_size),
                seeds: record
                    .get("seeders")
                    .and_then(json_u64)
                    .and_then(|value| u32::try_from(value).ok()),
                peers: record
                    .get("leechers")
                    .and_then(json_u64)
                    .and_then(|value| u32::try_from(value).ok()),
                detail_url,
            });
        }
        hits
    }
}

// ---------------------------------------------------------------------------
// Nyaa.si
// ---------------------------------------------------------------------------

/// Nyaa.si — anime/Asian-media tracker; the plugin uses magnet links.
pub struct NyaaSi;

static NYAA_ROW_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?is)<tr\b[^>]*class\s*=\s*"default"[^>]*>(.*?)</tr>"#).expect("nyaa row regex")
});
static NYAA_TITLE_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?is)<a[^>]*href\s*=\s*"/view/\d+"[^>]*\btitle\s*=\s*"([^"]*)""#)
        .expect("nyaa title regex")
});
static NYAA_MAGNET_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"(?is)href\s*=\s*"(magnet:\?[^"]+)""#).expect("nyaa magnet regex"));
static NYAA_NUM_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?is)<td\b[^>]*class\s*=\s*"text-center"[^>]*>\s*(\d+)\s*</td>"#)
        .expect("nyaa number regex")
});

impl SearchEngine for NyaaSi {
    fn id(&self) -> &'static str {
        "nyaasi"
    }

    fn label(&self) -> &'static str {
        "Nyaa.si"
    }

    fn base_url(&self) -> &'static str {
        "https://nyaa.si"
    }

    fn search_url(&self, query: &str) -> String {
        let base = self.base_url();
        let query = urlencoding::encode(query.trim());
        format!("{base}/?f=0&s=seeders&o=desc&c=0_0&q={query}")
    }

    fn parse(&self, body: &str) -> Vec<EngineHit> {
        let mut hits = Vec::new();
        for row_captures in NYAA_ROW_RE.captures_iter(body) {
            let Some(row) = row_captures.get(1) else {
                continue;
            };
            let row = row.as_str();
            let name = NYAA_TITLE_RE
                .captures(row)
                .and_then(|captures| captures.get(1))
                .map(|title| decode_entities(title.as_str()))
                .unwrap_or_default();
            if name.is_empty() {
                continue;
            }
            let detail_url = NYAA_TITLE_RE
                .captures(row)
                .and_then(|captures| captures.get(0))
                .and_then(|tag| attr(tag.as_str(), &HREF_ATTR_RE))
                .map(|href| absolute(self.base_url(), &href));
            let magnet = NYAA_MAGNET_RE
                .captures(row)
                .and_then(|captures| captures.get(1))
                .and_then(|raw| magnet(raw.as_str(), &name));
            let mut numbers = NYAA_NUM_RE.captures_iter(row).filter_map(|captures| {
                captures
                    .get(1)
                    .and_then(|value| parse_count(value.as_str()))
            });
            hits.push(EngineHit {
                engine: self.id().to_string(),
                name,
                magnet,
                torrent_url: None,
                size_bytes: first_size(row),
                seeds: numbers.next(),
                peers: numbers.next(),
                detail_url,
            });
        }
        hits
    }
}

// ---------------------------------------------------------------------------
// EZTV
// ---------------------------------------------------------------------------

/// EZTV — TV releases. The plugin POSTs `layout=def_wlinks` to switch the page
/// to magnet links; the trait is GET-only, so the parser accepts magnet anchors
/// when the returned layout has them and falls back to the episode detail page.
pub struct Eztv;

static EZTV_ROW_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?is)<tr\b[^>]*\bname\s*=\s*"hover"[^>]*>(.*?)</tr>"#).expect("eztv row regex")
});
static EZTV_NUM_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"(?is)<td\b[^>]*>\s*([\d,]+)\s*</td>"#).expect("eztv number regex"));

impl SearchEngine for Eztv {
    fn id(&self) -> &'static str {
        "eztv"
    }

    fn label(&self) -> &'static str {
        "EZTV"
    }

    fn base_url(&self) -> &'static str {
        "https://eztvx.to"
    }

    fn search_url(&self, query: &str) -> String {
        let base = self.base_url();
        let slug = query.trim().replace(' ', "-");
        let slug = urlencoding::encode(&slug);
        format!("{base}/search/{slug}")
    }

    fn parse(&self, body: &str) -> Vec<EngineHit> {
        let mut hits = Vec::new();
        for row_captures in EZTV_ROW_RE.captures_iter(body) {
            let Some(row) = row_captures.get(1) else {
                continue;
            };
            let row = row.as_str();

            let mut name = String::new();
            let mut detail_url = None;
            for anchor in ANCHOR_RE.find_iter(row) {
                let tag = anchor.as_str();
                let class = attr(tag, &CLASS_ATTR_RE).unwrap_or_default();
                if class.split_whitespace().any(|part| part == "epinfo") {
                    if name.is_empty() {
                        name = attr(tag, &TITLE_ATTR_RE)
                            .map(|title| title.split(" (").next().unwrap_or_default().to_string())
                            .unwrap_or_default();
                    }
                    if let Some(href) = attr(tag, &HREF_ATTR_RE) {
                        detail_url = Some(absolute(self.base_url(), &href));
                    }
                }
            }

            let magnet = ANCHOR_RE
                .find_iter(row)
                .map(|anchor| anchor.as_str())
                .filter(|tag| {
                    attr(tag, &CLASS_ATTR_RE)
                        .map(|class| class.split_whitespace().any(|part| part == "magnet"))
                        .unwrap_or(false)
                })
                .find_map(|tag| attr(tag, &HREF_ATTR_RE))
                .and_then(|href| magnet(&decode_attr_entities(&href), &name));

            if name.is_empty() {
                continue;
            }

            let mut numbers = EZTV_NUM_RE.captures_iter(row).filter_map(|captures| {
                captures
                    .get(1)
                    .and_then(|value| parse_count(value.as_str()))
            });
            hits.push(EngineHit {
                engine: self.id().to_string(),
                name,
                magnet,
                torrent_url: detail_url.clone(),
                size_bytes: first_size(row),
                seeds: numbers.next(),
                peers: numbers.next(),
                detail_url,
            });
        }
        hits
    }
}

// ---------------------------------------------------------------------------
// LimeTorrents
// ---------------------------------------------------------------------------

/// LimeTorrents — list rows carry the info hash inside the itorrents `.torrent`
/// link, which is what the Python plugin follows into the detail page.
pub struct LimeTorrents;

static LIME_ROW_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r##"(?is)<tr\b[^>]*bgcolor\s*=\s*"#(?:F4F4F4|FFFFFF)"[^>]*>(.*?)</tr>"##)
        .expect("lime row regex")
});
static LIME_LINK_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?is)<a\b[^>]*href\s*=\s*"(/[^"]*?-torrent-\d+\.html)"[^>]*>(.*?)</a>"#)
        .expect("lime link regex")
});
static LIME_CELL_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"(?is)<td\b[^>]*>\s*([^<]*)</td>"#).expect("lime cell regex"));
static LIME_SEED_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?is)<td\b[^>]*class\s*=\s*"tdseed"[^>]*>\s*([\d,]+)\s*</td>"#)
        .expect("lime seed regex")
});
static LIME_LEECH_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?is)<td\b[^>]*class\s*=\s*"tdleech"[^>]*>\s*([\d,]+)\s*</td>"#)
        .expect("lime leech regex")
});

impl SearchEngine for LimeTorrents {
    fn id(&self) -> &'static str {
        "limetorrents"
    }

    fn label(&self) -> &'static str {
        "LimeTorrents"
    }

    fn base_url(&self) -> &'static str {
        "https://www.limetorrents.lol"
    }

    fn search_url(&self, query: &str) -> String {
        let base = self.base_url();
        let slug = query.trim().replace(' ', "-");
        let slug = urlencoding::encode(&slug);
        format!("{base}/search/all/{slug}/seeds/1/")
    }

    fn parse(&self, body: &str) -> Vec<EngineHit> {
        let mut hits = Vec::new();
        for row_captures in LIME_ROW_RE.captures_iter(body) {
            let Some(row) = row_captures.get(1) else {
                continue;
            };
            let row = row.as_str();
            let Some(link) = LIME_LINK_RE.captures(row) else {
                continue;
            };
            let name = link
                .get(2)
                .map(|inner| clean_text(inner.as_str()))
                .unwrap_or_default();
            let Some(href) = link.get(1).map(|href| href.as_str().to_string()) else {
                continue;
            };
            if name.is_empty() {
                continue;
            }
            let detail = absolute(self.base_url(), &href);
            let magnet = extract_hash(row).and_then(|hash| magnet_from_hash(&hash, &name));
            let size_bytes = LIME_CELL_RE
                .captures_iter(row)
                .filter_map(|captures| {
                    captures
                        .get(1)
                        .and_then(|cell| parse_size(&clean_text(cell.as_str())))
                })
                .next();
            let seeds = LIME_SEED_RE
                .captures(row)
                .and_then(|captures| captures.get(1))
                .and_then(|value| parse_count(value.as_str()));
            let peers = LIME_LEECH_RE
                .captures(row)
                .and_then(|captures| captures.get(1))
                .and_then(|value| parse_count(value.as_str()));
            hits.push(EngineHit {
                engine: self.id().to_string(),
                name,
                torrent_url: if magnet.is_none() {
                    Some(detail.clone())
                } else {
                    None
                },
                magnet,
                size_bytes,
                seeds,
                peers,
                detail_url: Some(detail),
            });
        }
        hits
    }
}

// ---------------------------------------------------------------------------
// Snowfl
// ---------------------------------------------------------------------------

/// Snowfl — JSON API behind a JS-generated token. The token is scraped from
/// `b.min.js` on every plugin run; here it is a constant refreshed from
/// `https://snowfl.com/b.min.js` (re-check when the engine starts returning 4xx).
pub struct Snowfl;

const SNOWFL_TOKEN: &str = "xqhtQBWJnAtoorirovynIlzQWJkennAWstc";

impl SearchEngine for Snowfl {
    fn id(&self) -> &'static str {
        "snowfl"
    }

    fn label(&self) -> &'static str {
        "Snowfl"
    }

    fn base_url(&self) -> &'static str {
        "https://snowfl.com"
    }

    fn search_url(&self, query: &str) -> String {
        let base = self.base_url();
        let query = urlencoding::encode(query.trim());
        // The server ignores the random path segment and cache-buster value;
        // they only need to look like the browser request the plugin makes.
        let nonce = "abcdefgh";
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_millis());
        format!("{base}/{SNOWFL_TOKEN}/{query}/{nonce}/0/SEED/NONE/1?_={stamp}")
    }

    fn parse(&self, body: &str) -> Vec<EngineHit> {
        let Ok(Value::Array(records)) = serde_json::from_str::<Value>(body) else {
            return Vec::new();
        };
        let mut hits = Vec::new();
        for record in &records {
            let name = record
                .get("name")
                .and_then(Value::as_str)
                .map(decode_entities)
                .unwrap_or_default();
            if name.is_empty() {
                continue;
            }
            let magnet = record
                .get("magnet")
                .and_then(Value::as_str)
                .and_then(|raw| magnet(raw, &name));
            let url = record
                .get("url")
                .and_then(Value::as_str)
                .map(decode_entities);
            if magnet.is_none() && url.is_none() {
                continue;
            }
            hits.push(EngineHit {
                engine: self.id().to_string(),
                name,
                torrent_url: if magnet.is_none() { url.clone() } else { None },
                magnet,
                size_bytes: record.get("size").and_then(json_size),
                seeds: record
                    .get("seeder")
                    .and_then(json_u64)
                    .and_then(|value| u32::try_from(value).ok()),
                peers: record
                    .get("leecher")
                    .and_then(json_u64)
                    .and_then(|value| u32::try_from(value).ok()),
                detail_url: url,
            });
        }
        hits
    }
}

// ---------------------------------------------------------------------------
// SolidTorrents
// ---------------------------------------------------------------------------

/// SolidTorrents — parser follows the original plugin's markup
/// (`search-result` → `title` → `stats` → `dl-magnet`). At port time
/// `solidtorrents.to` redirected to Bitsearch, so the fixture is reconstructed
/// from that structure instead of a fetched page.
pub struct SolidTorrents;

static SOLID_BLOCK_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?is)<div\b[^>]*class\s*=\s*"[^"]*search-result[^"]*""#)
        .expect("solid block regex")
});
static SOLID_LINK_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?is)<h5\b[^>]*>\s*<a\b[^>]*href\s*=\s*"([^"]*)"[^>]*>(.*?)</a>"#)
        .expect("solid link regex")
});
static SOLID_MAGNET_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"(?is)href\s*=\s*"(magnet:\?[^"]+)""#).expect("solid magnet regex"));
static SOLID_FONT_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?is)<font\b[^>]*>\s*([\d,]+)\s*</font>"#).expect("solid font regex")
});

impl SearchEngine for SolidTorrents {
    fn id(&self) -> &'static str {
        "solidtorrents"
    }

    fn label(&self) -> &'static str {
        "Solid Torrents"
    }

    fn base_url(&self) -> &'static str {
        "https://solidtorrents.to"
    }

    fn search_url(&self, query: &str) -> String {
        let base = self.base_url();
        let query = urlencoding::encode(query.trim());
        format!("{base}/search?q={query}&category=all&sort=seeders&sort=desc&page=1")
    }

    fn parse(&self, body: &str) -> Vec<EngineHit> {
        let mut hits = Vec::new();
        for block in marked_blocks(body, &SOLID_BLOCK_RE) {
            let Some(link) = SOLID_LINK_RE.captures(block) else {
                continue;
            };
            let name = link
                .get(2)
                .map(|inner| clean_text(inner.as_str()))
                .unwrap_or_default();
            let Some(href) = link.get(1).map(|href| href.as_str().to_string()) else {
                continue;
            };
            if name.is_empty() {
                continue;
            }
            let detail = absolute(self.base_url(), &href);
            let magnet = SOLID_MAGNET_RE
                .captures(block)
                .and_then(|captures| captures.get(1))
                .and_then(|raw| magnet(&decode_attr_entities(raw.as_str()), &name));
            let mut numbers = SOLID_FONT_RE.captures_iter(block).filter_map(|captures| {
                captures
                    .get(1)
                    .and_then(|value| parse_count(value.as_str()))
            });
            hits.push(EngineHit {
                engine: self.id().to_string(),
                name,
                magnet,
                torrent_url: None,
                size_bytes: first_size(block),
                seeds: numbers.next(),
                peers: numbers.next(),
                detail_url: Some(detail),
            });
        }
        hits
    }
}

// ---------------------------------------------------------------------------
// BitSearch
// ---------------------------------------------------------------------------

/// BitSearch — current server-rendered Tailwind markup, one `torrent-result-card`
/// per hit.
pub struct BitSearch;

static BIT_BLOCK_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?is)<div\b[^>]*class\s*=\s*"[^"]*torrent-result-card[^"]*""#)
        .expect("bitsearch block regex")
});
static BIT_DETAIL_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?is)href\s*=\s*"(/torrent/[a-z0-9]+)""#).expect("bitsearch detail regex")
});
static BIT_NAME_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?is)href\s*=\s*"/torrent/[a-z0-9]+"[^>]*>\s*([^<]*?)\s*</a>"#)
        .expect("bitsearch name regex")
});
static BIT_SIZE_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?is)<i class="fas fa-download"></i>\s*<span>([^<]+)</span>"#)
        .expect("bitsearch size regex")
});
static BIT_SEEDS_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?is)<span class="font-medium">(\d+)</span>\s*<span>seeders</span>"#)
        .expect("bitsearch seeds regex")
});
static BIT_LEECH_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?is)<span class="font-medium">(\d+)</span>\s*<span>leechers</span>"#)
        .expect("bitsearch leech regex")
});
static BIT_MAGNET_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?is)href\s*=\s*"(magnet:\?[^"]+)""#).expect("bitsearch magnet regex")
});

impl SearchEngine for BitSearch {
    fn id(&self) -> &'static str {
        "bitsearch"
    }

    fn label(&self) -> &'static str {
        "Bit Search"
    }

    fn base_url(&self) -> &'static str {
        "https://bitsearch.to"
    }

    fn search_url(&self, query: &str) -> String {
        let base = self.base_url();
        let query = urlencoding::encode(query.trim());
        format!("{base}/search?q={query}&page=1")
    }

    fn parse(&self, body: &str) -> Vec<EngineHit> {
        let mut hits = Vec::new();
        for block in marked_blocks(body, &BIT_BLOCK_RE) {
            let name = BIT_NAME_RE
                .captures(block)
                .and_then(|captures| captures.get(1))
                .map(|inner| clean_text(inner.as_str()))
                .unwrap_or_default();
            if name.is_empty() {
                continue;
            }
            let detail_url = BIT_DETAIL_RE
                .captures(block)
                .and_then(|captures| captures.get(1))
                .map(|href| absolute(self.base_url(), href.as_str()));
            let magnet = BIT_MAGNET_RE
                .captures(block)
                .and_then(|captures| captures.get(1))
                .and_then(|raw| magnet(&decode_attr_entities(raw.as_str()), &name));
            let size_bytes = BIT_SIZE_RE
                .captures(block)
                .and_then(|captures| captures.get(1))
                .and_then(|value| parse_size(value.as_str()));
            let seeds = BIT_SEEDS_RE
                .captures(block)
                .and_then(|captures| captures.get(1))
                .and_then(|value| parse_count(value.as_str()));
            let peers = BIT_LEECH_RE
                .captures(block)
                .and_then(|captures| captures.get(1))
                .and_then(|value| parse_count(value.as_str()));
            hits.push(EngineHit {
                engine: self.id().to_string(),
                name,
                magnet,
                torrent_url: None,
                size_bytes,
                seeds,
                peers,
                detail_url,
            });
        }
        hits
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE_1337X: &str = r##"<!-- Reconstructed from 1337x.py (Cloudflare 403 at port time); row/tbody/td structure is what the plugin parses. -->
<table class="table-list table-list-bordered"><thead><tr><th>Name</th><th>SE</th><th>LE</th><th>Size</th></tr></thead><tbody>
<tr>
<td class="coll-1 name"><a href="/torrent/6216765/Ubuntu-22-04-LTS-Desktop-amd64/" class="icon"><i class="flaticon-torrent"></i></a><a href="/torrent/6216765/Ubuntu-22-04-LTS-Desktop-amd64/">Ubuntu 22.04 LTS Desktop amd64</a></td>
<td class="coll-2 seeds">34</td>
<td class="coll-3 leeches">11</td>
<td class="coll-4 size mob-uploader">3.4 GB<span class="seeds">34</span></td>
<td class="coll-5 uploader"><a href="/user/tester/">tester</a></td>
</tr>
<tr>
<td class="coll-1 name"><a href="/torrent/6219999/Ubuntu-Server-24-04/" class="icon"><i class="flaticon-torrent"></i></a><a href="/torrent/6219999/Ubuntu-Server-24-04/">Ubuntu Server 24.04</a></td>
<td class="coll-2 seeds">12</td>
<td class="coll-3 leeches">4</td>
<td class="coll-4 size mob-uploader">1.9 GB<span class="seeds">12</span></td>
<td class="coll-5 uploader"><a href="/user/other/">other</a></td>
</tr>
</tbody></table>"##;

    const FIXTURE_EZTV: &str = r##"<!-- Reconstructed from eztv.py (eztvx.to returned 403 at port time); mirrors its class="forum_header_border" name="hover" rows. -->
<table class="forum_header_border">
<tr class="forum_header_border" name="hover">
<td class="forum_thread_post"><a class="epinfo" href="/ep/123456/ubuntu-22-04-lts/" title="Ubuntu 22.04 LTS (2022)">Ubuntu 22.04 LTS</a></td>
<td class="forum_thread_post"><a class="magnet" href="magnet:?xt=urn:btih:0123456789abcdef0123456789abcdef01234567&amp;dn=Ubuntu+22.04+LTS">MAGNET</a></td>
<td class="forum_thread_post">1.4 GB</td>
<td class="forum_thread_post">120</td>
<td class="forum_thread_post">35</td>
</tr>
<tr class="forum_header_border" name="hover">
<td class="forum_thread_post"><a class="epinfo" href="/ep/654321/ubuntu-live/" title="Ubuntu Live (2021)">Ubuntu Live</a></td>
<td class="forum_thread_post"><a class="magnet" href="magnet:?xt=urn:btih:89abcdef0123456789abcdef0123456789abcdef&amp;dn=Ubuntu+Live">MAGNET</a></td>
<td class="forum_thread_post">800 MB</td>
<td class="forum_thread_post">44</td>
<td class="forum_thread_post">9</td>
</tr>
</table>"##;

    const FIXTURE_SOLID: &str = r##"<!-- Reconstructed from solidtorrents.py (solidtorrents.to redirects to Bitsearch at port time); matches its search-result/title/stats/dl-magnet structure. -->
<div class="search-result">
  <h5 class="title"><a href="/torrent/0123456789abcdef01234567-ubuntu-lts">Ubuntu 22.04 LTS Desktop amd64</a></h5>
  <div class="stats">
    <div class="category"><span>Applications</span></div>
    <div class="size">1.4 GB</div>
    <div class="seeds"><font>34</font> seeds</div>
    <div class="leech"><font>12</font> leechers</div>
    <div class="date">Apr 16, 2024</div>
  </div>
  <a class="dl-magnet" href="magnet:?xt=urn:btih:1111111111111111111111111111111111111111&amp;dn=Ubuntu">Magnet</a>
</div>
<div class="search-result">
  <h5 class="title"><a href="/torrent/89abcdef0123456789abcdef-ubuntu-server">Ubuntu Server 24.04 amd64</a></h5>
  <div class="stats">
    <div class="category"><span>Applications</span></div>
    <div class="size">2.1 GB</div>
    <div class="seeds"><font>7</font> seeds</div>
    <div class="leech"><font>2</font> leechers</div>
    <div class="date">May 02, 2024</div>
  </div>
  <a class="dl-magnet" href="magnet:?xt=urn:btih:2222222222222222222222222222222222222222&amp;dn=Ubuntu+Server">Magnet</a>
</div>"##;

    const FIXTURE_PIRATEBAY: &str = r##"[{"id":"59191690","name":"Ubuntu 22.04 LTS","info_hash":"2C6B6858D61DA9543D4231A71DB4B1C9264B0685","leechers":"11","seeders":"34","size":"3654957056","num_files":"1","username":"rjaa","added":"1652877231","status":"vip","category":"303","imdb":""},{"id":"81462446","name":"Clinton D., Negus C. Ubuntu Linux Bible 11ed 2025","info_hash":"232CD67EB3FFBD7C37BF9EC3EE887417E5AE1EE6","leechers":"0","seeders":"27","size":"8554738","num_files":"1","username":"andryold1","added":"1765526528","status":"vip","category":"601","imdb":""},{"id":"71222161","name":"Linux Command Line (Hands-On) Ubuntu Linux &amp; Linux Scripting","info_hash":"C426B415D030710DF9335DAA38B2B12DBD0D48FB","leechers":"3","seeders":"13","size":"2464274774","num_files":"85","username":"tuts756","added":"1691981536","status":"vip","category":"699","imdb":""}]"##;
    const FIXTURE_SNOWFL: &str = r##"[{"magnet":"magnet:?xt=urn:btih:3A62D2B4A61D474B5AF9150F30EBA41C44D79A05&tr=udp%3A%2F%2Ftracker.opentrackr.org%3A1337%2Fannounce&tr=udp%3A%2F%2Fopen.demonii.com%3A1337%2Fannounce&tr=udp%3A%2F%2Fexodus.desync.com%3A6969%2Fannounce&tr=udp%3A%2F%2Fp4p.arenabg.com%3A1337%2Fannounce&tr=udp%3A%2F%2Ftracker.torrent.eu.org%3A451%2Fannounce&tr=udp%3A%2F%2Fopen.stealth.si%3A80%2Fannounce&tr=udp%3A%2F%2Ftracker.dler.org%3A6969%2Fannounce&tr=udp%3A%2F%2Fexplodie.org%3A6969%2Fannounce&tr=udp%3A%2F%2Ftracker.ololosh.space%3A6969%2Fannounce&tr=udp%3A%2F%2Ftracker.dump.cl%3A6969%2Fannounce&tr=udp%3A%2F%2Ftracker.bittor.pw%3A1337%2Fannounce&tr=udp%3A%2F%2Ftracker-udp.gbitt.info%3A80%2Fannounce&tr=udp%3A%2F%2Fretracker01-msk-virt.corbina.net%3A80%2Fannounce&tr=udp%3A%2F%2Fopen.free-tracker.ga%3A6969%2Fannounce&tr=udp%3A%2F%2Fns-1.x-fins.com%3A6969%2Fannounce&tr=udp%3A%2F%2Fleet-tracker.moe%3A1337%2Fannounce&tr=udp%3A%2F%2Ftracker.leechers-paradise.org%3A6969%2Fannounce&tr=udp%3A%2F%2Ftracker.open-internet.nl%3A6969%2Fannounce&tr=udp%3A%2F%2Ftracker.pirateparty.gr%3A6969%2Fannounce&tr=udp%3A%2F%2Fdenis.stalker.upeer.me%3A6969%2Fannounce","age":"12 months","name":"Ubuntu 12 10 Server 64 Bit","size":"25.32 MB","seeder":1413,"leecher":34,"type":"Applications","site":"limetorrents","url":"https://www.limetorrents.fun/Ubuntu-12-10-Server-64-Bit-torrent-3465643.html","trusted":false,"nsfw":false},{"magnet":"magnet:?xt=urn:btih:97AB9D3B69D751ACCAE671BDC99B9F28099BCDE7&tr=udp%3A%2F%2Ftracker.opentrackr.org%3A1337%2Fannounce&tr=udp%3A%2F%2Fopen.demonii.com%3A1337%2Fannounce&tr=udp%3A%2F%2Fexodus.desync.com%3A6969%2Fannounce&tr=udp%3A%2F%2Fp4p.arenabg.com%3A1337%2Fannounce&tr=udp%3A%2F%2Ftracker.torrent.eu.org%3A451%2Fannounce&tr=udp%3A%2F%2Fopen.stealth.si%3A80%2Fannounce&tr=udp%3A%2F%2Ftracker.dler.org%3A6969%2Fannounce&tr=udp%3A%2F%2Fexplodie.org%3A6969%2Fannounce&tr=udp%3A%2F%2Ftracker.ololosh.space%3A6969%2Fannounce&tr=udp%3A%2F%2Ftracker.dump.cl%3A6969%2Fannounce&tr=udp%3A%2F%2Ftracker.bittor.pw%3A1337%2Fannounce&tr=udp%3A%2F%2Ftracker-udp.gbitt.info%3A80%2Fannounce&tr=udp%3A%2F%2Fretracker01-msk-virt.corbina.net%3A80%2Fannounce&tr=udp%3A%2F%2Fopen.free-tracker.ga%3A6969%2Fannounce&tr=udp%3A%2F%2Fns-1.x-fins.com%3A6969%2Fannounce&tr=udp%3A%2F%2Fleet-tracker.moe%3A1337%2Fannounce&tr=udp%3A%2F%2Ftracker.leechers-paradise.org%3A6969%2Fannounce&tr=udp%3A%2F%2Ftracker.open-internet.nl%3A6969%2Fannounce&tr=udp%3A%2F%2Ftracker.pirateparty.gr%3A6969%2Fannounce&tr=udp%3A%2F%2Fdenis.stalker.upeer.me%3A6969%2Fannounce","age":"12 months","name":"Ubuntu 11 10 Alternate Amd64 Iso","size":"24.4 MB","seeder":1390,"leecher":22,"type":"Applications","site":"limetorrents","url":"https://www.limetorrents.fun/Ubuntu-11-10-Alternate-Amd64-Iso-torrent-3179061.html","trusted":false,"nsfw":false},{"magnet":"magnet:?xt=urn:btih:DC6230CF1222BA14924318A3974DC2D37A3294DB&tr=udp%3A%2F%2Ftracker.opentrackr.org%3A1337%2Fannounce&tr=udp%3A%2F%2Fopen.demonii.com%3A1337%2Fannounce&tr=udp%3A%2F%2Fexodus.desync.com%3A6969%2Fannounce&tr=udp%3A%2F%2Fp4p.arenabg.com%3A1337%2Fannounce&tr=udp%3A%2F%2Ftracker.torrent.eu.org%3A451%2Fannounce&tr=udp%3A%2F%2Fopen.stealth.si%3A80%2Fannounce&tr=udp%3A%2F%2Ftracker.dler.org%3A6969%2Fannounce&tr=udp%3A%2F%2Fexplodie.org%3A6969%2Fannounce&tr=udp%3A%2F%2Ftracker.ololosh.space%3A6969%2Fannounce&tr=udp%3A%2F%2Ftracker.dump.cl%3A6969%2Fannounce&tr=udp%3A%2F%2Ftracker.bittor.pw%3A1337%2Fannounce&tr=udp%3A%2F%2Ftracker-udp.gbitt.info%3A80%2Fannounce&tr=udp%3A%2F%2Fretracker01-msk-virt.corbina.net%3A80%2Fannounce&tr=udp%3A%2F%2Fopen.free-tracker.ga%3A6969%2Fannounce&tr=udp%3A%2F%2Fns-1.x-fins.com%3A6969%2Fannounce&tr=udp%3A%2F%2Fleet-tracker.moe%3A1337%2Fannounce&tr=udp%3A%2F%2Ftracker.leechers-paradise.org%3A6969%2Fannounce&tr=udp%3A%2F%2Ftracker.open-internet.nl%3A6969%2Fannounce&tr=udp%3A%2F%2Ftracker.pirateparty.gr%3A6969%2Fannounce&tr=udp%3A%2F%2Fdenis.stalker.upeer.me%3A6969%2Fannounce","age":"12 months","name":"Ubuntu 11 04 Desktop Dvd Amd64 X64 Iso","size":"24.45 MB","seeder":1375,"leecher":29,"type":"Applications","site":"limetorrents","url":"https://www.limetorrents.fun/Ubuntu-11-04-Desktop-Dvd-Amd64-X64-Iso-torrent-3138084.html","trusted":false,"nsfw":false}]"##;
    const FIXTURE_NYAA: &str = r##"<tr class="default">
				<td>
					<a href="/?c=6_1" title="Software - Applications">
						<img src="/static/img/icons/nyaa/6_1.png" alt="Software - Applications" class="category-icon">
					</a>
				</td>
				<td colspan="2">
					<a href="/view/96659" title="Koha Live CD Release 3 (3.0.4 Ubuntu 9.10 Desktop x86)">Koha Live CD Release 3 (3.0.4 Ubuntu 9.10 Desktop x86)</a>
				</td>
				<td class="text-center">
					<a href="/download/96659.torrent"><i class="fa fa-fw fa-download"></i></a>
					<a href="magnet:?xt=urn:btih:45008e48c8800b7d7643337b2e70a634e4c69f6a&amp;dn=Koha%20Live%20CD%20Release%203%20%283.0.4%20Ubuntu%209.10%20Desktop%20x86%29&amp;tr=http%3A%2F%2Fnyaa.tracker.wf%3A7777%2Fannounce&amp;tr=udp%3A%2F%2Fopen.stealth.si%3A80%2Fannounce&amp;tr=udp%3A%2F%2Ftracker.opentrackr.org%3A1337%2Fannounce&amp;tr=udp%3A%2F%2Fexodus.desync.com%3A6969%2Fannounce&amp;tr=udp%3A%2F%2Ftracker.torrent.eu.org%3A451%2Fannounce"><i class="fa fa-fw fa-magnet"></i></a>
				</td>
				<td class="text-center">624.0 MiB</td>
				<td class="text-center" data-timestamp="1257231780">2009-11-03 07:03</td>

				<td class="text-center">0</td>
				<td class="text-center">0</td>
				<td class="text-center">0</td>
			</tr>"##;
    const FIXTURE_LIME: &str = r##"<tr bgcolor="#F4F4F4"><td class="tdleft"><div class="tt-name"><a href="http://itorrents.net/torrent/FC8F253530AB4B743DE4E10293CDD7DE77384DDC.torrent?title=Ubuntu-11-04-Desktop-Dvd-Amd64-X64-Iso" rel="nofollow" class="csprite_dl14"></a><a href="/Ubuntu-11-04-Desktop-Dvd-Amd64-X64-Iso-torrent-3412853.html">Ubuntu 11 04 Desktop Dvd Amd64 X64 Iso</a></div><div class="tt-options"></div></td><td class="tdnormal">1 Year+ - in Applications</a></td><td class="tdnormal">145.18 MB</td><td class="tdseed">154</td><td class="tdleech">49</td><td class="tdright"><div class="hb6"></div></td></tr>
<tr bgcolor="#FFFFFF"><td class="tdleft"><div class="tt-name"><a href="http://itorrents.net/torrent/3A62D2B4A61D474B5AF9150F30EBA41C44D79A05.torrent?title=Ubuntu-12-10-Server-64-Bit" rel="nofollow" class="csprite_dl14"></a><a href="/Ubuntu-12-10-Server-64-Bit-torrent-3465643.html">Ubuntu 12 10 Server 64 Bit</a></div><div class="tt-options"></div></td><td class="tdnormal">1 Year+ - in Applications</a></td><td class="tdnormal">25.32 MB</td><td class="tdseed">1,413</td><td class="tdleech">34</td><td class="tdright"><div class="hb9"></div></td></tr>"##;
    const FIXTURE_BITSEARCH: &str = r##"<div class="torrent-result-card bg-white rounded-lg shadow-sm border border-gray-200 p-6 hover:shadow-md transition duration-150 ease-in-out">
                <div class="flex items-start justify-between">
                    <!-- Torrent Info -->
                    <div class="flex-1 min-w-0">
                        <div class="flex items-center space-x-2 mb-2">
                            <h3 class="text-base sm:text-lg font-medium text-gray-900 line-clamp-2">
                                <a href="/torrent/5cb8afc48700981f3e5b00c4" class="hover:text-primary transition duration-150 ease-in-out">
                                    ubuntu-19.04-desktop-amd64.iso
                                </a>
                            </h3>
                        </div>
                        

                        <!-- Category and Stats -->
                        <div class="torrent-result-meta flex flex-wrap items-center gap-4 text-sm text-gray-600 mb-3">
                            <span class="inline-flex items-center space-x-1">
                                    <i class="fas fa-video text-blue-500"></i>
                                <span>Other/DiskImage</span>
                            </span>
                            <span class="inline-flex items-center space-x-1">
                                <i class="fas fa-download"></i>
                                <span>1.95 GB</span>
                            </span>
                            <span class="inline-flex items-center space-x-1">
                                <i class="fas fa-calendar"></i>
                                <span>4/18/2019</span>
                            </span>
                        </div>
                        
                        <!-- Swarm Stats -->
                        <div class="torrent-result-meta flex flex-wrap items-center gap-4 text-sm">
                            <span class="inline-flex items-center space-x-1 text-green-600">
                                <i class="fas fa-arrow-up"></i>
                                <span class="font-medium">28</span>
                                <span>seeders</span>
                            </span>
                            <span class="inline-flex items-center space-x-1 text-red-600">
                                <i class="fas fa-arrow-down"></i>
                                <span class="font-medium">41</span>
                                <span>leechers</span>
                            </span>
                            <span class="inline-flex items-center space-x-1 text-blue-600">
                                <i class="fas fa-download"></i>
                                <span class="font-medium">1403</span>
                                <span>downloads</span>
                            </span>
                        </div>
                    </div>
                    
                    <!-- Download Links -->
                    <div class="hidden sm:flex flex-col space-y-2 ml-6">
                        <a href="/download/torrent/D540FC48EB12F2833163EED6421D449DD8F1CE1F?title=ubuntu-19.04-desktop-amd64.iso" 
                           class="inline-flex items-center justify-center px-4 py-2 bg-blue-600 text-white text-sm font-medium rounded-md hover:bg-blue-700 transition duration-150 ease-in-out">
                            <i class="fas fa-download mr-2"></i>
                            Torrent
                        </a>
                        <a href="magnet:?xt&#x3D;urn:btih:D540FC48EB12F2833163EED6421D449DD8F1CE1F&amp;dn&#x3D;%5BBitsearch.to%5D%20ubuntu-19.04-desktop-amd64.iso&amp;tr&#x3D;udp%3A%2F%2Ftracker.qu.ax%3A6969%2Fannounce&amp;tr&#x3D;udp%3A%2F%2Ftracker.torrent.eu.org%3A451%2Fannounce&amp;tr&#x3D;udp%3A%2F%2Ftracker.tryhackx.org%3A6969%2Fannounce&amp;tr&#x3D;udp%3A%2F%2Fconcen.org%3A6969%2Fannounce&amp;tr&#x3D;udp%3A%2F%2Fbittorrent-tracker.e-n-c-r-y-p-t.net%3A1337%2Fannounce&amp;tr&#x3D;udp%3A%2F%2Ftracker.bitsearch.to%3A1337%2Fannounce" 
                           class="inline-flex items-center justify-center px-4 py-2 bg-green-600 text-white text-sm font-medium rounded-md hover:bg-green-700 transition duration-150 ease-in-out">
                            <i class="fas fa-magnet mr-2"></i>
                            Magnet
                        </a>
                    </div>
                </div>
                
                <!-- Mobile Download Links -->
                <div class="torrent-mobile-actions sm:hidden mt-4 flex space-x-2">
                    <a href="/download/torrent/D540FC48EB12F2833163EED6421D449DD8F1CE1F?title=ubuntu-19.04-desktop-amd64.iso" 
                       class="flex-1 inline-flex items-center justify-center px-4 py-2 bg-blue-600 text-white text-sm font-medium rounded-md hover:bg-blue-700 transition duration-150 ease-in-out">
                        <i class="fas fa-download mr-2"></i>
                        Torrent
                    </a>
                    <a href="magnet:?xt&#x3D;urn:btih:D540FC48EB12F2833163EED6421D449DD8F1CE1F&amp;dn&#x3D;%5BBitsearch.to%5D%20ubuntu-19.04-desktop-amd64.iso&amp;tr&#x3D;udp%3A%2F%2Ftracker.qu.ax%3A6969%2Fannounce&amp;tr&#x3D;udp%3A%2F%2Ftracker.torrent.eu.org%3A451%2Fannounce&amp;tr&#x3D;udp%3A%2F%2Ftracker.tryhackx.org%3A6969%2Fannounce&amp;tr&#x3D;udp%3A%2F%2Fconcen.org%3A6969%2Fannounce&amp;tr&#x3D;udp%3A%2F%2Fbittorrent-tracker.e-n-c-r-y-p-t.net%3A1337%2Fannounce&amp;tr&#x3D;udp%3A%2F%2Ftracker.bitsearch.to%3A1337%2Fannounce" 
                       class="flex-1 inline-flex items-center justify-center px-4 py-2 bg-green-600 text-white text-sm font-medium rounded-md hover:bg-green-700 transition duration-150 ease-in-out">
                        <i class="fas fa-magnet mr-2"></i>
                        Magnet
                    </a>
                </div>
            </div>
            "##;

    fn first_hit(hits: &[EngineHit]) -> &EngineHit {
        assert!(!hits.is_empty(), "fixture produced no hits");
        &hits[0]
    }

    #[test]
    fn x1337_parses_reconstructed_results() {
        let hits = X1337.parse(FIXTURE_1337X);
        let hit = first_hit(&hits);
        assert!(hit.name.contains("Ubuntu 22.04"));
        assert_eq!(hit.size_bytes, Some(3_650_722_202));
        assert_eq!(hit.seeds, Some(34));
        assert!(
            hit.torrent_url.is_some(),
            "detail page is the .torrent source"
        );
    }

    #[test]
    fn piratebay_parses_apibay_json() {
        let hits = PirateBay.parse(FIXTURE_PIRATEBAY);
        let hit = first_hit(&hits);
        assert_eq!(hit.name, "Ubuntu 22.04 LTS");
        assert_eq!(hit.size_bytes, Some(3_654_957_056));
        assert_eq!(hit.seeds, Some(34));
        assert!(
            hit.magnet
                .as_deref()
                .is_some_and(|m| m.contains("2c6b6858d61da9543d4231a71db4b1c9264b0685"))
        );
    }

    #[test]
    fn nyaasi_parses_real_rows() {
        let hits = NyaaSi.parse(FIXTURE_NYAA);
        let hit = first_hit(&hits);
        assert!(hit.name.contains("Koha Live CD"));
        assert_eq!(hit.size_bytes, Some(654_311_424));
        assert!(hit.magnet.is_some());
    }

    #[test]
    fn eztv_parses_reconstructed_rows() {
        let hits = Eztv.parse(FIXTURE_EZTV);
        let hit = first_hit(&hits);
        assert_eq!(hit.name, "Ubuntu 22.04 LTS");
        assert_eq!(hit.size_bytes, Some(1_503_238_554));
        assert_eq!(hit.seeds, Some(120));
        assert!(hit.magnet.is_some());
    }

    #[test]
    fn limetorrents_parses_real_rows() {
        let hits = LimeTorrents.parse(FIXTURE_LIME);
        let hit = first_hit(&hits);
        assert!(hit.name.starts_with("Ubuntu 11 04"));
        assert_eq!(hit.size_bytes, Some(152_232_264));
        assert_eq!(hit.seeds, Some(154));
        assert!(
            hit.magnet.is_some(),
            "hash is taken from the itorrents link"
        );
    }

    #[test]
    fn snowfl_parses_real_api_records() {
        let hits = Snowfl.parse(FIXTURE_SNOWFL);
        let hit = first_hit(&hits);
        assert_eq!(hit.name, "Ubuntu 12 10 Server 64 Bit");
        assert!(hit.size_bytes.is_some());
        assert!(hit.magnet.is_some());
        assert_eq!(hit.seeds, Some(1413));
    }

    #[test]
    fn solidtorrents_parses_reconstructed_results() {
        let hits = SolidTorrents.parse(FIXTURE_SOLID);
        assert_eq!(hits.len(), 2);
        let hit = first_hit(&hits);
        assert!(hit.name.contains("Ubuntu 22.04"));
        assert_eq!(hit.size_bytes, Some(1_503_238_554));
        assert!(hit.magnet.is_some());
    }

    #[test]
    fn bitsearch_parses_real_card() {
        let hits = BitSearch.parse(FIXTURE_BITSEARCH);
        let hit = first_hit(&hits);
        assert_eq!(hit.name, "ubuntu-19.04-desktop-amd64.iso");
        assert_eq!(hit.size_bytes, Some(2_093_796_557));
        assert_eq!(hit.seeds, Some(28));
        assert!(hit.magnet.is_some());
        assert!(
            hit.detail_url
                .as_deref()
                .is_some_and(|url| url.contains("/torrent/"))
        );
    }

    #[test]
    fn non_matching_pages_yield_no_hits() {
        assert!(
            X1337
                .parse("<html><body>No results</body></html>")
                .is_empty()
        );
        assert!(PirateBay.parse("not json").is_empty());
        assert!(NyaaSi.parse("").is_empty());
        assert!(Eztv.parse("<table></table>").is_empty());
        assert!(LimeTorrents.parse("<html></html>").is_empty());
        assert!(Snowfl.parse("[]").is_empty());
        assert!(SolidTorrents.parse("<div>nothing</div>").is_empty());
        assert!(BitSearch.parse("<div>nothing</div>").is_empty());
    }

    #[test]
    fn registry_lists_all_set_a_engines() {
        let ids: Vec<&str> = engines().iter().map(|engine| engine.id()).collect();
        assert_eq!(
            ids,
            vec![
                "1337x",
                "piratebay",
                "nyaasi",
                "eztv",
                "limetorrents",
                "snowfl",
                "solidtorrents",
                "bitsearch",
            ]
        );
    }
}
