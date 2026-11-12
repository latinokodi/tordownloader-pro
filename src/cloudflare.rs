//! Cloudflare challenge handling for the scrapers.
//!
//! The Electron build needed a separate headless browser service. Here the
//! desktop shell already ships WebView2, so the core only needs a hook: it
//! detects a challenge, asks the installed [`ChallengeSolver`] for the
//! `cf_clearance` cookie, caches it per host, and retries the request once.
//!
//! The core never depends on Tauri: the solver is installed at startup by
//! `src-tauri/src/cloudflare.rs` through [`install_solver`].

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime};

use async_trait::async_trait;
use once_cell::sync::Lazy;
use reqwest::header::{ACCEPT, ACCEPT_LANGUAGE, COOKIE, HeaderMap, USER_AGENT};
use url::Url;

use crate::error::{AppError, Result};

/// How long a solved `cf_clearance` cookie is reused before a fresh solve.
pub const DEFAULT_COOKIE_TTL: Duration = Duration::from_secs(30 * 60);

/// Browser-like UA shared by the scraper requests and the challenge retry.
///
/// The Electron build already identified itself as Chrome, which is what the
/// sites' parsers expect. Cloudflare may bind `cf_clearance` to the WebView2
/// UA; see the module docs in `src-tauri/src/cloudflare.rs` for that caveat.
pub const BROWSER_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
     (KHTML, like Gecko) Chrome/122.0.0.0 Safari/537.36";

/// Status codes Cloudflare uses for an interactive challenge.
const CHALLENGE_STATUSES: [u16; 3] = [403, 429, 503];

/// Markers present in every Cloudflare interstitial we have seen.
const CHALLENGE_MARKERS: [&str; 5] = [
    "Just a moment",
    "cf-challenge",
    "_cf_chl_opt",
    "Attention Required",
    "cf-browser-verification",
];

/// `true` when a response is a Cloudflare challenge, not real content.
///
/// Any of the three signals is enough: the `cf-mitigated: challenge` header,
/// a body marker, or one of the challenge status codes. Status alone is
/// deliberately accepted: a blocked request is worth one solve attempt, and
/// the caller bounds how long that may take.
pub fn is_challenge(status: u16, headers: &HeaderMap, body: &str) -> bool {
    let mitigated = headers
        .get("cf-mitigated")
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| value.trim().eq_ignore_ascii_case("challenge"));
    if mitigated {
        return true;
    }
    if CHALLENGE_MARKERS
        .iter()
        .any(|marker| body.contains(*marker))
    {
        return true;
    }
    CHALLENGE_STATUSES.contains(&status)
}

/// Cookies solved for one host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CookieSet {
    pub host: String,
    /// Ready-to-send `Cookie:` header value (`cf_clearance=…; __cf_bm=…`).
    pub cookie: String,
    /// `None` means "no expiry" (rare; used when the TTL overflows).
    pub expires: Option<SystemTime>,
}

impl CookieSet {
    /// `true` once the cookie must not be reused.
    pub fn is_expired(&self, now: SystemTime) -> bool {
        matches!(self.expires, Some(expires) if expires <= now)
    }

    /// Time left before a new solve is needed.
    pub fn remaining(&self, now: SystemTime) -> Option<Duration> {
        self.expires
            .and_then(|expires| expires.duration_since(now).ok())
    }
}

static CACHE: Lazy<Mutex<HashMap<String, CookieSet>>> = Lazy::new(|| Mutex::new(HashMap::new()));

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn normalise_host(host: &str) -> String {
    host.trim().trim_matches('.').to_ascii_lowercase()
}

/// Host of an absolute URL, lowercased and without a port.
pub fn host_from_url(url: &str) -> Result<String> {
    let parsed = Url::parse(url)
        .map_err(|error| AppError::Validation(format!("URL inválida para Cloudflare: {error}")))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(AppError::Validation(format!(
            "solo se resuelven desafíos de Cloudflare para http(s), no «{}»",
            parsed.scheme()
        )));
    }
    parsed
        .host_str()
        .map(normalise_host)
        .filter(|host| !host.is_empty())
        .ok_or_else(|| AppError::Validation("la URL no tiene host".to_string()))
}

/// Store a solved cookie for `host` until `ttl` elapses.
pub fn store(host: &str, cookie: &str, ttl: Duration) {
    let host = normalise_host(host);
    let cookie = cookie.trim();
    if host.is_empty() || cookie.is_empty() {
        return;
    }
    let expires = SystemTime::now().checked_add(ttl);
    let entry = CookieSet {
        host: host.clone(),
        cookie: cookie.to_string(),
        expires,
    };
    lock(&CACHE).insert(host, entry);
}

/// Cached `Cookie:` header value for `host`, dropping expired entries.
pub fn cookies_for(host: &str) -> Option<String> {
    let host = normalise_host(host);
    let now = SystemTime::now();
    let mut cache = lock(&CACHE);
    cache.retain(|_, entry| !entry.is_expired(now));
    cache.get(&host).map(|entry| entry.cookie.clone())
}

/// Hosts with a live cookie. Values never leave the process.
pub fn cached_hosts() -> Vec<String> {
    let now = SystemTime::now();
    let mut cache = lock(&CACHE);
    cache.retain(|_, entry| !entry.is_expired(now));
    let mut hosts: Vec<String> = cache.keys().cloned().collect();
    hosts.sort();
    hosts
}

/// Drop every cached cookie (tests, and a manual "olvidar verificación").
pub fn clear_cache() {
    lock(&CACHE).clear();
}

/// Anything that can produce a `Cookie:` header for a challenged page.
///
/// Implemented by the Tauri shell with a hidden WebView2 window; the core only
/// sees this trait so it can be unit-tested with a fake.
#[async_trait]
pub trait ChallengeSolver: Send + Sync {
    /// Solve the challenge at `url`; returns a ready `Cookie:` header value.
    async fn solve(&self, url: &str) -> Result<String>;
}

static SOLVER: Lazy<Mutex<Option<Arc<dyn ChallengeSolver>>>> = Lazy::new(|| Mutex::new(None));

/// Install the process-wide solver (called once from the Tauri `setup`).
pub fn install_solver(solver: Arc<dyn ChallengeSolver>) {
    *lock(&SOLVER) = Some(solver);
}

/// The installed solver, if the shell registered one.
pub fn solver() -> Option<Arc<dyn ChallengeSolver>> {
    lock(&SOLVER).clone()
}

#[cfg(test)]
pub(crate) fn clear_solver() {
    *lock(&SOLVER) = None;
}

/// GET `url`, solving a Cloudflare challenge once when one is detected.
///
/// 1. attach the cached cookie for the host, if any;
/// 2. GET; if the answer is not a challenge, return it;
/// 3. otherwise solve through the installed solver, cache the cookie, retry once;
/// 4. return the body or a typed [`AppError`].
///
/// The solver is user-driven (a visible window), so it is *not* bounded by the
/// HTTP timeout. Use [`fetch_with_timeout`] from the scrapers to keep the
/// network latency bounded while a human completes the challenge.
pub async fn fetch(client: &reqwest::Client, url: &str) -> Result<String> {
    fetch_inner(client, url, None).await
}

/// Like [`fetch`], but each HTTP request is bounded by `request_timeout`.
///
/// The wait for the human verification is deliberately excluded: the solver
/// owns its own deadline.
pub async fn fetch_with_timeout(
    client: &reqwest::Client,
    url: &str,
    request_timeout: Duration,
) -> Result<String> {
    fetch_inner(client, url, Some(request_timeout)).await
}

async fn fetch_inner(
    client: &reqwest::Client,
    url: &str,
    request_timeout: Option<Duration>,
) -> Result<String> {
    let host = host_from_url(url)?;
    let cached = cookies_for(&host);
    let (status, headers, body) =
        browser_get_timed(client, url, cached.as_deref(), request_timeout).await?;

    if !is_challenge(status.as_u16(), &headers, &body) {
        return finish(status, body);
    }

    let Some(solver) = solver() else {
        return Err(AppError::Validation(format!(
            "Cloudflare pidió verificación en {host} y no hay solucionador de WebView disponible"
        )));
    };

    let solved = solver.solve(url).await?;
    let solved = solved.trim();
    if solved.is_empty() {
        return Err(AppError::Validation(format!(
            "Cloudflare pidió verificación en {host} y no devolvió cookies"
        )));
    }
    store(&host, solved, DEFAULT_COOKIE_TTL);

    let (retry_status, retry_headers, retry_body) =
        browser_get_timed(client, url, Some(solved), request_timeout).await?;
    if is_challenge(retry_status.as_u16(), &retry_headers, &retry_body) {
        return Err(AppError::Validation(format!(
            "Cloudflare sigue bloqueando {host} después de la verificación"
        )));
    }
    finish(retry_status, retry_body)
}

fn finish(status: reqwest::StatusCode, body: String) -> Result<String> {
    if status.is_success() {
        Ok(body)
    } else {
        Err(crate::http::api_error("engine", status.as_u16(), &body))
    }
}

async fn browser_get(
    client: &reqwest::Client,
    url: &str,
    cookie: Option<&str>,
) -> Result<(reqwest::StatusCode, HeaderMap, String)> {
    let mut request = client
        .get(url)
        .header(USER_AGENT, BROWSER_USER_AGENT)
        .header(
            ACCEPT,
            "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
        )
        .header(ACCEPT_LANGUAGE, "es-ES,es;q=0.9,en;q=0.8");
    if let Some(cookie) = cookie {
        request = request.header(COOKIE, cookie);
    }
    let response = request.send().await.map_err(AppError::Http)?;
    let status = response.status();
    let headers = response.headers().clone();
    let body = response.text().await.map_err(AppError::Http)?;
    Ok((status, headers, body))
}

/// [`browser_get`] with an optional per-request deadline.
///
/// Only the HTTP call is bounded; waiting for a human to complete a challenge is
/// not (the solver owns that deadline).
async fn browser_get_timed(
    client: &reqwest::Client,
    url: &str,
    cookie: Option<&str>,
    request_timeout: Option<Duration>,
) -> Result<(reqwest::StatusCode, HeaderMap, String)> {
    let Some(limit) = request_timeout else {
        return browser_get(client, url, cookie).await;
    };
    tokio::time::timeout(limit, browser_get(client, url, cookie))
        .await
        .map_err(|_| {
            AppError::Validation(format!(
                "la petición a {url} superó el tiempo límite de {} s",
                limit.as_secs()
            ))
        })?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    /// The solver and cookie cache are process-wide; serialize the tests that
    /// touch them so a fake solver never leaks into another test.
    static TEST_LOCK: Lazy<Mutex<()>> = Lazy::new(|| Mutex::new(()));

    fn guard() -> MutexGuard<'static, ()> {
        TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    struct FakeSolver {
        cookie: String,
        calls: AtomicUsize,
    }

    #[async_trait]
    impl ChallengeSolver for FakeSolver {
        async fn solve(&self, _url: &str) -> Result<String> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(self.cookie.clone())
        }
    }

    fn mitigated_headers(value: &'static str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert("cf-mitigated", value.parse().unwrap());
        headers
    }

    #[test]
    fn detects_js_challenge_markers() {
        let headers = HeaderMap::new();
        let body = r#"<html><head><title>Just a moment...</title></head>
            <body><script>window._cf_chl_opt = {cvId: '3'};</script></body></html>"#;
        assert!(is_challenge(403, &headers, body));
        assert!(is_challenge(200, &headers, body), "soft-block with 200");
        assert!(is_challenge(
            200,
            &headers,
            r#"<div id="cf-browser-verification"></div>"#
        ));
        assert!(is_challenge(
            200,
            &headers,
            "<title>Attention Required! | Cloudflare</title>"
        ));
        assert!(is_challenge(
            200,
            &headers,
            r#"<script src="/cdn-cgi/challenge-platform/cf-challenge"></script>"#
        ));
    }

    #[test]
    fn detects_cf_mitigated_header() {
        assert!(is_challenge(
            200,
            &mitigated_headers("challenge"),
            "<html>pagina normal</html>"
        ));
        assert!(is_challenge(204, &mitigated_headers("CHALLENGE"), ""));
        assert!(!is_challenge(
            200,
            &mitigated_headers("none"),
            "<html>pagina normal</html>"
        ));
    }

    #[test]
    fn plain_page_is_not_a_challenge() {
        assert!(!is_challenge(
            200,
            &HeaderMap::new(),
            "<html><body>Bienvenido a Nyaa</body></html>"
        ));
        assert!(!is_challenge(200, &HeaderMap::new(), ""));
        assert!(!is_challenge(
            404,
            &HeaderMap::new(),
            "<html>no existe</html>"
        ));
    }

    #[test]
    fn challenge_status_alone_is_accepted() {
        assert!(is_challenge(403, &HeaderMap::new(), ""));
        assert!(is_challenge(429, &HeaderMap::new(), ""));
        assert!(is_challenge(503, &HeaderMap::new(), ""));
        assert!(!is_challenge(500, &HeaderMap::new(), ""));
    }

    #[test]
    fn cookie_cache_round_trip_and_expiry() {
        let _guard = guard();
        clear_cache();

        store("Example.COM", "cf_clearance=abc", Duration::from_secs(60));
        assert_eq!(
            cookies_for("example.com").as_deref(),
            Some("cf_clearance=abc")
        );
        assert_eq!(cached_hosts(), vec!["example.com".to_string()]);

        store("viejo.test", "cf_clearance=old", Duration::ZERO);
        assert_eq!(cookies_for("viejo.test"), None);
        assert!(!cached_hosts().contains(&"viejo.test".to_string()));

        clear_cache();
        assert_eq!(cookies_for("example.com"), None);
    }

    #[test]
    fn empty_values_are_ignored() {
        let _guard = guard();
        clear_cache();
        store("", "cf_clearance=abc", Duration::from_secs(60));
        store("example.com", "   ", Duration::from_secs(60));
        assert!(cached_hosts().is_empty());
    }

    #[test]
    fn expired_entry_reports_remaining() {
        let now = SystemTime::now();
        let stale = CookieSet {
            host: "example.com".into(),
            cookie: "x=1".into(),
            expires: Some(now - Duration::from_secs(1)),
        };
        assert!(stale.is_expired(now));
        assert_eq!(stale.remaining(now), None);

        let fresh = CookieSet {
            expires: Some(now + Duration::from_secs(30)),
            ..stale
        };
        assert!(!fresh.is_expired(now));
        assert!(fresh.remaining(now).is_some());
    }

    #[test]
    fn host_from_url_requires_http() {
        assert_eq!(
            host_from_url("https://www.1337x.to/search/a/1/").unwrap(),
            "www.1337x.to"
        );
        assert!(host_from_url("magnet:?xt=urn:btih:abc").is_err());
        assert!(host_from_url("no es una url").is_err());
    }

    /// One request at a time: 403 challenge unless the request carries the
    /// solved cookie, then 200.
    async fn spawn_challenge_server() -> (String, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let requests = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&requests);
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let counter = Arc::clone(&counter);
                tokio::spawn(async move {
                    let mut buffer = vec![0u8; 8192];
                    let mut read = 0usize;
                    while read < buffer.len() {
                        match socket.read(&mut buffer[read..]).await {
                            Ok(0) => break,
                            Ok(count) => {
                                read += count;
                                if buffer[..read]
                                    .windows(4)
                                    .any(|window| window == b"\r\n\r\n")
                                {
                                    break;
                                }
                            }
                            Err(_) => return,
                        }
                    }
                    counter.fetch_add(1, Ordering::SeqCst);
                    let request = String::from_utf8_lossy(&buffer[..read]).to_ascii_lowercase();
                    let solved = request.contains("cookie:") && request.contains("cf_clearance=");
                    let response = if solved {
                        http_response("200 OK", "hola mundo")
                    } else {
                        http_response(
                            "403 Forbidden",
                            "<html><title>Just a moment...</title><script>window._cf_chl_opt={}</script></html>",
                        )
                    };
                    let _ = socket.write_all(response.as_bytes()).await;
                    let _ = socket.shutdown().await;
                });
            }
        });
        (format!("http://{address}/buscar"), requests)
    }

    fn http_response(status: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    #[tokio::test]
    // These two tests intentionally serialize on a std Mutex to protect the
    // process-wide cache/solver; the suite runs single-threaded (see
    // .cargo/config.toml), so holding the guard across awaits is deliberate.
    #[allow(clippy::await_holding_lock)]
    async fn challenge_without_solver_reports_cloudflare() {
        let _guard = guard();
        clear_cache();
        clear_solver();
        let (url, _requests) = spawn_challenge_server().await;
        let client = crate::http::build_client_no_proxy().unwrap();

        let error = fetch(&client, &url).await.unwrap_err().to_string();
        let message = error.to_lowercase();
        assert!(message.contains("cloudflare"), "{error}");
        assert!(message.contains("verificación"), "{error}");
        assert!(message.contains("solucionador"), "{error}");
    }

    #[tokio::test]
    // These two tests intentionally serialize on a std Mutex to protect the
    // process-wide cache/solver; the suite runs single-threaded (see
    // .cargo/config.toml), so holding the guard across awaits is deliberate.
    #[allow(clippy::await_holding_lock)]
    async fn solves_challenge_once_and_reuses_the_cookie() {
        let _guard = guard();
        clear_cache();
        clear_solver();
        let (url, requests) = spawn_challenge_server().await;
        let fake = Arc::new(FakeSolver {
            cookie: "cf_clearance=abc; __cf_bm=1".to_string(),
            calls: AtomicUsize::new(0),
        });
        install_solver(fake.clone());
        let client = crate::http::build_client_no_proxy().unwrap();

        assert_eq!(fetch(&client, &url).await.unwrap(), "hola mundo");
        assert_eq!(fake.calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            cookies_for("127.0.0.1").as_deref(),
            Some("cf_clearance=abc; __cf_bm=1")
        );

        // Second fetch: cached cookie, no challenge, no extra solve.
        assert_eq!(fetch(&client, &url).await.unwrap(), "hola mundo");
        assert_eq!(fake.calls.load(Ordering::SeqCst), 1);
        assert_eq!(requests.load(Ordering::SeqCst), 3);

        clear_solver();
        clear_cache();
    }
}
