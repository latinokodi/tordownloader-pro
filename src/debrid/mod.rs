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

    /// Parse a provider state string.
    ///
    /// Ported comparisons: TorBox `completed|cached|finished`;
    /// Real-Debrid `downloaded|finished`.
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "completed" | "cached" | "finished" | "downloaded" => TorrentState::Completed,
            "downloading" => TorrentState::Downloading,
            "pending" | "queued" | "waiting" => TorrentState::Pending,
            "waiting_files_selection" => TorrentState::WaitingFilesSelection,
            "magnet_conversion" | "magnet_error" => TorrentState::MagnetConversion,
            "error" | "dead" | "virus" => TorrentState::Error(raw.to_string()),
            other => TorrentState::Unknown(other.to_string()),
        }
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

/// True when a provider error is TorBox's `DIFF_ISSUE` (hash already present
/// with different files) — callers must verify with `has_hash` before failing.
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
