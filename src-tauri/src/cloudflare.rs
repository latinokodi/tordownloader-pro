//! WebView2-backed Cloudflare solver — **user-driven**.
//!
//! The core crate detects a challenge and asks the installed
//! [`ChallengeSolver`] for the `cf_clearance` cookie. This module answers with a
//! **visible, non-modal** Tauri window: the person completes the challenge
//! (as in the Android app's bottom sheet), we poll the shared WebView2 cookie
//! store, then close the window and hand the `Cookie:` header back to the core
//! so the search continues on its own.
//!
//! UA binding: the window is created with `.user_agent(BROWSER_USER_AGENT)` so
//! WebView2 solves the challenge with the *same* UA the HTTP client sends.
//! Reading `navigator.userAgent` back from the challenged page is not viable
//! here (no IPC on a remote origin), so the UA is pinned instead of captured.
//!
//! Only one verification window is open at a time (a human can only complete
//! one). The window is always closed on every exit path — success, user close,
//! timeout, or caller cancellation (RAII guards).

use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};
use tordownloader_pro::cloudflare::{BROWSER_USER_AGENT, ChallengeSolver};
use tordownloader_pro::error::{AppError, Result};
use tordownloader_pro::http::{Sleeper, TokioSleeper};

/// How often the WebView cookie store is polled while the person solves.
const POLL_INTERVAL: Duration = Duration::from_millis(400);
/// A human needs time: three minutes before the verification is abandoned.
const SOLVE_TIMEOUT: Duration = Duration::from_secs(3 * 60);
const WINDOW_TITLE: &str = "Verificación de Cloudflare — completa el desafío";
const WINDOW_WIDTH: f64 = 520.0;
const WINDOW_HEIGHT: f64 = 680.0;

/// Solver installed in the core at startup by `main::setup`.
pub struct WebViewSolver {
    app: AppHandle,
}

impl WebViewSolver {
    pub fn new(app: AppHandle) -> Self {
        Self { app }
    }

    /// Visible, centred, non-modal window on the challenged page.
    fn open_window(&self, label: &str, url: tauri::Url) -> Result<WebviewWindow> {
        WebviewWindowBuilder::new(&self.app, label, WebviewUrl::External(url))
            .title(WINDOW_TITLE)
            .inner_size(WINDOW_WIDTH, WINDOW_HEIGHT)
            .center()
            .visible(true)
            // Same UA as `tordownloader_pro::cloudflare::fetch`, so the
            // `cf_clearance` cookie stays valid for the HTTP client.
            .user_agent(BROWSER_USER_AGENT)
            .build()
            .map_err(|error| {
                AppError::Validation(format!(
                    "no se pudo abrir la ventana de verificación de Cloudflare: {error}"
                ))
            })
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

        let _pending = PendingGuard::claim(&host, url)?;
        let window = self.open_window(&window_label(&host), parsed)?;

        // `true` once the user closed the window (the success path closes it
        // ourselves and returns before this matters).
        let closed = Arc::new(AtomicBool::new(false));
        {
            let closed = Arc::clone(&closed);
            window.on_window_event(move |event| {
                if matches!(
                    event,
                    WindowEvent::CloseRequested { .. } | WindowEvent::Destroyed
                ) {
                    closed.store(true, Ordering::SeqCst);
                }
            });
        }
        let _window = WindowGuard {
            window: Some(window.clone()),
            closed: Arc::clone(&closed),
        };

        let deadline = Instant::now() + SOLVE_TIMEOUT;
        loop {
            // Cookies first: the person may complete the challenge and close the
            // window in the same instant.
            if let Ok(cookies) = window.cookies() {
                if let Some(header) = cookie_header(&cookies, &host) {
                    tracing::debug!(%host, "desafío de Cloudflare resuelto por el usuario");
                    return Ok(header);
                }
            }
            if closed.load(Ordering::SeqCst) {
                return Err(AppError::Validation("verificación cancelada".to_string()));
            }
            if Instant::now() >= deadline {
                return Err(AppError::Validation(
                    "no se pudo resolver el desafío de Cloudflare (tiempo agotado)".to_string(),
                ));
            }
            TokioSleeper.sleep(POLL_INTERVAL).await;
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

// ---------------------------------------------------------------------------
// Pending state (shared with the UI through `cloudflare_pending`)
// ---------------------------------------------------------------------------

/// Host whose verification window is currently open; the UI polls this.
static PENDING: Mutex<Option<String>> = Mutex::new(None);
/// Last challenged URL, so `cloudflare_open` can reopen the window after a
/// cancelled or timed-out verification.
static LAST_URL: Mutex<Option<String>> = Mutex::new(None);

fn pending_host() -> Option<String> {
    lock(&PENDING).clone()
}

/// One verification window at a time; cleared on drop (success, error, cancel).
struct PendingGuard;

impl PendingGuard {
    fn claim(host: &str, url: &str) -> Result<Self> {
        let mut pending = lock(&PENDING);
        if pending.is_some() {
            return Err(AppError::Validation(
                "ya hay una verificación de Cloudflare en curso; completa la ventana abierta"
                    .to_string(),
            ));
        }
        *pending = Some(host.to_string());
        *lock(&LAST_URL) = Some(url.to_string());
        Ok(Self)
    }
}

impl Drop for PendingGuard {
    fn drop(&mut self) {
        *lock(&PENDING) = None;
    }
}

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

/// `{ active, host }` for the search banner while a verification is open.
#[derive(Debug, Serialize)]
pub struct PendingStatus {
    pub active: bool,
    pub host: Option<String>,
}

pub fn pending() -> PendingStatus {
    let host = pending_host();
    PendingStatus {
        active: host.is_some(),
        host,
    }
}

/// Tauri command: is a verification window open right now?
#[tauri::command]
pub fn cloudflare_pending() -> PendingStatus {
    pending()
}

/// Tauri command: open the verification window directly (banner button).
///
/// `url` is optional; without it the last challenged URL is reopened. Returns
/// immediately — the solve runs in the background and the UI follows
/// `cloudflare_pending`.
#[tauri::command]
pub async fn cloudflare_open(url: Option<String>) -> std::result::Result<(), String> {
    let target = resolve_url(url).map_err(|error| error.to_string())?;
    if pending_host().is_some() {
        return Err(
            "ya hay una verificación de Cloudflare en curso; completa la ventana abierta"
                .to_string(),
        );
    }
    let solver = tordownloader_pro::cloudflare::solver().ok_or_else(|| {
        "el solucionador de Cloudflare no está disponible en esta compilación".to_string()
    })?;
    let host = tordownloader_pro::cloudflare::host_from_url(&target).map_err(|e| e.to_string())?;

    tauri::async_runtime::spawn(async move {
        match solver.solve(&target).await {
            Ok(cookie) => {
                tordownloader_pro::cloudflare::store(
                    &host,
                    &cookie,
                    tordownloader_pro::cloudflare::DEFAULT_COOKIE_TTL,
                );
                tracing::info!(%host, "verificación de Cloudflare completada desde la interfaz");
            }
            Err(error) => {
                tracing::warn!(%host, %error, "verificación de Cloudflare no completada");
            }
        }
    });
    Ok(())
}

fn resolve_url(url: Option<String>) -> Result<String> {
    if let Some(url) = url
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
    {
        return Ok(url);
    }
    lock(&LAST_URL).clone().ok_or_else(|| {
        AppError::Validation(
            "no hay una verificación de Cloudflare pendiente; vuelve a buscar".to_string(),
        )
    })
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Tauri window labels allow only `[A-Za-z0-9-_/:]`; hosts contain dots.
fn window_label(host: &str) -> String {
    let sanitised: String = host
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || character == '-' || character == '_' {
                character
            } else {
                '-'
            }
        })
        .collect();
    format!("cloudflare-{sanitised}")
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

/// Closes the verification window however the solve ends.
struct WindowGuard {
    window: Option<WebviewWindow>,
    closed: Arc<AtomicBool>,
}

impl Drop for WindowGuard {
    fn drop(&mut self) {
        if self.closed.load(Ordering::SeqCst) {
            return; // the user already closed it
        }
        if let Some(window) = self.window.take() {
            if let Err(error) = window.close() {
                tracing::warn!(%error, "no se pudo cerrar la ventana de verificación");
            }
        }
    }
}
