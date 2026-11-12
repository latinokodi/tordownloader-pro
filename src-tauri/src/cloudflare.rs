//! WebView2-backed Cloudflare solver.
//!
//! The core crate detects a challenge and asks the installed
//! [`ChallengeSolver`] for the `cf_clearance` cookie. This module answers that
//! call with a **hidden-but-real** Tauri window: WebView2 runs the challenge
//! JavaScript, then we read the cookies from the same profile the app already
//! uses and hand the `Cookie:` header back to the core.
//!
//! One solve per host at a time; the window is always closed (RAII) — including
//! when the caller's timeout cancels the future.

use std::collections::HashSet;
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use tordownloader_pro::cloudflare::ChallengeSolver;
use tordownloader_pro::error::{AppError, Result};
use tordownloader_pro::http::{Sleeper, TokioSleeper};

/// How often the WebView cookie store is polled while the challenge runs.
const POLL_INTERVAL: Duration = Duration::from_millis(400);
/// A managed challenge normally settles in a couple of seconds; cap the wait.
const SOLVE_TIMEOUT: Duration = Duration::from_secs(25);
/// Window title shown when WebView2 refuses to render offscreen.
const WINDOW_TITLE: &str = "Verificación";

/// Solver installed in the core at startup by `main::setup`.
pub struct WebViewSolver {
    app: AppHandle,
    /// Hosts currently being solved (rate-limit: one window per host).
    busy: Mutex<HashSet<String>>,
}

impl WebViewSolver {
    pub fn new(app: AppHandle) -> Self {
        Self {
            app,
            busy: Mutex::new(HashSet::new()),
        }
    }

    /// Opens the verification window: hidden first, visible as fallback.
    fn open_window(&self, label: &str, url: tauri::Url) -> Result<WebviewWindow> {
        let build = |visible: bool| {
            WebviewWindowBuilder::new(&self.app, label, WebviewUrl::External(url.clone()))
                .title(WINDOW_TITLE)
                .inner_size(480.0, 640.0)
                .visible(visible)
                .build()
        };
        match build(false) {
            Ok(window) => Ok(window),
            Err(error) => {
                tracing::warn!(
                    %error,
                    "WebView2 rechazó la ventana oculta; se reintenta visible"
                );
                build(true).map_err(|error| {
                    AppError::Validation(format!(
                        "no se pudo abrir la ventana de verificación de Cloudflare: {error}"
                    ))
                })
            }
        }
    }

    async fn solve_inner(&self, url: &str) -> Result<String> {
        let parsed = tauri::Url::parse(url).map_err(|error| {
            AppError::Validation(format!(
                "URL inválida para la verificación de Cloudflare: {error}"
            ))
        })?;
        let host = parsed
            .host_str()
            .map(|host| host.to_ascii_lowercase())
            .filter(|host| !host.is_empty())
            .ok_or_else(|| {
                AppError::Validation("la URL de verificación no tiene host".to_string())
            })?;

        let _busy = BusyGuard::acquire(&self.busy, host.clone())?;
        let label = format!(
            "cf-verificacion-{}",
            NEXT_LABEL.fetch_add(1, Ordering::Relaxed)
        );
        let window = self.open_window(&label, parsed)?;
        // Closes the window on every exit path, including future cancellation.
        let _window = WindowGuard(Some(window.clone()));

        let deadline = Instant::now() + SOLVE_TIMEOUT;
        loop {
            if Instant::now() >= deadline {
                return Err(AppError::Validation(format!(
                    "no se pudo resolver el desafío de Cloudflare en {host} (tiempo agotado)"
                )));
            }
            TokioSleeper.sleep(POLL_INTERVAL).await;
            match window.cookies() {
                Ok(cookies) => {
                    if let Some(header) = cookie_header(&cookies, &host) {
                        tracing::debug!(%host, "desafío de Cloudflare resuelto");
                        return Ok(header);
                    }
                }
                Err(error) => {
                    tracing::debug!(%host, %error, "no se pudieron leer las cookies del WebView");
                }
            }
        }
    }
}

/// `Result`-returning boxed future: the exact shape `#[async_trait]` generates
/// for the core trait. Written by hand because this crate does not depend on
/// `async-trait` (the macro lives in the core crate only).
type SolveFuture<'a> = Pin<Box<dyn std::future::Future<Output = Result<String>> + Send + 'a>>;

impl ChallengeSolver for WebViewSolver {
    fn solve<'life0, 'life1, 'async_trait>(
        &'life0 self,
        url: &'life1 str,
    ) -> SolveFuture<'async_trait>
    where
        'life0: 'async_trait,
        'life1: 'async_trait,
        Self: 'async_trait,
    {
        Box::pin(self.solve_inner(url))
    }
}

/// Status for the `cloudflare_status` command: no cookie values ever cross the
/// bridge, only whether a solver exists and which hosts are cached.
#[derive(Debug, Serialize)]
pub struct CloudflareStatus {
    pub solver_installed: bool,
    pub cached_hosts: Vec<String>,
}

pub fn status() -> CloudflareStatus {
    CloudflareStatus {
        solver_installed: tordownloader_pro::cloudflare::solver().is_some(),
        cached_hosts: tordownloader_pro::cloudflare::cached_hosts(),
    }
}

static NEXT_LABEL: AtomicU64 = AtomicU64::new(0);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Cookie header from the WebView store, restricted to `host`.
fn cookie_header(cookies: &[tauri::webview::Cookie<'static>], host: &str) -> Option<String> {
    let mut pairs: Vec<String> = Vec::new();
    let mut has_challenge_cookie = false;
    for cookie in cookies {
        if !domain_matches(host, cookie.domain()) {
            continue;
        }
        let name = cookie.name();
        if name == "cf_clearance" || name == "__cf_bm" {
            has_challenge_cookie = true;
        }
        pairs.push(format!("{name}={}", cookie.value()));
    }
    has_challenge_cookie.then(|| pairs.join("; "))
}

fn domain_matches(host: &str, domain: Option<&str>) -> bool {
    let Some(domain) = domain else {
        // Host-only cookies do not report a domain; they belong to the URL we
        // just navigated to, so include them.
        return true;
    };
    let domain = domain.trim_start_matches('.').to_ascii_lowercase();
    let host = host.to_ascii_lowercase();
    host == domain || host.ends_with(&format!(".{domain}"))
}

/// One solve per host at a time; released on drop (success, error, cancel).
struct BusyGuard<'a> {
    busy: &'a Mutex<HashSet<String>>,
    host: String,
}

impl<'a> BusyGuard<'a> {
    fn acquire(busy: &'a Mutex<HashSet<String>>, host: String) -> Result<Self> {
        {
            let mut set = lock(busy);
            if !set.insert(host.clone()) {
                return Err(AppError::Validation(format!(
                    "ya hay una verificación de Cloudflare en curso para {host}"
                )));
            }
        }
        Ok(Self { busy, host })
    }
}

impl Drop for BusyGuard<'_> {
    fn drop(&mut self) {
        lock(self.busy).remove(&self.host);
    }
}

/// Closes the verification window however the solve ends.
struct WindowGuard(Option<WebviewWindow>);

impl Drop for WindowGuard {
    fn drop(&mut self) {
        if let Some(window) = self.0.take() {
            if let Err(error) = window.close() {
                tracing::warn!(%error, "no se pudo cerrar la ventana de verificación");
            }
        }
    }
}
