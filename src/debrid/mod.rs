//! Debrid providers (TorBox, Real-Debrid).
//!
//! Both speak HTTPS JSON over `reqwest` and are constructed with a [`BaseUrls`]
//! value so the contract tests can point them at a local fixture server instead
//! of the real API (no network in tests).

pub mod auth;
pub mod realdebrid;
pub mod torbox;

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::db::Provider;
use crate::error::{AppError, Result};

/// Endpoint bases; overridable for tests.
#[derive(Debug, Clone)]
pub struct BaseUrls {
    pub torbox_api: String,
    pub realdebrid_api: String,
    pub realdebrid_oauth: String,
    pub tmdb_api: String,
}

impl Default for BaseUrls {
    fn default() -> Self {
        Self {
            torbox_api: "https://api.torbox.app/v1/api".to_string(),
            realdebrid_api: "https://api.real-debrid.com/rest/1.0".to_string(),
            realdebrid_oauth: "https://api.real-debrid.com/oauth/v2".to_string(),
            tmdb_api: "https://api.themoviedb.org/3".to_string(),
        }
    }
}

/// One file inside a torrent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TorrentFile {
    pub id: String,
    /// Path inside the torrent (`Show/Show.S01E01.mkv`).
    pub path: String,
    pub size: u64,
}

impl TorrentFile {
    /// Base name without directories.
    pub fn base_name(&self) -> &str {
        self.path
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(self.path.as_str())
    }

    /// True for a video file we can download.
    pub fn is_video(&self) -> bool {
        crate::layout::is_video_file(&self.path)
    }
}

/// Normalised remote state across both providers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum TorrentState {
    /// Accepted, waiting for file selection (Real-Debrid).
    WaitingFilesSelection,
    /// Converting the magnet (Real-Debrid).
    MagnetConversion,
    Pending,
    Downloading,
    /// The provider is trying to download but has no seeds (`stalled (no seeds)`).
    /// Not an error: it can recover when a seed appears, but the user deserves to
    /// know why nothing is happening.
    Stalled,
    /// Ready to download from the CDN.
    Completed,
    Error(String),
    Unknown(String),
}

impl TorrentState {
    pub fn is_ready(&self) -> bool {
        matches!(self, TorrentState::Completed)
    }

    pub fn is_terminal_error(&self) -> bool {
        matches!(self, TorrentState::Error(_))
    }

    /// Human wording for the provider's state, stored on the row so the UI can
    /// say *why* a transfer is not moving.
    pub fn raw_label(&self) -> String {
        match self {
            TorrentState::Completed => "completed".to_string(),
            TorrentState::Downloading => "downloading".to_string(),
            TorrentState::Stalled => "stalled (no seeds)".to_string(),
            TorrentState::Pending => "waiting".to_string(),
            TorrentState::WaitingFilesSelection => "waiting_files_selection".to_string(),
            TorrentState::MagnetConversion => "magnet_conversion".to_string(),
            TorrentState::Error(_) => "error".to_string(),
            TorrentState::Unknown(raw) => raw.clone(),
        }
    }

    /// Parse a provider state string.
    ///
    /// TorBox reports qBittorrent states verbatim (`checking`, `metaDL`,
    /// `stalled (no seeds)`, …) plus its own terminal ones (`expired`,
    /// `incomplete`, `reported missing`, `failed (uploading)`). Anything not
    /// recognised used to fall through to [`TorrentState::Unknown`], which the
    /// poll loop ignored — so a torrent that TorBox had already given up on sat
    /// in the app at "pending" forever. The terminal states are therefore
    /// mapped explicitly, with an actionable Spanish message.
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "completed"
            | "cached"
            | "finished"
            | "downloaded"
            | "uploading"
            | "uploading (no peers)" => TorrentState::Completed,
            "downloading" => TorrentState::Downloading,
            "stalled (no seeds)" | "stalled (no peers)" | "stalled" => TorrentState::Stalled,
            "pending"
            | "queued"
            | "waiting"
            | "paused"
            | "metadl"
            | "checking"
            | "checkingresumedata"
            | "checking resume data"
            | "allocating" => TorrentState::Pending,
            "waiting_files_selection" => TorrentState::WaitingFilesSelection,
            "magnet_conversion" => TorrentState::MagnetConversion,
            "expired"
            | "incomplete"
            | "reported missing"
            | "missing"
            | "failed"
            | "failed (uploading)"
            | "failed (processing)"
            | "error"
            | "dead"
            | "virus"
            | "magnet_error" => TorrentState::Error(terminal_state_message(raw)),
            other => TorrentState::Unknown(other.to_string()),
        }
    }
}

/// Actionable explanation for a provider terminal state.
fn terminal_state_message(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "expired" => {
            "TorBox eliminó esta descarga por inactividad (30 días). Vuelve a añadirla.".to_string()
        }
        "incomplete" => {
            "TorBox eliminó esta descarga: no progresó en 2 días, normalmente por falta de seeds."
                .to_string()
        }
        "reported missing" | "missing" => {
            "TorBox marcó esta descarga como corrupta o no disponible. Vuelve a añadirla."
                .to_string()
        }
        "failed" | "failed (uploading)" | "failed (processing)" => {
            "TorBox informa de que la descarga falló. Vuelve a añadirla.".to_string()
        }
        "magnet_error" => {
            "TorBox no pudo leer el enlace magnet. Comprueba que el enlace esté completo."
                .to_string()
        }
        other => format!("TorBox informa del estado «{other}»."),
    }
}

/// One torrent as reported by the provider list/info endpoints.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TorrentInfo {
    pub id: String,
    pub hash: Option<String>,
    pub name: String,
    pub state: TorrentState,
    /// 0..=100
    pub progress: f64,
    pub bytes: u64,
    pub files: Vec<TorrentFile>,
    /// Real-Debrid hoster links that must be unrestricted before download.
    #[serde(default)]
    pub links: Vec<String>,
    /// Provider's own file name, when reported.
    #[serde(default)]
    pub filename: Option<String>,
}

impl TorrentInfo {
    /// Video files, largest first (the original renamed largest-first).
    pub fn video_files(&self) -> Vec<&TorrentFile> {
        let mut videos: Vec<&TorrentFile> = self.files.iter().filter(|f| f.is_video()).collect();
        videos.sort_by(|a, b| b.size.cmp(&a.size));
        videos
    }

    /// Files worth downloading: the videos when the torrent has any, otherwise
    /// every file (ISOs, archives, books, software). Largest first.
    ///
    /// Torrents that are not video were previously rejected outright, which made
    /// it impossible to download e.g. an Ubuntu ISO through the debrid path.
    pub fn selectable_files(&self, allow_any_file: bool) -> Vec<&TorrentFile> {
        let videos = self.video_files();
        if !videos.is_empty() {
            return videos;
        }
        if !allow_any_file {
            return Vec::new();
        }
        let mut all: Vec<&TorrentFile> = self.files.iter().collect();
        all.sort_by(|a, b| b.size.cmp(&a.size));
        all
    }
}

/// A download waiting for a provider slot.
///
/// TorBox starts a torrent immediately only when the account has a free active
/// slot; extras go to a separate *queued downloads* list and only move into
/// `mylist` once a slot frees up. Without modelling this list, an accepted
/// magnet looked like a failure ("Download already queued.") and never advanced.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueuedDownload {
    pub id: String,
    pub hash: Option<String>,
    pub name: String,
}

/// Result of adding a magnet/torrent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddResult {
    pub id: String,
    pub hash: Option<String>,
    pub name: Option<String>,
    /// True when the provider reported the transfer already existed.
    pub already_existed: bool,
}

/// A resolved CDN download for one file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DownloadFile {
    pub url: String,
    pub file_name: String,
    pub size: u64,
    /// Provider-side file id (TorBox needs it to re-request the link).
    pub file_id: Option<String>,
}

/// Account information for the UI.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UserInfo {
    pub identity: String,
    pub plan: String,
    pub premium: bool,
}

/// Everything a provider must implement.
#[async_trait::async_trait]
pub trait DebridProvider: Send + Sync {
    fn provider(&self) -> Provider;

    async fn add_magnet(&self, magnet: &str, token: &str) -> Result<AddResult>;

    /// Add a `.torrent` file from disk.
    async fn add_torrent_file(&self, path: &Path, token: &str) -> Result<AddResult>;

    async fn list_torrents(&self, token: &str) -> Result<Vec<TorrentInfo>>;

    async fn torrent_info(&self, id: &str, token: &str) -> Result<TorrentInfo>;

    /// Select every file of a torrent (Real-Debrid requires this step).
    async fn select_all_files(&self, id: &str, token: &str, info: &TorrentInfo) -> Result<()>;

    /// Resolve the CDN download list for a ready torrent.
    async fn resolve_downloads(
        &self,
        info: &TorrentInfo,
        token: &str,
        allow_any_file: bool,
    ) -> Result<Vec<DownloadFile>>;

    async fn delete_torrent(&self, id: &str, token: &str) -> Result<()>;

    async fn user_info(&self, token: &str) -> Result<UserInfo>;

    /// Does the account already hold this info hash? (used for `DIFF_ISSUE`).
    async fn has_hash(&self, hash: &str, token: &str) -> Result<bool>;

    /// Downloads waiting for a provider slot (TorBox queues overflow; Real-Debrid
    /// does not, so its implementation is empty).
    async fn list_queued(&self, token: &str) -> Result<Vec<QueuedDownload>> {
        let _ = token;
        Ok(Vec::new())
    }

    /// Remove a download that is still waiting in the provider's queue.
    async fn delete_queued(&self, queued_id: &str, token: &str) -> Result<()> {
        let _ = (queued_id, token);
        Ok(())
    }
}

/// Enum dispatch so the app can hold one provider value.
#[derive(Clone)]
pub enum DebridClient {
    Torbox(torbox::TorboxClient),
    Realdebrid(realdebrid::RealdebridClient),
}

impl DebridClient {
    pub fn provider(&self) -> Provider {
        match self {
            DebridClient::Torbox(_) => Provider::Torbox,
            DebridClient::Realdebrid(_) => Provider::Realdebrid,
        }
    }

    pub fn as_provider(&self) -> &dyn DebridProvider {
        match self {
            DebridClient::Torbox(c) => c,
            DebridClient::Realdebrid(c) => c,
        }
    }
}

/// Extract the 40-hex info hash from a magnet link, lowercased.
pub fn info_hash_from_magnet(magnet: &str) -> Option<String> {
    static RE: once_cell::sync::Lazy<regex::Regex> = once_cell::sync::Lazy::new(|| {
        regex::Regex::new(r"urn:btih:([a-fA-F0-9]{40})").expect("static magnet regex")
    });
    RE.captures(magnet)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_ascii_lowercase())
}

/// True when a provider error is TorBox's `DIFF_ISSUE` (the hash is already on
/// the account, possibly waiting in its queue) — the caller resolves it to the
/// existing item with [`DebridProvider::list_torrents`] / `list_queued` instead
/// of failing the add.
pub fn is_diff_issue(err: &AppError) -> bool {
    match err {
        AppError::Api { message, .. } => {
            let lower = message.to_ascii_lowercase();
            lower.contains("diff_issue")
        }
        _ => false,
    }
}

/// Build the "cannot obtain torrent id" error used by both providers.
pub fn no_id_error() -> AppError {
    AppError::Validation("no se pudo obtener el id del torrent".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn magnet_hash_is_lowercased() {
        let magnet = "magnet:?xt=urn:btih:AABBCCDDEEFF00112233445566778899AABBCCDD&dn=Show";
        assert_eq!(
            info_hash_from_magnet(magnet).as_deref(),
            Some("aabbccddeeff00112233445566778899aabbccdd")
        );
        assert_eq!(info_hash_from_magnet("magnet:?xt=urn:btih:short"), None);
        assert_eq!(info_hash_from_magnet("not a magnet"), None);
    }

    #[test]
    fn state_parsing_matches_original_comparisons() {
        for ready in ["completed", "cached", "finished", "downloaded"] {
            assert!(TorrentState::parse(ready).is_ready(), "{ready}");
        }
        assert_eq!(
            TorrentState::parse("waiting_files_selection"),
            TorrentState::WaitingFilesSelection
        );
        assert_eq!(
            TorrentState::parse("magnet_conversion"),
            TorrentState::MagnetConversion
        );
        assert!(TorrentState::parse("error").is_terminal_error());
        assert_eq!(
            TorrentState::parse("something_new"),
            TorrentState::Unknown("something_new".into())
        );
    }

    /// TorBox reports its own terminal states; falling through to `Unknown` made
    /// the poll loop ignore them, so dead torrents sat at "pending" forever.
    #[test]
    fn torbox_terminal_states_are_errors_with_an_actionable_message() {
        for raw in [
            "expired",
            "incomplete",
            "reported missing",
            "failed (uploading)",
            "failed (processing)",
        ] {
            let state = TorrentState::parse(raw);
            assert!(
                state.is_terminal_error(),
                "{raw} must be terminal, got {state:?}"
            );
            let TorrentState::Error(message) = state else {
                unreachable!()
            };
            assert!(
                message.to_lowercase().contains("torbox"),
                "the message must name the provider: {message}"
            );
            assert_ne!(message, raw, "the raw label alone is not actionable");
        }
    }

    /// qBittorrent-liveness states must not be mistaken for errors: a stalled
    /// torrent can recover, and it must say so instead of looking dead.
    #[test]
    fn torbox_progress_states_map_to_a_live_state() {
        assert_eq!(
            TorrentState::parse("stalled (no seeds)"),
            TorrentState::Stalled
        );
        for pending in [
            "checking",
            "checkingResumeData",
            "metaDL",
            "paused",
            "queued",
        ] {
            assert_eq!(
                TorrentState::parse(pending),
                TorrentState::Pending,
                "{pending}"
            );
        }
        assert_eq!(
            TorrentState::parse("downloading"),
            TorrentState::Downloading
        );
        assert!(!TorrentState::parse("stalled (no seeds)").is_terminal_error());
    }

    /// `cached`/`uploading` are how TorBox reports a finished torrent; they must
    /// stay ready to download.
    #[test]
    fn torbox_finished_states_are_ready() {
        for ready in ["cached", "uploading", "uploading (no peers)"] {
            assert!(
                TorrentState::parse(ready).is_ready(),
                "{ready} must be ready to download"
            );
        }
    }

    #[test]
    fn state_labels_are_stored_for_the_ui() {
        assert_eq!(TorrentState::Stalled.raw_label(), "stalled (no seeds)");
        assert_eq!(
            TorrentState::Unknown("weird".into()).raw_label(),
            "weird",
            "an unknown state keeps the provider's wording"
        );
    }

    #[test]
    fn queued_downloads_are_parsed_from_the_torbox_payload() {
        let payload = serde_json::json!([
            {
                "id": 1001,
                "hash": "AABBCCDDEEFF00112233445566778899AABBCCDD",
                "name": "Example.Release.2026.1080p.WEB-DL.x264-GRP",
                "type": "torrent"
            },
            {"id": 1, "name": "sin hash"},
            {"hash": "aabbcc"}
        ]);
        let queued = torbox::parse_queued(&payload);
        assert_eq!(queued.len(), 2, "the entry without an id is dropped");
        assert_eq!(queued[0].id, "1001");
        assert_eq!(
            queued[0].hash.as_deref(),
            Some("aabbccddeeff00112233445566778899aabbccdd"),
            "the hash is lowercased"
        );
        assert!(queued[0].name.contains("Release"));
        assert_eq!(queued[1].id, "1", "name-only entries are kept");
        assert_eq!(queued[1].hash, None, "a hashless entry has no hash");
        assert!(torbox::parse_queued(&serde_json::json!(null)).is_empty());
    }

    #[test]
    fn non_video_torrents_need_the_toggle() {
        let info = TorrentInfo {
            id: "1".into(),
            hash: None,
            name: "ubuntu-24.04-live-server-amd64.iso".into(),
            state: TorrentState::Completed,
            progress: 100.0,
            bytes: 3_000,
            files: vec![
                TorrentFile {
                    id: "a".into(),
                    path: "ubuntu.iso".into(),
                    size: 2_600,
                },
                TorrentFile {
                    id: "b".into(),
                    path: "SHA256SUMS".into(),
                    size: 2,
                },
            ],
            links: Vec::new(),
            filename: None,
        };
        assert!(
            info.selectable_files(false).is_empty(),
            "media-only mode must refuse an ISO torrent"
        );
        let selectable = info.selectable_files(true);
        assert_eq!(selectable.len(), 2, "the toggle allows every file");
        assert_eq!(selectable[0].path, "ubuntu.iso", "largest first");
    }
    #[test]
    fn video_files_sorted_by_size_desc() {
        let info = TorrentInfo {
            id: "1".into(),
            hash: None,
            name: "Show".into(),
            state: TorrentState::Completed,
            progress: 100.0,
            bytes: 300,
            files: vec![
                TorrentFile {
                    id: "a".into(),
                    path: "Show/x.srt".into(),
                    size: 10,
                },
                TorrentFile {
                    id: "b".into(),
                    path: "Show/e1.mkv".into(),
                    size: 100,
                },
                TorrentFile {
                    id: "c".into(),
                    path: "Show/e2.MKV".into(),
                    size: 200,
                },
            ],
            links: Vec::new(),
            filename: None,
        };
        let videos = info.video_files();
        assert_eq!(videos.len(), 2);
        assert_eq!(videos[0].id, "c");
        assert_eq!(videos[1].id, "b");
    }

    #[test]
    fn diff_issue_detection() {
        let err = AppError::Api {
            provider: "torbox",
            status: 200,
            message: "DIFF_ISSUE: torrent already exists".into(),
        };
        assert!(is_diff_issue(&err));
        let other = AppError::Api {
            provider: "torbox",
            status: 200,
            message: "nope".into(),
        };
        assert!(!is_diff_issue(&other));
    }

    #[test]
    fn torrent_file_basename_handles_both_separators() {
        let f = TorrentFile {
            id: "1".into(),
            path: "a/b\\c.mkv".into(),
            size: 1,
        };
        assert_eq!(f.base_name(), "c.mkv");
    }
}
