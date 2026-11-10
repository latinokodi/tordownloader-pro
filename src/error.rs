//! Error taxonomy.
//!
//! Rules applied (error-handling-patterns, rust-pro, data-api-observability):
//! * library code returns typed errors (`AppError`), never `anyhow`;
//! * the binary/UI layers may wrap into `anyhow` for context, but retry
//!   decisions are taken on the typed variant, never on a string;
//! * every user-visible failure carries an actionable message.

use std::path::PathBuf;

/// One error enum for the whole domain.
#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("configuración inválida: {0}")]
    Config(String),

    #[error("error de base de datos: {0}")]
    Db(#[from] rusqlite::Error),

    #[error("error de red: {0}")]
    Http(#[from] reqwest::Error),

    #[error("error de disco: {0}")]
    Io(#[from] std::io::Error),

    #[error("error de formato de datos: {0}")]
    Serde(#[from] serde_json::Error),

    #[error("entrada inválida: {0}")]
    Validation(String),

    /// A download link that is not on a debrid CDN (the app is debrid-only).
    #[error("descarga rechazada: {0}")]
    UnsafeUrl(String),

    #[error("operación cancelada")]
    Cancelled,

    /// A provider answered with an error status *and* an explained body.
    #[error("{provider}: error {status} — {message}")]
    Api {
        provider: &'static str,
        status: u16,
        message: String,
    },

    #[error("no encontrado: {0}")]
    NotFound(String),

    #[error("no hay carpeta de destino configurada (defínela en Ajustes)")]
    NoDestination,

    /// The torrent/file does not contain a video we can download.
    #[error("el torrent no tiene archivos de vídeo utilizables")]
    NoVideoFile,

    /// Debrid accepted the transfer but has not resolved it yet.
    #[error("el debrid aún está procesando el torrent")]
    NotReady,
}

impl AppError {
    /// Transient failures worth retrying with backoff.
    ///
    /// `403`/`404` are terminal (bad key / gone link), `Validation` and
    /// `UnsafeUrl` are terminal, `Cancelled` is terminal by definition.
    pub fn is_retryable(&self) -> bool {
        match self {
            AppError::Http(e) => e.is_timeout() || e.is_connect() || e.is_request(),
            AppError::Api { status, .. } => {
                *status == 408 || *status == 425 || *status == 429 || *status >= 500
            }
            AppError::Io(e) => {
                matches!(
                    e.kind(),
                    std::io::ErrorKind::Interrupted
                        | std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                )
            }
            AppError::NotReady => true,
            AppError::Db(_) | AppError::Serde(_) | AppError::Config(_) => false,
            AppError::Validation(_)
            | AppError::UnsafeUrl(_)
            | AppError::Cancelled
            | AppError::NotFound(_)
            | AppError::NoDestination
            | AppError::NoVideoFile => false,
        }
    }

    /// True when the user can fix the problem from the UI (message must say how).
    pub fn is_user_actionable(&self) -> bool {
        matches!(
            self,
            AppError::Config(_)
                | AppError::Validation(_)
                | AppError::NotFound(_)
                | AppError::NoDestination
                | AppError::NoVideoFile
                | AppError::Api {
                    status: 401 | 403,
                    ..
                }
        )
    }
}

/// Convenience alias used across the crate.
pub type Result<T> = std::result::Result<T, AppError>;

/// A filesystem target computed for a release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Destination {
    /// Absolute root configured by the user (movies root or series root).
    pub root: PathBuf,
    /// Relative folder inside the root, e.g. `Title (2020)/Season 03`.
    pub folder: String,
    /// Season number for series, `None` for movies.
    pub season: Option<u32>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn http_status_classification() {
        let retry = AppError::Api {
            provider: "torbox",
            status: 503,
            message: "down".into(),
        };
        assert!(retry.is_retryable());

        let auth = AppError::Api {
            provider: "torbox",
            status: 401,
            message: "bad token".into(),
        };
        assert!(!auth.is_retryable());
        assert!(auth.is_user_actionable());
    }

    #[test]
    fn cancelled_is_never_retryable() {
        assert!(!AppError::Cancelled.is_retryable());
    }
}
