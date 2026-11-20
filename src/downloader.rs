//! Debrid CDN download engine.
//!
//! Faithful port of `electron/downloader.ts`, hardened:
//! * **debrid-only**: the URL must be on a recognised debrid CDN host or the
//!   request is refused with [`AppError::UnsafeUrl`] (this app never downloads
//!   over P2P);
//! * resume via `Range: bytes=<offset>-`; a `200` answer to a ranged request
//!   means the CDN ignored it → report [`DownloadOutcome::RangeIgnored`] and
//!   leave the existing bytes untouched;
//! * `416` on a ranged request means the partial file is already complete;
//! * a stream that ends short of the expected size is a FAILURE ("got X of Y"),
//!   never a silent success — that was the bug that made the original report
//!   "partial (0/…)" and restart downloads;
//! * bytes are accumulated in `<dest>.part` and only renamed onto `<dest>` after
//!   a verified complete transfer (atomic finalize, no half-written finals).

use std::io::SeekFrom;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use tokio::io::{AsyncSeekExt, AsyncWriteExt};

use crate::error::{AppError, Result};

/// TorBox CDN hosts — the only TorBox domains accepted.
pub const TORBOX_CDN_DOMAINS: &[&str] = &[
    "dl.torbox.app",
    "cdn.torbox.app",
    "torbox.app",
    "media.torbox.app",
    "tb-cdn.io",
    "tb-cdn.cx",
];

/// Real-Debrid CDN hosts.
pub const REALDEBRID_CDN_DOMAINS: &[&str] = &["real-debrid.com", "rd.nu"];

/// Host allowlist for download URLs.
///
/// Production uses [`CdnAllowlist::production`]; tests inject a local host so the
/// resume/truncation behaviour can be exercised against a real HTTP server.
#[derive(Debug, Clone)]
pub struct CdnAllowlist {
    hosts: Vec<String>,
    require_https: bool,
}

impl CdnAllowlist {
    pub fn production() -> Self {
        Self {
            hosts: TORBOX_CDN_DOMAINS
                .iter()
                .chain(REALDEBRID_CDN_DOMAINS.iter())
                .map(|h| h.to_string())
                .collect(),
            require_https: true,
        }
    }

    /// Allow an extra host. `require_https = false` is only for local tests.
    pub fn with_host(host: impl Into<String>, require_https: bool) -> Self {
        let mut allowlist = Self::production();
        allowlist.hosts.push(host.into());
        allowlist.require_https = require_https;
        allowlist
    }

    /// True when `url` targets an allowed CDN host.
    pub fn allows(&self, url: &str) -> bool {
        let Ok(parsed) = url::Url::parse(url) else {
            return false;
        };
        if self.require_https && parsed.scheme() != "https" {
            return false;
        }
        if !matches!(parsed.scheme(), "https" | "http") {
            return false;
        }
        let Some(host) = parsed.host_str() else {
            return false;
        };
        let host = host.to_ascii_lowercase();
        self.hosts
            .iter()
            .any(|domain| host == *domain || host.ends_with(&format!(".{domain}")))
    }
}

/// True when `url` points at a debrid CDN (production allowlist).
pub fn is_debrid_cdn(url: &str) -> bool {
    CdnAllowlist::production().allows(url)
}

/// Cancellation flag shared with the UI/queue.
#[derive(Debug, Clone, Default)]
pub struct CancelFlag(Arc<AtomicBool>);

impl CancelFlag {
    pub fn new() -> Self {
        Self::default()
    }

    /// Request cancellation.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    pub fn reset(&self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// Progress snapshot pushed to callers (throttled to ~1/s).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Progress {
    pub bytes_done: u64,
    pub total_bytes: u64,
    /// Bytes per second over the last sampling window.
    pub speed_bps: f64,
}

impl Progress {
    pub fn percent(&self) -> f32 {
        if self.total_bytes == 0 {
            0.0
        } else {
            ((self.bytes_done as f64 / self.total_bytes as f64) * 100.0).min(100.0) as f32
        }
    }

    pub fn eta(&self) -> Option<Duration> {
        if self.speed_bps <= 1.0 || self.total_bytes <= self.bytes_done {
            return None;
        }
        let remaining = (self.total_bytes - self.bytes_done) as f64;
        Some(Duration::from_secs_f64(remaining / self.speed_bps))
    }
}

/// What happened to one download attempt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DownloadOutcome {
    /// Verified complete (either freshly downloaded or already on disk).
    Completed { bytes: u64 },
    /// A ranged request was answered with `200`: resume impossible. Existing
    /// partial bytes were **not** modified.
    RangeIgnored { bytes_on_disk: u64 },
    /// User cancelled; partial file kept for a later resume.
    Cancelled { bytes_on_disk: u64 },
    /// Terminal failure; the message is user-facing and says what happened.
    Failed { error: String, bytes_on_disk: u64 },
}

/// One download request.
#[derive(Debug, Clone)]
pub struct DownloadRequest {
    pub url: String,
    pub dest: PathBuf,
    /// Expected final size in bytes (0 = unknown).
    pub expected_size: u64,
}

impl DownloadRequest {
    pub fn new(url: impl Into<String>, dest: impl Into<PathBuf>, expected_size: u64) -> Self {
        Self {
            url: url.into(),
            dest: dest.into(),
            expected_size,
        }
    }

    /// `<dest>.part` — the resumable partial file.
    pub fn partial_path(&self) -> PathBuf {
        let mut os = self.dest.clone().into_os_string();
        os.push(".part");
        PathBuf::from(os)
    }
}

/// Downloads a single URL with resume support.
#[derive(Clone)]
pub struct Downloader {
    client: reqwest::Client,
    allowlist: CdnAllowlist,
}

impl Downloader {
    /// Production downloader (debrid CDN allowlist, HTTPS only).
    pub fn new(client: reqwest::Client) -> Self {
        Self {
            client,
            allowlist: CdnAllowlist::production(),
        }
    }

    /// Downloader with an explicit allowlist (tests use a local fixture server).
    pub fn with_allowlist(client: reqwest::Client, allowlist: CdnAllowlist) -> Self {
        Self { client, allowlist }
    }

    /// Download `request`, reporting progress and honouring cancellation.
    pub async fn download<F>(
        &self,
        request: &DownloadRequest,
        cancel: &CancelFlag,
        mut on_progress: F,
    ) -> Result<DownloadOutcome>
    where
        F: FnMut(Progress),
    {
        // HARD GUARD: debrid CDNs only (port of the original allowlist).
        if !self.allowlist.allows(&request.url) {
            return Err(AppError::UnsafeUrl(format!(
                "el enlace no pertenece a un CDN de debrid (TorBox / Real-Debrid): {}",
                crate::secrets::redact_url(&request.url)
            )));
        }

        let partial = request.partial_path();
        let mut start_offset = 0u64;

        // Resume: an existing partial (or a completed final) is reused.
        if request.expected_size > 0 {
            if let Ok(meta) = tokio::fs::metadata(&request.dest).await {
                let current = meta.len();
                if current >= request.expected_size {
                    return Ok(DownloadOutcome::Completed { bytes: current });
                }
            }
            if let Ok(meta) = tokio::fs::metadata(&partial).await {
                let current = meta.len();
                if current >= request.expected_size {
                    // A complete partial left from a crashed verification.
                    finalize(&partial, &request.dest).await?;
                    return Ok(DownloadOutcome::Completed { bytes: current });
                }
                start_offset = current;
            }
        }

        if cancel.is_cancelled() {
            return Ok(DownloadOutcome::Cancelled {
                bytes_on_disk: start_offset,
            });
        }

        let mut builder = self.client.get(&request.url);
        if start_offset > 0 {
            builder = builder.header(reqwest::header::RANGE, format!("bytes={start_offset}-"));
        }

        let response = match builder.send().await {
            Ok(response) => response,
            Err(err) => {
                return Ok(DownloadOutcome::Failed {
                    error: format!("no se pudo abrir el enlace de descarga: {err}"),
                    bytes_on_disk: start_offset,
                });
            }
        };

        let status = response.status();

        // 416: the requested range starts at/after EOF → partial is complete.
        if status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE && start_offset > 0 {
            let size = tokio::fs::metadata(&partial)
                .await
                .map(|m| m.len())
                .unwrap_or(start_offset);
            if request.expected_size == 0 || size >= request.expected_size {
                finalize(&partial, &request.dest).await?;
                return Ok(DownloadOutcome::Completed { bytes: size });
            }
            return Ok(DownloadOutcome::Failed {
                error: format!(
                    "el CDN rechazó el rango solicitado ({size} de {} bytes)",
                    request.expected_size
                ),
                bytes_on_disk: size,
            });
        }

        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            return Ok(DownloadOutcome::Failed {
                error: format!(
                    "el CDN respondió {} — {}",
                    status.as_u16(),
                    crate::http::api_error("cdn", status.as_u16(), &body)
                ),
                bytes_on_disk: start_offset,
            });
        }

        // Ranged request answered with 200 → the CDN ignored Range.
        if start_offset > 0 && status != reqwest::StatusCode::PARTIAL_CONTENT {
            return Ok(DownloadOutcome::RangeIgnored {
                bytes_on_disk: start_offset,
            });
        }

        let total = if request.expected_size > 0 {
            request.expected_size
        } else {
            response
                .headers()
                .get(reqwest::header::CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(0)
                + start_offset
        };

        // The queue can start a transfer before anything created its folder (a
        // fresh install, or the Jellyfin layout's `Title (Year)/` directory), and
        // opening `<dest>.part` in a missing folder failed with "os error 3".
        if let Some(parent) = partial.parent()
            && !parent.as_os_str().is_empty()
            && let Err(error) = tokio::fs::create_dir_all(parent).await
        {
            return Ok(DownloadOutcome::Failed {
                error: format!(
                    "no se pudo crear la carpeta de destino «{}»: {error}",
                    parent.display()
                ),
                bytes_on_disk: start_offset,
            });
        }

        // Open the partial file for append (create when new).
        let mut file = match tokio::fs::OpenOptions::new()
            .create(true)
            // The partial file is appended to on resume, never truncated.
            .truncate(false)
            .write(true)
            .read(true)
            .open(&partial)
            .await
        {
            Ok(file) => file,
            Err(err) => {
                return Ok(DownloadOutcome::Failed {
                    error: format!("no se pudo crear el archivo temporal: {err}"),
                    bytes_on_disk: start_offset,
                });
            }
        };
        if start_offset > 0
            && let Err(err) = file.seek(SeekFrom::Start(start_offset)).await
        {
            return Ok(DownloadOutcome::Failed {
                error: format!("no se pudo continuar el archivo parcial: {err}"),
                bytes_on_disk: start_offset,
            });
        }

        let mut written = start_offset;
        let mut last_report = Instant::now();
        let mut last_bytes = written;
        let mut stream = response.bytes_stream();

        while let Some(chunk) = stream.next().await {
            if cancel.is_cancelled() {
                let _ = file.flush().await;
                let _ = file.sync_all().await;
                return Ok(DownloadOutcome::Cancelled {
                    bytes_on_disk: written,
                });
            }
            let chunk = match chunk {
                Ok(chunk) => chunk,
                Err(err) => {
                    let _ = file.flush().await;
                    let _ = file.sync_all().await;
                    // A stream cut mid-body surfaces as a decode error; report it
                    // as truncation when the expected size is not reached, which
                    // is the actionable description for the user.
                    let message = if request.expected_size > 0 && written < request.expected_size {
                        format!(
                            "descarga truncada: se recibieron {written} de {} bytes ({err})",
                            request.expected_size
                        )
                    } else {
                        format!("se cortó la descarga: {err}")
                    };
                    return Ok(DownloadOutcome::Failed {
                        error: message,
                        bytes_on_disk: written,
                    });
                }
            };
            if let Err(err) = file.write_all(&chunk).await {
                return Ok(DownloadOutcome::Failed {
                    error: format!("no se pudo escribir en disco: {err}"),
                    bytes_on_disk: written,
                });
            }
            written += chunk.len() as u64;

            let elapsed = last_report.elapsed();
            if elapsed >= Duration::from_millis(1000) {
                let speed = (written.saturating_sub(last_bytes)) as f64 / elapsed.as_secs_f64();
                on_progress(Progress {
                    bytes_done: written,
                    total_bytes: total,
                    speed_bps: speed,
                });
                last_report = Instant::now();
                last_bytes = written;
            }
        }

        if let Err(err) = file.flush().await {
            return Ok(DownloadOutcome::Failed {
                error: format!("no se pudo vaciar el búfer a disco: {err}"),
                bytes_on_disk: written,
            });
        }
        if let Err(err) = file.sync_all().await {
            return Ok(DownloadOutcome::Failed {
                error: format!("no se pudo sincronizar el archivo: {err}"),
                bytes_on_disk: written,
            });
        }
        drop(file);

        on_progress(Progress {
            bytes_done: written,
            total_bytes: total.max(written),
            speed_bps: 0.0,
        });

        // A stream that ends short of the expected size is a FAILURE.
        if request.expected_size > 0 && written < request.expected_size {
            return Ok(DownloadOutcome::Failed {
                error: format!(
                    "descarga truncada: se recibieron {written} de {} bytes",
                    request.expected_size
                ),
                bytes_on_disk: written,
            });
        }

        // A download that delivered nothing is never a success. With an unknown
        // expected size there is no other completeness check, so an empty CDN
        // body (expired link or an error page) used to finalize a 0-byte file
        // and report the transfer as done.
        if written == 0 {
            return Ok(DownloadOutcome::Failed {
                error: "el CDN no entregó ningún byte (enlace caducado o respuesta vacía); reintenta la transferencia"
                    .to_string(),
                bytes_on_disk: 0,
            });
        }

        if let Err(err) = finalize(&partial, &request.dest).await {
            return Ok(DownloadOutcome::Failed {
                error: format!("no se pudo finalizar el archivo: {err}"),
                bytes_on_disk: written,
            });
        }

        Ok(DownloadOutcome::Completed { bytes: written })
    }
}

/// Atomically move the verified partial onto the final path.
async fn finalize(partial: &Path, dest: &Path) -> Result<()> {
    if let Some(parent) = dest.parent()
        && !parent.as_os_str().is_empty()
    {
        tokio::fs::create_dir_all(parent).await?;
    }
    // Windows `rename` refuses to replace an existing file: the fresh copy was
    // just verified, so the stale target is removed first.
    if tokio::fs::try_exists(dest).await.unwrap_or(false) {
        tokio::fs::remove_file(dest).await?;
    }
    tokio::fs::rename(partial, dest).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allowlist_accepts_debrid_hosts_and_subdomains() {
        assert!(is_debrid_cdn("https://dl.torbox.app/x/y.mkv"));
        assert!(is_debrid_cdn("https://cdn.torbox.app/x.mkv"));
        assert!(is_debrid_cdn("https://eu.dl.torbox.app/x.mkv"));
        assert!(is_debrid_cdn("https://tb-cdn.io/x"));
        assert!(is_debrid_cdn(
            "https://something.download.real-debrid.com/x"
        ));
        assert!(is_debrid_cdn("https://rd.nu/abc"));
    }

    #[test]
    fn allowlist_rejects_everything_else() {
        assert!(!is_debrid_cdn("https://evil.example.com/x.mkv"));
        assert!(!is_debrid_cdn("https://torbox.app.evil.com/x"));
        assert!(
            !is_debrid_cdn("http://dl.torbox.app/x.mkv"),
            "plain HTTP must be rejected"
        );
        assert!(!is_debrid_cdn("file:///C:/x.mkv"));
        assert!(!is_debrid_cdn("not a url"));
        assert!(!is_debrid_cdn("magnet:?xt=urn:btih:abc"));
    }

    #[test]
    fn partial_path_is_sibling_of_dest() {
        let req = DownloadRequest::new("https://dl.torbox.app/a", r"C:\x\file.mkv", 10);
        assert_eq!(req.partial_path().to_string_lossy(), r"C:\x\file.mkv.part");
    }

    #[test]
    fn progress_percent_and_eta() {
        let p = Progress {
            bytes_done: 50,
            total_bytes: 200,
            speed_bps: 10.0,
        };
        assert!((p.percent() - 25.0).abs() < 0.01);
        assert_eq!(p.eta().unwrap().as_secs(), 15);

        let unknown = Progress {
            bytes_done: 5,
            total_bytes: 0,
            speed_bps: 0.0,
        };
        assert_eq!(unknown.percent(), 0.0);
        assert!(unknown.eta().is_none());
    }

    #[tokio::test]
    async fn refuses_non_cdn_url_before_touching_disk() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("x.mkv");
        let downloader = Downloader::new(crate::http::build_client().unwrap());
        let req = DownloadRequest::new("https://evil.example.com/x.mkv", &dest, 10);
        let err = downloader
            .download(&req, &CancelFlag::new(), |_| {})
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::UnsafeUrl(_)));
        assert!(!dest.exists());
    }
}
