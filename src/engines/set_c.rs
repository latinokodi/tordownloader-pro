//! Engine set C — ported from electron/qbit-plugins/engines/.
//!
//! Each engine implements `crate::engines::SearchEngine`; register it in
//! `engines()` below. Use `crate::parse::{parse_size, extract_hash,
//! magnet_from_hash, clean_text, parse_count}` and `urlencoding::encode`.
//!
//! ## Porting notes (sites probed 2026-11-11)
//!
//! The trait is GET-only (`search_url` then `parse`), so the engines whose
//! Python original did a POST or a second detail-page fetch read a
//! server-rendered page instead:
//!
//! * `wolfmax4k` — the plugin's CSRF-token POST to `mvc/controllers/data.find.php`
//!   cannot run behind this trait; `/buscar/{q}` renders the same catalogue
//!   server-side (no token, one card per title, one file entry per quality).
//! * `grantorrent` — WP REST `pages?search=` is unchanged; `.torrent` links and
//!   sizes live in the post content table.
//! * `mejortorrent` — the plugin's `www43.mejortorrent.eu` answers 403
//!   (Cloudflare/FlareSolverr); `www.mejortorrent.me` serves the same WordPress
//!   search at `/search/{q}/`. The plugin's REST branch is kept as a fallback.
//! * `elitetorrent` — `elitetorrent.nl` is a parked domain for sale;
//!   `elitetorrent.com` serves the same WordPress search page.
//! * `cinecalidad` — `wp/v2` returns `[]` for search now; the `?s=` page still
//!   renders the cards. The plugin's REST branch is kept as a fallback.
//! * `hacktorrent` — `wpreact/v1/search` JSON is unchanged.
//! * `sktorrent` — listing markup unchanged (Slovak labels kept in the regex).
//!
//! Only `grantorrent` (`.torrent`) and `sktorrent` (info hash) expose a usable
//! link on the search page. The rest are streaming/download pages that need a
//! detail-page step: they return the row with `detail_url` set and never
//! fabricate a hash — the debrid flow resolves the detail page later.

use std::collections::HashSet;
use std::sync::Arc;

use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::Value;

use crate::engines::{EngineHit, SearchEngine};
use crate::parse::{clean_text, extract_hash, magnet_from_hash, parse_count, parse_size};

/// Engines belonging to this set.
pub fn engines() -> Vec<Arc<dyn SearchEngine>> {
    vec![
        Arc::new(Wolfmax4k),
        Arc::new(GranTorrent),
        Arc::new(MejorTorrent),
        Arc::new(EliteTorrent),
        Arc::new(Cinecalidad),
        Arc::new(HackTorrent),
        Arc::new(SkTorrent),
    ]
}

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

/// Resolve an `href` found in a page against the site's base URL.
fn absolute(base: &str, href: &str) -> String {
    let href = href.trim();
    if href.starts_with("https://") || href.starts_with("http://") {
        href.to_string()
    } else if let Some(rest) = href.strip_prefix("//") {
        format!("https://{rest}")
    } else {
        format!(
            "{}/{}",
            base.trim_end_matches('/'),
            href.trim_start_matches('/')
        )
    }
}

/// A hit with every optional field unset.
fn blank_hit(engine: &'static str, name: impl Into<String>) -> EngineHit {
    EngineHit {
        engine: engine.to_string(),
        name: name.into(),
        magnet: None,
        torrent_url: None,
        size_bytes: None,
        seeds: None,
        peers: None,
        detail_url: None,
    }
}

/// True when the body is a JSON payload rather than an HTML page.
fn looks_like_json(body: &str) -> bool {
    let trimmed = body.trim_start();
    trimmed.starts_with('[') || trimmed.starts_with('{')
}

/// Decode a WordPress REST payload (`[post, …]`, or `{"results": […]}` for the
/// wpreact endpoint) into rows. Unknown/malformed payloads yield no rows.
fn json_rows(body: &str) -> Vec<Value> {
    let Ok(value) = serde_json::from_str::<Value>(body) else {
        return Vec::new();
    };
    match value {
        Value::Array(items) => items,
        Value::Object(map) => map
            .get("results")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// Parser shared by the WordPress REST engines (`grantorrent`, the JSON branch
/// of `mejortorrent`/`cinecalidad`).
///
/// Each post has `title.rendered`, `link` and `content.rendered`. Inside the
/// content, torrent files live in `<tr>` rows (language image | quality | size |
/// download link) and magnets may be linked directly.
fn wordpress_posts(engine: &'static str, base: &str, posts: &[Value]) -> Vec<EngineHit> {
    let mut hits = Vec::new();

    for post in posts {
        let title = clean_text(
            post.get("title")
                .and_then(|title| title.get("rendered"))
                .and_then(Value::as_str)
                .unwrap_or_default(),
        );
        if title.is_empty() {
            continue;
        }

        let detail = post
            .get("link")
            .and_then(Value::as_str)
            .map(|link| absolute(base, link))
            .filter(|link| !link.is_empty());
        let content = post
            .get("content")
            .and_then(|content| content.get("rendered"))
            .and_then(Value::as_str)
            .unwrap_or_default();

        let mut emitted = false;

        for row in WP_ROW.captures_iter(content) {
            let block = &row[1];
            let magnet = MAGNET_HREF
                .captures(block)
                .map(|captures| captures[1].to_string());
            let torrent = TORRENT_HREF
                .captures(block)
                .map(|captures| captures[1].to_string());
            if magnet.is_none() && torrent.is_none() {
                continue;
            }

            let cells: Vec<String> = WP_CELL
                .captures_iter(block)
                .map(|captures| clean_text(&captures[1]))
                .collect();
            let size_index = cells.iter().position(|cell| parse_size(cell).is_some());
            let size = size_index.and_then(|index| parse_size(&cells[index]));
            // The cell just before the size is the quality (`HDRip`, `BDRemux-1080p`…).
            let quality = size_index
                .and_then(|index| index.checked_sub(1))
                .map(|index| cells[index].clone())
                .filter(|quality| !quality.is_empty() && quality.len() <= 32);

            let name = match &quality {
                Some(quality) => format!("{title} [{quality}]"),
                None => title.clone(),
            };

            let mut hit = blank_hit(engine, name.clone());
            hit.size_bytes = size;
            hit.detail_url = detail.clone();
            hit.torrent_url = torrent.map(|href| absolute(base, &href));
            hit.magnet = magnet.and_then(|href| {
                extract_hash(&href)
                    .and_then(|hash| magnet_from_hash(&hash, &name))
                    .or(Some(href))
            });
            hits.push(hit);
            emitted = true;
        }

        if !emitted {
            for captures in MAGNET_HREF.captures_iter(content) {
                let href = captures[1].to_string();
                let mut hit = blank_hit(engine, title.clone());
                hit.magnet = extract_hash(&href)
                    .and_then(|hash| magnet_from_hash(&hash, &title))
                    .or(Some(href));
                hit.detail_url = detail.clone();
                hits.push(hit);
                emitted = true;
            }
        }

        if !emitted {
            for captures in TORRENT_HREF.captures_iter(content) {
                let mut hit = blank_hit(engine, title.clone());
                hit.torrent_url = Some(absolute(base, &captures[1]));
                hit.detail_url = detail.clone();
                hits.push(hit);
                emitted = true;
            }
        }

        if !emitted && detail.is_some() {
            let mut hit = blank_hit(engine, title);
            hit.detail_url = detail;
            hits.push(hit);
        }
    }

    hits
}

// ---------------------------------------------------------------------------
// wolfmax4k — Spanish catalogue (wolfmax4k.com), card grid, no hashes
// ---------------------------------------------------------------------------

struct Wolfmax4k;

impl SearchEngine for Wolfmax4k {
    fn id(&self) -> &'static str {
        "wolfmax4k"
    }

    fn label(&self) -> &'static str {
        "Wolfmax4k"
    }

    fn base_url(&self) -> &'static str {
        "https://wolfmax4k.com"
    }

    fn search_url(&self, query: &str) -> String {
        format!(
            "{}/buscar/{}",
            self.base_url(),
            urlencoding::encode(query.trim())
        )
    }

    fn parse(&self, body: &str) -> Vec<EngineHit> {
        let mut hits = Vec::new();
        for card in WOLF_CARD.captures_iter(body) {
            let block = &card[1];
            let Some(main) = WOLF_MAIN.captures(block) else {
                continue;
            };
            let title = clean_text(&main[2]);
            if title.is_empty() {
                continue;
            }
            let detail = absolute(self.base_url(), &main[1]);

            let mut emitted = false;
            for entry in WOLF_FILE.captures_iter(block) {
                let file = &entry[1];
                let quality = WOLF_QUALITY
                    .captures(file)
                    .map(|captures| clean_text(&captures[1]))
                    .filter(|quality| !quality.is_empty());
                let size = WOLF_SIZE
                    .captures(file)
                    .and_then(|captures| parse_size(&captures[1]));
                let name = match quality {
                    Some(quality) => format!("{title} [{quality}]"),
                    None => title.clone(),
                };
                let mut hit = blank_hit(self.id(), name);
                hit.size_bytes = size;
                hit.detail_url = Some(detail.clone());
                hits.push(hit);
                emitted = true;
            }

            // A card without a file list is still a real title.
            if !emitted {
                let mut hit = blank_hit(self.id(), title);
                hit.detail_url = Some(detail);
                hits.push(hit);
            }
        }
        hits
    }
}

// ---------------------------------------------------------------------------
// grantorrent — Spanish/Latino, WordPress REST with .torrent links
// ---------------------------------------------------------------------------

struct GranTorrent;

impl SearchEngine for GranTorrent {
    fn id(&self) -> &'static str {
        "grantorrent"
    }

    fn label(&self) -> &'static str {
        "GranTorrent"
    }

    fn base_url(&self) -> &'static str {
        "https://grantorrent.foo"
    }

    fn search_url(&self, query: &str) -> String {
        format!(
            "{}/wp-json/wp/v2/pages?search={}&per_page=30&_fields=id,link,title,content",
            self.base_url(),
            urlencoding::encode(query.trim())
        )
    }

    fn parse(&self, body: &str) -> Vec<EngineHit> {
        wordpress_posts(self.id(), self.base_url(), &json_rows(body))
    }
}

// ---------------------------------------------------------------------------
// mejortorrent — Spanish/Latino, WordPress search page (Cloudflare in front)
// ---------------------------------------------------------------------------

struct MejorTorrent;

impl SearchEngine for MejorTorrent {
    fn id(&self) -> &'static str {
        "mejortorrent"
    }

    fn label(&self) -> &'static str {
        "MejorTorrent"
    }

    fn base_url(&self) -> &'static str {
        "https://www.mejortorrent.me"
    }

    fn search_url(&self, query: &str) -> String {
        format!(
            "{}/search/{}/",
            self.base_url(),
            urlencoding::encode(query.trim())
        )
    }

    fn parse(&self, body: &str) -> Vec<EngineHit> {
        // The plugin's WP REST branch: keep working if the API is re-enabled.
        if looks_like_json(body) {
            let posts = json_rows(body);
            if !posts.is_empty() {
                return wordpress_posts(self.id(), self.base_url(), &posts);
            }
        }

        // Live search page: `<p><a href='…' class="text-decoration-none">Title</a>
        // <span>(Quality)</a></span>` (the stray `</a>` is the site's own markup).
        let mut hits = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for captures in MEJOR_ANCHOR.captures_iter(body) {
            let title = clean_text(&captures[2]);
            if title.is_empty() {
                continue;
            }
            let detail = absolute(self.base_url(), &captures[1]);
            if !seen.insert(detail.clone()) {
                continue;
            }
            let quality = clean_text(&captures[3]);
            let name = if quality.is_empty() {
                title
            } else {
                format!("{title} [{quality}]")
            };
            let mut hit = blank_hit(self.id(), name);
            hit.detail_url = Some(detail);
            hits.push(hit);
        }
        hits
    }
}

// ---------------------------------------------------------------------------
// elitetorrent — Spanish, WordPress search page with card sizes
// ---------------------------------------------------------------------------

struct EliteTorrent;

impl SearchEngine for EliteTorrent {
    fn id(&self) -> &'static str {
        "elitetorrent"
    }

    fn label(&self) -> &'static str {
        "EliteTorrent"
    }

    fn base_url(&self) -> &'static str {
        "https://www.elitetorrent.com"
    }

    fn search_url(&self, query: &str) -> String {
        format!(
            "{}/?s={}",
            self.base_url(),
            urlencoding::encode(query.trim())
        )
    }

    fn parse(&self, body: &str) -> Vec<EngineHit> {
        let mut hits = Vec::new();
        for card in ELITE_CARD.captures_iter(body) {
            let block = &card[1];
            let Some(anchor) = ELITE_NAME.captures(block) else {
                continue;
            };
            let title = clean_text(&anchor[2]);
            if title.is_empty() {
                continue;
            }
            let mut hit = blank_hit(self.id(), title);
            hit.size_bytes = ELITE_SIZE
                .captures(block)
                .and_then(|captures| parse_size(&captures[1]));
            hit.detail_url = Some(absolute(self.base_url(), &anchor[1]));
            hits.push(hit);
        }
        hits
    }
}

// ---------------------------------------------------------------------------
// cinecalidad — Mexican/Latino streaming catalogue, no torrent on the search page
// ---------------------------------------------------------------------------

struct Cinecalidad;

impl SearchEngine for Cinecalidad {
    fn id(&self) -> &'static str {
        "cinecalidad"
    }

    fn label(&self) -> &'static str {
        "Cinecalidad"
    }

    fn base_url(&self) -> &'static str {
        "https://www.cinecalidad.am"
    }

    fn search_url(&self, query: &str) -> String {
        format!(
            "{}/?s={}",
            self.base_url(),
            urlencoding::encode(query.trim())
        )
    }

    fn parse(&self, body: &str) -> Vec<EngineHit> {
        // The plugin's WP REST branch: `wp/v2/{posts,pages}?search=` with the
        // magnet embedded in `content.rendered`. The live API answers `[]`, but
        // the branch is cheap and returns real links if it comes back.
        if looks_like_json(body) {
            let posts = json_rows(body);
            if !posts.is_empty() {
                return wordpress_posts(self.id(), self.base_url(), &posts);
            }
        }

        let mut hits = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for captures in CINE_CARD.captures_iter(body) {
            let detail = absolute(self.base_url(), &captures[1]);
            let title = clean_text(&captures[2]);
            if title.is_empty() || !seen.insert(detail.clone()) {
                continue;
            }
            let mut hit = blank_hit(self.id(), title);
            hit.detail_url = Some(detail);
            hits.push(hit);
        }
        hits
    }
}

// ---------------------------------------------------------------------------
// hacktorrent — Spanish/Latino, wpreact JSON search
// ---------------------------------------------------------------------------

struct HackTorrent;

impl SearchEngine for HackTorrent {
    fn id(&self) -> &'static str {
        "hacktorrent"
    }

    fn label(&self) -> &'static str {
        "HackTorrent"
    }

    fn base_url(&self) -> &'static str {
        "https://hacktorrent.cc"
    }

    fn search_url(&self, query: &str) -> String {
        format!(
            "{}/wp-json/wpreact/v1/search?query={}&type=all&page=1",
            self.base_url(),
            urlencoding::encode(query.trim())
        )
    }

    fn parse(&self, body: &str) -> Vec<EngineHit> {
        let mut hits = Vec::new();
        for item in json_rows(body) {
            let title = clean_text(
                item.get("title")
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
            );
            if title.is_empty() {
                continue;
            }
            let Some(slug) = item
                .get("slug")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|slug| !slug.is_empty())
            else {
                continue;
            };
            let mut hit = blank_hit(self.id(), title);
            hit.detail_url = Some(format!("{}/{}", self.base_url(), slug.trim_matches('/')));
            hits.push(hit);
        }
        hits
    }
}

// ---------------------------------------------------------------------------
// sktorrent — Slovak/Czech, listing page exposes the info hash
// ---------------------------------------------------------------------------

struct SkTorrent;

impl SearchEngine for SkTorrent {
    fn id(&self) -> &'static str {
        "sktorrent"
    }

    fn label(&self) -> &'static str {
        "SkTorrent"
    }

    fn base_url(&self) -> &'static str {
        "https://sktorrent.eu"
    }

    fn search_url(&self, query: &str) -> String {
        format!(
            "{}/torrent/torrents_v2.php?search={}&category=0&zaner=&jazyk=&active=0&page=0",
            self.base_url(),
            urlencoding::encode(query.trim())
        )
    }

    fn parse(&self, body: &str) -> Vec<EngineHit> {
        let mut hits = Vec::new();
        for item in SK_HIT.captures_iter(body) {
            let hash = &item[1];
            let name = clean_text(&item[2]);
            if name.is_empty() {
                continue;
            }
            let Some(magnet) = magnet_from_hash(hash, &name) else {
                continue;
            };
            let mut hit = blank_hit(self.id(), name);
            hit.magnet = Some(magnet);
            hit.size_bytes = parse_size(&item[3]);
            hit.seeds = parse_count(&item[4]);
            hit.peers = parse_count(&item[5]);
            hit.detail_url = Some(format!("{}/torrent/details.php?id={hash}", self.base_url()));
            hits.push(hit);
        }
        hits
    }
}

// ---------------------------------------------------------------------------
// Patterns
// ---------------------------------------------------------------------------

static WOLF_CARD: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"(?s)<article class="wolf-card">(.*?)</article>"#).expect("regex"));
static WOLF_MAIN: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?s)class="wolf-card-main" href="([^"]+)"[^>]*>(.*?)</a>"#).expect("regex")
});
static WOLF_FILE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"(?s)<li class="wolf-card-file">(.*?)</li>"#).expect("regex"));
static WOLF_QUALITY: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"(?s)<strong>(.*?)</strong>"#).expect("regex"));
static WOLF_SIZE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"(?s)class="wolf-card-size">\s*([^<]*)<"#).expect("regex"));

static WP_ROW: Lazy<Regex> = Lazy::new(|| Regex::new(r#"(?s)<tr[^>]*>(.*?)</tr>"#).expect("regex"));
static WP_CELL: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"(?s)<td[^>]*>(.*?)</td>"#).expect("regex"));
static TORRENT_HREF: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"(?is)href="([^"]+\.torrent[^"]*)""#).expect("regex"));
static MAGNET_HREF: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"(?is)href="(magnet:\?[^"]+)""#).expect("regex"));

static MEJOR_ANCHOR: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r#"(?s)<a href=['"]([^'"]+)['"] class="text-decoration-none">([^<]*)</a>\s*<span>\(([^)]*)\)"#,
    )
    .expect("regex")
});

static ELITE_CARD: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"(?s)<li>\s*(.*?)</li>"#).expect("regex"));
static ELITE_NAME: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"(?s)<a class=nombre href="([^"]+)"[^>]*>(.*?)</a>"#).expect("regex")
});
static ELITE_SIZE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"(?s)<span class=dig1>\s*([^<]*)</span>"#).expect("regex"));

static CINE_CARD: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r#"(?s)<a href="([^"]+/(?:ver-pelicula|ver-serie)/[^"]+)"><div class="home_post_content">\s*<div class="in_title">([^<]*)</div>"#,
    )
    .expect("regex")
});

static SK_HIT: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r#"(?is)id=([a-f0-9]{32,40})".*?<br>\s*(.*?)</a>\s*<br>\s*Velkost\s*([^|<]+)\|\s*Pridany\s*\d{2}/\d{2}/\d{4}<br>\s*Odosielaju\s*:\s*(\d+)<br>\s*Stahuju\s*:\s*(\d+)"#,
    )
    .expect("regex")
});

#[cfg(test)]
mod tests {
    use super::*;

    // Trimmed from the live pages (`matrix` search), 2026-11-11. Long image and
    // data-URI attributes were shortened; element structure is unmodified.

    const WOLFMAX4K_FIXTURE: &str = r##"
<article class="wolf-card">
  <a class="wolf-card-poster" href="/pelicula/b8r7m6" tabindex="-1" aria-hidden="true">
    <img alt="Matrix" width="120" height="165">
  </a>
  <div class="wolf-card-content">
    <h3 class="wolf-card-title"><a class="wolf-card-main" href="/pelicula/b8r7m6" aria-label="Ver ficha: Matrix">Matrix</a></h3>
    <p class="wolf-card-meta"><span>1999</span><span>Acción</span></p>
  </div>
  <ul class="wolf-card-files" aria-label="Archivos de Matrix">
    <li class="wolf-card-file">
      <a class="wolf-card-format" href="/pelicula/b8r7m6"><strong>4K</strong></a>
      <span class="wolf-card-size">56,19 GB</span>
      <button type="button" class="protected-download wolf-card-download" data-content-code="b8r7m6">Descargar</button>
    </li>
  </ul>
</article>
<article class="wolf-card">
  <a class="wolf-card-poster" href="/pelicula/b8ttva" tabindex="-1" aria-hidden="true">
    <img alt="Matrix Reloaded" width="120" height="165">
  </a>
  <div class="wolf-card-content">
    <h3 class="wolf-card-title"><a class="wolf-card-main" href="/pelicula/b8ttva" aria-label="Ver ficha: Matrix Reloaded">Matrix Reloaded</a></h3>
  </div>
  <ul class="wolf-card-files" aria-label="Archivos de Matrix Reloaded">
    <li class="wolf-card-file">
      <a class="wolf-card-format" href="/pelicula/b8ttva"><strong>4K</strong></a>
      <span class="wolf-card-size">74,43 GB</span>
    </li>
  </ul>
</article>
"##;

    const GRANTORRENT_FIXTURE: &str = r##"[{"id":14554,"link":"https://grantorrent.foo/matrix-revolutions/","title":{"rendered":"Matrix Revolutions"},"content":{"rendered":"<table class=\"demo\"><tbody><tr class=\"lol\"><td><img src=\"icono_espaniol.png\" title=\"Español (Castellano)\"></td><td>HDRip</td><td>2.19 Gb.</td><td><a class=\"link\" href=\"https://dl.grantorrent.wf/torrents/peliculas/matrix-revolution-xvid-ac3-hdrip.torrent\">Click Aquí</a></td></tr><tr class=\"lol\"><td><img src=\"icono_espaniol.png\"></td><td>MicroHD-1080p*</td><td>15.0 Gb.</td><td><a class=\"link\" href=\"https://dl.grantorrent.wf/torrents/peliculas/trilogia-matrix-microhd-1080.torrent\">Click Aquí</a></td></tr></tbody></table>"}}]"##;

    const MEJORTORRENT_FIXTURE: &str = r##"
<div class="card-body">
  <h1 class="display-4">Resultados</h1>
  <p class="lead">Se han encontrado <b>38</b> resultados.</p>
  <p>
    <a href='https://mejortorrent.me/matrix-resurrections-2/' class="text-decoration-none">Matrix Resurrections</a>
    <span>(BluRay-720p)</a></span>
    <span class="badge badge-primary float-right">Peliculas</span>
  </p>
  <p>
    <a href='https://mejortorrent.me/matrix-4k-hdr-bdremux-1080p/' class="text-decoration-none">Matrix (4K-HDR) [BDremux-1080p]</a>
    <span>(BDremux-1080p)</a></span>
    <span class="badge badge-primary float-right">Peliculas HD</span>
  </p>
</div>
"##;

    const ELITETORRENT_FIXTURE: &str = r##"
<ul class="miniboxs miniboxs-ficha">
<li>
  <div class=imagen>
    <a href="https://www.elitetorrent.com/peliculas/matrix-resurrections/" title="Matrix Resurrections" alt="Matrix Resurrections">
      <img class="brighten lazyed" src="lazy_placeholder.gif" border=0 title="Matrix Resurrections" alt="Matrix Resurrections"/>
    </a>
    <span class="marca estreno" id=idiomacio><i>vose</i></span>
    <span class="marca estreno" style="right: 0px;"><i>HDTV</i></span>
    <div class=voto1 title="Peso de pelicula" style="background-color:rgb(98,170,0)"><span class=dig1>2.1GB</span></div>
  </div>
  <div class=meta>
    <a class=nombre href="https://www.elitetorrent.com/peliculas/matrix-resurrections/" title="Matrix Resurrections">Matrix Resurrections</a>
  </div>
</li>
<li>
  <div class=imagen>
    <a href="https://www.elitetorrent.com/peliculas/matrix-hdrip-bittorrent-hd-1/" title="Matrix (HDRip)" alt="Matrix (HDRip)">
      <img class="brighten lazyed" src="lazy_placeholder.gif" border=0 title="Matrix " alt="Matrix "/>
    </a>
    <span class="marca estreno" style="right: 0px;"><i>9.1</i></span>
    <div class=voto1 title="Peso de pelicula" style="background-color:rgb(98,170,0)"><span class=dig1>2 GBs</span></div>
  </div>
  <div class=meta>
    <a class=nombre href="https://www.elitetorrent.com/peliculas/matrix-hdrip-bittorrent-hd-1/" title="Matrix ">Matrix </a>
  </div>
</li>
</ul>
"##;

    const CINECALIDAD_FIXTURE: &str = r##"
<div id="archive-content" class="custom animation-2 items normal">
<article id="post-2862209" class="item movies" data-cf="!">
  <div class="poster custom">
    <div class="selt ">Película</div><div class="squal">Full HD</div>
    <img src="poster.jpg" loading="lazy" class="lazy" alt="Matrix recargado">
    <h3 class="hover_caption_caption" style="display: none;">
      <a href="https://www.cinecalidad.am/ver-pelicula/matrix-recargado/"><div class="home_post_content"><div class="in_title">Matrix recargado</div><p></p><p>2003</p><p class="custom_synop">Neo y sus aliados corren contra el tiempo antes de que las máquinas descubran la ciudad de Zion y la destruyan.</p></div>
      </a><div class="home_post_cat"><a aria-label="Acción" href="https://www.cinecalidad.am/genero-de-la-pelicula/accion/">Acción</a></div></h3><div class="rating">7.056</div>
    <a href="https://www.cinecalidad.am/ver-pelicula/matrix-recargado/"><div class="see play3"></div></a>
  </div>
</article>
<article id="post-2862208" class="item movies" data-cf="!">
  <div class="poster custom">
    <img src="poster.jpg" loading="lazy" class="lazy" alt="Matrix">
    <h3 class="hover_caption_caption" style="display: none;">
      <a href="https://www.cinecalidad.am/ver-pelicula/matrix/"><div class="home_post_content"><div class="in_title">Matrix</div><p></p><p>1999</p></div>
      </a></h3>
  </div>
</article>
</div>
"##;

    const HACKTORRENT_FIXTURE: &str = r##"{"results":[{"id":5058,"slug":"matrix","title":"Matrix","overview":"Un hacker informático aprende de misteriosos rebeldes la verdadera naturaleza de su realidad.","original_title":"The Matrix","years":"1999-03-31","year":"1999","type":"pelicula","language":"Castellano"},{"id":5059,"slug":"matrix-recargado","title":"Matrix recargado","years":"2003-05-15","year":"2003","type":"pelicula"}],"total":6,"pages":1}"##;

    const SKTORRENT_FIXTURE: &str = r##"
<div style="display: inline-block; overflow-wrap: break-word;">
<A HREF="details.php?name=Drop-Sága-Sněží!-The-Drop-A-Snowfall-Saga-S01E02-Street-Matrix-3139312e3130382e3233372e3137392d31&id=88bcb71d5217ff98240ce747629cffc13264ecf6" title="Stiahni si Seriál Drop: Sága Sněží! / The Drop: A Snowfall Saga S01E02 - Street Matrix (2026)(CZ/EN)[2160p][HDR10+/DV][HEVC] = CSFD 50%">
    <img class="lozad" data-src="https://cdn.sktorrent.eu/obrazky/88bcb71d5217ff98240ce747629cffc13264ecf6.jpg" border="0" alt="Stiahni si Seriál"><br>Drop: Sága Sněží! / The Drop: A Snowfall Saga S01E02 - Street Matrix (2026)(CZ/EN)[2160p][HDR10+/DV][HEVC] = CSFD 50%</A>

<br>Velkost 4.3 GB | Pridany 20/10/2026<br>
Odosielaju : 1<br>
Stahuju : 0
</div>
"##;

    /// A fixture row must be actionable: a magnet, a `.torrent` URL or a detail
    /// page the debrid flow can resolve. A name is mandatory.
    fn assert_usable(hits: &[EngineHit], engine: &str) {
        assert!(!hits.is_empty(), "{engine}: fixture produced no hits");
        let hit = &hits[0];
        assert_eq!(hit.engine, engine, "{engine}: wrong engine id on the row");
        assert!(!hit.name.trim().is_empty(), "{engine}: empty name");
        assert!(
            hit.magnet.is_some() || hit.torrent_url.is_some() || hit.detail_url.is_some(),
            "{engine}: row carries no magnet, torrent or detail URL"
        );
    }

    #[test]
    fn registers_the_seven_latino_engines() {
        let ids: Vec<&str> = engines().iter().map(|engine| engine.id()).collect();
        assert_eq!(
            ids,
            vec![
                "wolfmax4k",
                "grantorrent",
                "mejortorrent",
                "elitetorrent",
                "cinecalidad",
                "hacktorrent",
                "sktorrent",
            ]
        );
    }

    #[test]
    fn wolfmax4k_parses_the_live_search_cards() {
        let hits = Wolfmax4k.parse(WOLFMAX4K_FIXTURE);
        assert_usable(&hits, "wolfmax4k");
        assert_eq!(hits.len(), 2, "one hit per card");
        assert_eq!(hits[0].name, "Matrix [4K]");
        assert_eq!(hits[0].size_bytes, parse_size("56,19 GB"));
        assert_eq!(
            hits[0].detail_url.as_deref(),
            Some("https://wolfmax4k.com/pelicula/b8r7m6")
        );
        assert!(hits[0].magnet.is_none(), "the card exposes no info hash");
    }

    #[test]
    fn grantorrent_parses_wordpress_pages_with_torrent_links() {
        let hits = GranTorrent.parse(GRANTORRENT_FIXTURE);
        assert_usable(&hits, "grantorrent");
        assert_eq!(hits.len(), 2, "one hit per table row");
        assert_eq!(hits[0].name, "Matrix Revolutions [HDRip]");
        assert_eq!(hits[0].size_bytes, parse_size("2.19 Gb."));
        assert_eq!(
            hits[0].torrent_url.as_deref(),
            Some(
                "https://dl.grantorrent.wf/torrents/peliculas/matrix-revolution-xvid-ac3-hdrip.torrent"
            )
        );
        assert_eq!(
            hits[0].detail_url.as_deref(),
            Some("https://grantorrent.foo/matrix-revolutions/")
        );
    }

    #[test]
    fn mejortorrent_parses_the_live_search_results() {
        let hits = MejorTorrent.parse(MEJORTORRENT_FIXTURE);
        assert_usable(&hits, "mejortorrent");
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].name, "Matrix Resurrections [BluRay-720p]");
        assert_eq!(
            hits[0].detail_url.as_deref(),
            Some("https://mejortorrent.me/matrix-resurrections-2/")
        );
    }

    #[test]
    fn mejortorrent_keeps_the_plugin_wordpress_branch() {
        // Reconstructed from the Python plugin: a WP REST page whose content
        // embeds a magnet (this branch is dead on the live site, kept for API
        // rollback).
        let body = r##"[{"id":1,"link":"https://www.mejortorrent.me/matrix/","title":{"rendered":"Matrix"},"content":{"rendered":"<p><a href=\"magnet:?xt=urn:btih:7297b0044eff44f2d8b89da893536ad7beed8e02\">Magnet</a></p>"}}]"##;
        let hits = MejorTorrent.parse(body);
        assert_usable(&hits, "mejortorrent");
        assert!(
            hits[0]
                .magnet
                .as_deref()
                .is_some_and(|magnet| magnet.contains("7297b0044eff44f2d8b89da893536ad7beed8e02")),
            "the info hash is normalised into a magnet"
        );
    }

    #[test]
    fn elitetorrent_parses_the_live_search_page() {
        let hits = EliteTorrent.parse(ELITETORRENT_FIXTURE);
        assert_usable(&hits, "elitetorrent");
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].name, "Matrix Resurrections");
        assert_eq!(hits[0].size_bytes, parse_size("2.1GB"));
        assert_eq!(
            hits[0].detail_url.as_deref(),
            Some("https://www.elitetorrent.com/peliculas/matrix-resurrections/")
        );
    }

    #[test]
    fn cinecalidad_parses_the_live_search_page() {
        let hits = Cinecalidad.parse(CINECALIDAD_FIXTURE);
        assert_usable(&hits, "cinecalidad");
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].name, "Matrix recargado");
        assert_eq!(
            hits[0].detail_url.as_deref(),
            Some("https://www.cinecalidad.am/ver-pelicula/matrix-recargado/")
        );
        assert!(hits[0].magnet.is_none(), "never fabricate a hash");
    }

    #[test]
    fn hacktorrent_parses_the_live_json_search() {
        let hits = HackTorrent.parse(HACKTORRENT_FIXTURE);
        assert_usable(&hits, "hacktorrent");
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].name, "Matrix");
        assert_eq!(
            hits[0].detail_url.as_deref(),
            Some("https://hacktorrent.cc/matrix")
        );
    }

    #[test]
    fn sktorrent_parses_the_live_listing_into_magnets() {
        let hits = SkTorrent.parse(SKTORRENT_FIXTURE);
        assert_usable(&hits, "sktorrent");
        assert_eq!(hits.len(), 1);
        assert!(hits[0].name.contains("Street Matrix"));
        assert_eq!(hits[0].size_bytes, parse_size("4.3 GB"));
        assert_eq!(hits[0].seeds, Some(1));
        assert_eq!(hits[0].peers, Some(0));
        assert!(
            hits[0]
                .magnet
                .as_deref()
                .is_some_and(|magnet| magnet.contains("88bcb71d5217ff98240ce747629cffc13264ecf6")),
            "the 40-char info hash becomes the magnet"
        );
        assert_eq!(
            hits[0].detail_url.as_deref(),
            Some(
                "https://sktorrent.eu/torrent/details.php?id=88bcb71d5217ff98240ce747629cffc13264ecf6"
            )
        );
    }

    #[test]
    fn no_engine_panics_on_junk() {
        let junk = [
            "",
            "   ",
            "<html><body>no results</body></html>",
            "null",
            "{",
            "[",
            "<article class=\"wolf-card\">",
            "<li>",
            "<A HREF=\"details.php?name=x&id=zzz\">",
        ];
        for engine in engines() {
            for body in junk {
                assert!(
                    engine.parse(body).is_empty(),
                    "{} accepted junk: {body:?}",
                    engine.id()
                );
            }
        }
    }

    /// Live smoke test; skipped by default because the trackers rate-limit and
    /// change domains. Run with `cargo test --lib -- --ignored`.
    #[tokio::test]
    #[ignore = "network access: queries the live trackers"]
    async fn live_sites_still_parse() {
        let client = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(25))
            .build()
            .expect("http client");
        let mut failures = Vec::new();
        for engine in engines() {
            let url = engine.search_url("matrix");
            let parsed = match client
                .get(&url)
                .header(
                    "User-Agent",
                    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
                     (KHTML, like Gecko) Chrome/122.0 Safari/537.36 TorDownloader-PRO/1.0",
                )
                .send()
                .await
            {
                Ok(response) => {
                    let body = response.text().await.unwrap_or_default();
                    engine.parse(&body).len()
                }
                Err(_) => 0,
            };
            if parsed == 0 {
                failures.push(engine.id().to_string());
            }
        }
        assert!(failures.is_empty(), "engines with no hits: {failures:?}");
    }
}
