//! TorBox API client (`https://api.torbox.app/v1/api`).
//!
//! Contract derived from `electron/torbox.ts` (see `docs/port-spec.md` §1.1):
//! `Authorization: Bearer <token>`, envelope `{ success, data, error, detail }`,
//! `requestdl` needs the token as a *query* parameter, states are normalised
//! from `download_state | download_status | download_finished|present`.

use std::path::Path;
use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;

use super::{
    AddResult, BaseUrls, DebridProvider, DownloadFile, QueuedDownload, TorrentFile, TorrentInfo,
    TorrentState, UserInfo, no_id_error,
};
use crate::db::Provider;
use crate::error::{AppError, Result};
use crate::http::{api_error, build_client};

const USER_AGENT: &str = "TorboxDownloader/2.0";
const ATTEMPTS: u32 = 3;

/// TorBox client.
#[derive(Clone)]
pub struct TorboxClient {
    client: reqwest::Client,
    base: String,
}

#[derive(Debug, Deserialize)]
struct Envelope<T> {
    #[serde(default)]
    success: bool,
    data: Option<T>,
    error: Option<String>,
    detail: Option<String>,
}

/// TorBox device-code start payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceCode {
    pub user_code: String,
    pub device_code: String,
}

impl TorboxClient {
    pub fn new(client: reqwest::Client, base: impl Into<String>) -> Self {
        Self {
            client,
            base: base.into(),
        }
    }

    /// Client with the production base URL.
    pub fn production() -> Result<Self> {
        Ok(Self::new(build_client()?, BaseUrls::default().torbox_api))
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base.trim_end_matches('/'), path)
    }

    async fn send<T: for<'de> Deserialize<'de>>(
        &self,
        request: reqwest::RequestBuilder,
        token: Option<&str>,
    ) -> Result<T> {
        let request = match token {
            Some(token) if !token.is_empty() => request.bearer_auth(token),
            _ => request,
        };
        let response = request
            .header(reqwest::header::ACCEPT, "application/json")
            .header(reqwest::header::USER_AGENT, USER_AGENT)
            .send()
            .await?;

        let status = response.status();
        let body = response.text().await.unwrap_or_default();

        if !status.is_success() {
            return Err(api_error("torbox", status.as_u16(), &body));
        }

        let envelope: Envelope<T> = serde_json::from_str(&body).map_err(|e| AppError::Api {
            provider: "torbox",
            status: status.as_u16(),
            message: format!("respuesta ilegible: {e}"),
        })?;

        if !envelope.success {
            let message = envelope
                .error
                .or(envelope.detail)
                .unwrap_or_else(|| "TorBox rechazó la operación".to_string());
            return Err(AppError::Api {
                provider: "torbox",
                status: status.as_u16(),
                message,
            });
        }

        envelope.data.ok_or_else(|| AppError::Api {
            provider: "torbox",
            status: status.as_u16(),
            message: "respuesta sin datos".to_string(),
        })
    }

    // ---- device auth ------------------------------------------------------

    /// Start the device-code flow (UI shows `user_code`).
    pub async fn auth_start(&self) -> Result<DeviceCode> {
        let body: Value = self
            .send(
                self.client
                    .get(self.url("/user/auth/device/start"))
                    .query(&[("app", "TorboxDownloader")]),
                None,
            )
            .await?;
        let user_code = body
            .get("code")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let device_code = body
            .get("device_code")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if device_code.is_empty() {
            return Err(AppError::Validation(
                "TorBox no devolvió un código de dispositivo".to_string(),
            ));
        }
        Ok(DeviceCode {
            user_code,
            device_code,
        })
    }

    /// Poll the token endpoint once; `Ok(None)` while the user has not approved.
    pub async fn auth_poll(&self, device_code: &str) -> Result<Option<String>> {
        let request = self
            .client
            .post(self.url("/user/auth/device/token"))
            .json(&serde_json::json!({ "device_code": device_code }));

        let response = request
            .header(reqwest::header::ACCEPT, "application/json")
            .header(reqwest::header::USER_AGENT, USER_AGENT)
            .send()
            .await?;
        let status = response.status();
        let body = response.text().await.unwrap_or_default();

        if !status.is_success() {
            // Pending approval is reported as an error status by TorBox.
            return Ok(None);
        }

        let Ok(value) = serde_json::from_str::<Value>(&body) else {
            return Ok(None);
        };
        if value.get("success").and_then(Value::as_bool) != Some(true) {
            return Ok(None);
        }
        let token = match value.get("data") {
            Some(Value::String(token)) => token.clone(),
            Some(Value::Object(map)) => map
                .get("access_token")
                .or_else(|| map.get("token"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            _ => String::new(),
        };
        if token.is_empty() {
            Ok(None)
        } else {
            Ok(Some(token))
        }
    }

    /// Fetch the raw torrent list (`/torrents/mylist?bypass_cache=true`).
    pub async fn my_list(&self, token: &str) -> Result<Vec<TorrentInfo>> {
        let data: Value = self
            .send(
                self.client
                    .get(self.url("/torrents/mylist"))
                    .query(&[("bypass_cache", "true")]),
                Some(token),
            )
            .await?;
        Ok(parse_items(&data))
    }

    /// Downloads TorBox is holding until an active slot frees up.
    ///
    /// `/queued/getqueued` is separate from `/torrents/mylist`, so a magnet added
    /// while every slot is busy is invisible to the poll loop unless it is read
    /// here. Failures are non-fatal for the caller: an unavailable queue endpoint
    /// must not break the main list.
    pub async fn queued_downloads(&self, token: &str) -> Result<Vec<QueuedDownload>> {
        let data: Value = self
            .send(
                self.client
                    .get(self.url("/queued/getqueued"))
                    .query(&[("type", "torrent")]),
                Some(token),
            )
            .await?;
        Ok(parse_queued(&data))
    }
}

/// Parse the `data` array of `/queued/getqueued` into [`QueuedDownload`]s.
pub(crate) fn parse_queued(data: &Value) -> Vec<QueuedDownload> {
    let entries = match data {
        Value::Array(entries) => entries.as_slice(),
        Value::Object(_) => std::slice::from_ref(data),
        _ => return Vec::new(),
    };
    entries
        .iter()
        .filter_map(|entry| {
            let id = entry
                .get("id")
                .or_else(|| entry.get("queued_id"))
                .map(json_to_string)
                .unwrap_or_default();
            if id.is_empty() {
                return None;
            }
            let hash = entry
                .get("hash")
                .and_then(Value::as_str)
                .map(|h| h.trim().to_ascii_lowercase())
                .filter(|h| !h.is_empty());
            let name = entry
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            Some(QueuedDownload { id, hash, name })
        })
        .collect()
}

/// Parse a `data` value that may be an array or a single object.
pub(crate) fn parse_items(data: &Value) -> Vec<TorrentInfo> {
    let items: Vec<TorrentInfo> = match data {
        Value::Array(entries) => entries.iter().filter_map(parse_item).collect(),
        Value::Object(_) => parse_item(data).into_iter().collect(),
        _ => Vec::new(),
    };
    items
}

fn parse_item(value: &Value) -> Option<TorrentInfo> {
    let id = value
        .get("id")
        .or_else(|| value.get("torrent_id"))
        .map(json_to_string)
        .unwrap_or_default();
    if id.is_empty() {
        return None;
    }

    let hash = value
        .get("hash")
        .and_then(Value::as_str)
        .map(|h| h.trim().to_ascii_lowercase())
        .filter(|h| !h.is_empty());

    let name = value
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("Pending...")
        .to_string();

    // state = download_state || download_status ||
    //         (download_present ? 'completed' : download_finished ? 'uploading' : 'unknown')
    //
    // TorBox's own docs warn not to use `completed` as the completion signal: a
    // torrent can report `download_finished: true` while `download_present` is
    // still false (e.g. `uploading (no peers)`, with `files: null`). Only
    // `download_present` means a CDN link can be requested, so the fallback (and
    // the readiness override below) key off it.
    let present = truthy(value.get("download_present"));
    let finished = truthy(value.get("download_finished"));
    let state_raw = value
        .get("download_state")
        .and_then(Value::as_str)
        .or_else(|| value.get("download_status").and_then(Value::as_str))
        .map(str::to_string)
        .unwrap_or_else(|| {
            if present {
                "completed".into()
            } else if finished {
                "uploading".into()
            } else {
                "unknown".into()
            }
        });

    let progress = match value.get("progress") {
        Some(Value::Number(n)) => normalise_progress(n.as_f64().unwrap_or(0.0)),
        Some(Value::String(s)) => match s.trim().to_ascii_lowercase().as_str() {
            "completed" | "cached" | "finished" => 100.0,
            _ => s.parse::<f64>().map(normalise_progress).unwrap_or(0.0),
        },
        _ => {
            if TorrentState::parse(&state_raw).is_ready() {
                100.0
            } else {
                0.0
            }
        }
    };

    let files: Vec<TorrentFile> = value
        .get("files")
        .and_then(Value::as_array)
        .map(|entries| entries.iter().filter_map(parse_file).collect())
        .unwrap_or_default();

    let bytes = value
        .get("size")
        .or_else(|| value.get("total_size"))
        .or_else(|| value.get("bytes"))
        .and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
        })
        .unwrap_or_else(|| files.iter().map(|f: &TorrentFile| f.size).sum());

    // `download_present` is the only signal that the files can actually be
    // served: `uploading` alone can still be `present: false` with no file list.
    let mut state = TorrentState::parse(&state_raw);
    if present {
        state = TorrentState::Completed;
    } else if state.is_ready() {
        // Reported finished/ready but the files are not on the CDN yet; keep it
        // in a live state instead of failing "no downloadable files".
        state = TorrentState::Pending;
    }

    Some(TorrentInfo {
        id,
        hash,
        name,
        state,
        progress,
        bytes,
        files,
        links: Vec::new(),
        filename: None,
    })
}

fn parse_file(value: &Value) -> Option<TorrentFile> {
    let id = value.get("id").map(json_to_string).unwrap_or_default();
    let path = value
        .get("name")
        .or_else(|| value.get("path"))
        .and_then(Value::as_str)?
        .to_string();
    let size = value
        .get("size")
        .or_else(|| value.get("bytes"))
        .or_else(|| value.get("filesize"))
        .and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
        })
        .unwrap_or(0);
    Some(TorrentFile { id, path, size })
}

/// `progress` is either 0..1 (fraction) or 0..100 (percent).
fn normalise_progress(raw: f64) -> f64 {
    if raw.is_nan() {
        return 0.0;
    }
    let value = if raw > 0.0 && raw <= 1.0 {
        raw * 100.0
    } else {
        raw
    };
    value.clamp(0.0, 100.0)
}

fn truthy(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().unwrap_or(0.0) != 0.0,
        Some(Value::String(s)) => {
            let s = s.trim().to_ascii_lowercase();
            s == "true" || s == "1"
        }
        _ => false,
    }
}

fn json_to_string(value: &Value) -> String {
    match value {
        Value::String(s) => s.trim().to_string(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

#[async_trait::async_trait]
impl DebridProvider for TorboxClient {
    fn provider(&self) -> Provider {
        Provider::Torbox
    }

    async fn add_magnet(&self, magnet: &str, token: &str) -> Result<AddResult> {
        let data: Value = self
            .send(
                self.client
                    .post(self.url("/torrents/createtorrent"))
                    .form(&[("magnet", magnet), ("seed", "0"), ("allow_zip", "false")]),
                Some(token),
            )
            .await?;

        let id = data
            .get("id")
            .or_else(|| data.get("torrent_id"))
            .map(json_to_string)
            .unwrap_or_default();
        if id.is_empty() {
            return Err(no_id_error());
        }
        Ok(AddResult {
            id,
            hash: data
                .get("hash")
                .and_then(Value::as_str)
                .map(|h| h.trim().to_ascii_lowercase())
                .filter(|h| !h.is_empty()),
            name: data.get("name").and_then(Value::as_str).map(str::to_string),
            already_existed: false,
        })
    }

    async fn add_torrent_file(&self, path: &Path, token: &str) -> Result<AddResult> {
        let bytes = tokio::fs::read(path).await?;
        let filename = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "file.torrent".to_string());
        let part = reqwest::multipart::Part::bytes(bytes)
            .file_name(filename)
            .mime_str("application/x-bittorrent")?;
        let form = reqwest::multipart::Form::new()
            .part("file", part)
            .text("seed", "0")
            .text("allow_zip", "false");

        let data: Value = self
            .send(
                self.client
                    .post(self.url("/torrents/createtorrent"))
                    .multipart(form),
                Some(token),
            )
            .await?;

        let id = data
            .get("id")
            .or_else(|| data.get("torrent_id"))
            .map(json_to_string)
            .unwrap_or_default();
        if id.is_empty() {
            return Err(no_id_error());
        }
        Ok(AddResult {
            id,
            hash: data
                .get("hash")
                .and_then(Value::as_str)
                .map(|h| h.trim().to_ascii_lowercase()),
            name: data.get("name").and_then(Value::as_str).map(str::to_string),
            already_existed: false,
        })
    }

    async fn list_torrents(&self, token: &str) -> Result<Vec<TorrentInfo>> {
        self.my_list(token).await
    }

    async fn torrent_info(&self, id: &str, token: &str) -> Result<TorrentInfo> {
        let data: Value = self
            .send(
                self.client
                    .get(self.url("/torrents/mylist"))
                    .query(&[("id", id)]),
                Some(token),
            )
            .await?;
        parse_items(&data)
            .into_iter()
            .next()
            .ok_or_else(|| AppError::NotFound(format!("torrent TorBox {id}")))
    }

    async fn select_all_files(&self, _id: &str, _token: &str, _info: &TorrentInfo) -> Result<()> {
        // TorBox starts downloading automatically; nothing to select.
        Ok(())
    }

    async fn resolve_downloads(
        &self,
        info: &TorrentInfo,
        token: &str,
        allow_any_file: bool,
    ) -> Result<Vec<DownloadFile>> {
        let files = info.selectable_files(allow_any_file);
        if files.is_empty() {
            return Err(AppError::NoVideoFile);
        }

        let mut out = Vec::with_capacity(files.len());
        for file in files {
            let mut last_error: Option<AppError> = None;
            for attempt in 1..=ATTEMPTS {
                let request = self.client.get(self.url("/torrents/requestdl")).query(&[
                    ("torrent_id", info.id.as_str()),
                    ("file_id", file.id.as_str()),
                    ("token", token),
                ]);
                match self.send::<Value>(request, Some(token)).await {
                    Ok(Value::String(url)) => {
                        out.push(DownloadFile {
                            url,
                            file_name: file.base_name().to_string(),
                            size: file.size,
                            file_id: Some(file.id.clone()),
                        });
                        last_error = None;
                        break;
                    }
                    Ok(other) => {
                        last_error = Some(AppError::Api {
                            provider: "torbox",
                            status: 200,
                            message: format!("requestdl devolvió {other}"),
                        });
                    }
                    Err(err) => last_error = Some(err),
                }
                if attempt < ATTEMPTS {
                    tokio::time::sleep(Duration::from_millis(u64::from(attempt) * 2000)).await;
                }
            }
            if let Some(err) = last_error {
                return Err(AppError::Api {
                    provider: "torbox",
                    status: 200,
                    message: format!(
                        "TorBox no devolvió un enlace para {}: {err}",
                        file.base_name()
                    ),
                });
            }
        }
        Ok(out)
    }

    async fn delete_torrent(&self, id: &str, token: &str) -> Result<()> {
        // The endpoint takes a JSON body: form-encoding answers `422
        // "Input should be a valid dictionary or object"`, so a cancel used to
        // leave the torrent (and its active slot) on the account.
        let torrent_id: i64 = id
            .parse()
            .map_err(|_| AppError::Validation(format!("id de torrent TorBox inválido: {id}")))?;
        let _: Value = self
            .send(
                self.client
                    .post(self.url("/torrents/controltorrent"))
                    .json(&serde_json::json!({
                        "torrent_id": torrent_id,
                        "operation": "delete",
                    })),
                Some(token),
            )
            .await?;
        Ok(())
    }

    async fn delete_queued(&self, queued_id: &str, token: &str) -> Result<()> {
        let queued_id: i64 = queued_id.parse().map_err(|_| {
            AppError::Validation(format!("id de descarga en cola inválido: {queued_id}"))
        })?;
        let _: Value = self
            .send(
                self.client
                    .post(self.url("/queued/controlqueued"))
                    .json(&serde_json::json!({
                        "queued_id": queued_id,
                        "operation": "delete",
                    })),
                Some(token),
            )
            .await?;
        Ok(())
    }

    async fn list_queued(&self, token: &str) -> Result<Vec<QueuedDownload>> {
        self.queued_downloads(token).await
    }

    async fn user_info(&self, token: &str) -> Result<UserInfo> {
        let data: Value = self
            .send(self.client.get(self.url("/user/me")), Some(token))
            .await?;
        Ok(UserInfo {
            identity: data
                .get("email")
                .or_else(|| data.get("username"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            plan: data.get("plan").map(json_to_string).unwrap_or_default(),
            premium: truthy(data.get("premium")),
        })
    }

    async fn has_hash(&self, hash: &str, token: &str) -> Result<bool> {
        let wanted = hash.trim().to_ascii_lowercase();
        Ok(self.my_list(token).await?.iter().any(|item| {
            item.hash.as_deref() == Some(wanted.as_str()) || item.hash.as_deref() == Some(hash)
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_completed_item_with_files() {
        let json = serde_json::json!({
            "id": 12345,
            "hash": "AABBCCDDEEFF00112233445566778899AABBCCDD",
            "name": "Show.S01.1080p",
            "download_state": "completed",
            "progress": 1,
            "download_finished": true,
            "download_present": true,
            "files": [
                {"id": 7, "name": "Show/Show.S01E01.mkv", "size": 1500000000u64},
                {"id": 8, "name": "Show/notes.txt", "size": 100u64}
            ]
        });
        let info = parse_item(&json).expect("item");
        assert_eq!(info.id, "12345");
        assert_eq!(
            info.hash.as_deref(),
            Some("aabbccddeeff00112233445566778899aabbccdd"),
            "hash must be lowercased"
        );
        assert!(info.state.is_ready());
        assert_eq!(info.progress, 100.0, "fraction 1.0 normalises to 100%");
        assert_eq!(info.files.len(), 2);
        assert_eq!(info.video_files().len(), 1);
        assert_eq!(info.bytes, 1500000100);
    }

    #[test]
    fn parses_percent_progress_and_finished_fallback() {
        let json = serde_json::json!({
            "id": "9",
            "download_finished": true,
            "progress": 42.5
        });
        let info = parse_item(&json).expect("item");
        assert_eq!(info.progress, 42.5);
        assert!(
            !info.state.is_ready(),
            "finished without download_present is not downloadable"
        );
    }

    /// The reported torrent: finished and seeding but `download_present: false`
    /// with `files: null`. It must not be treated as ready (no CDN link exists),
    /// and it must not be an error either — it is still finishing.
    #[test]
    fn finished_but_not_present_is_not_ready() {
        let json = serde_json::json!({
            "id": 2002,
            "hash": "AABBCCDDEEFF00112233445566778899AABBCCDD",
            "name": "Example.Release.2026.1080p.WEB-DL.x264-GRP",
            "download_state": "uploading (no peers)",
            "download_finished": true,
            "download_present": false,
            "progress": 1,
            "size": 1065942194u64,
            "files": null
        });
        let info = parse_item(&json).expect("item");
        assert!(
            !info.state.is_ready(),
            "download_present=false must never be ready"
        );
        assert!(
            !info.state.is_terminal_error(),
            "still finishing is not a terminal error"
        );
        assert_eq!(info.state, TorrentState::Pending);
        assert!(info.files.is_empty());
        assert_eq!(info.bytes, 1_065_942_194, "size comes from the record");
        assert_eq!(info.progress, 100.0);
    }

    /// Only `download_present: true` unlocks the download, whatever the wording.
    #[test]
    fn download_present_marks_the_torrent_ready() {
        let json = serde_json::json!({
            "id": 1,
            "download_state": "uploading (no peers)",
            "download_finished": true,
            "download_present": true,
            "progress": 1,
            "files": [{"id": 3, "name": "Show/e1.mkv", "size": 500u64}]
        });
        let info = parse_item(&json).expect("item");
        assert!(info.state.is_ready());
        assert_eq!(info.files.len(), 1);
    }

    #[test]
    fn items_accept_array_or_single_object() {
        let one = serde_json::json!({"id": 1, "download_state": "downloading"});
        let many = serde_json::json!([{"id": 1}, {"id": 2}]);
        assert_eq!(parse_items(&one).len(), 1);
        assert_eq!(parse_items(&many).len(), 2);
        assert!(parse_items(&serde_json::json!(null)).is_empty());
    }

    #[test]
    fn item_without_id_is_dropped() {
        assert!(parse_item(&serde_json::json!({"name": "x"})).is_none());
    }

    #[test]
    fn progress_clamps_and_never_nan() {
        assert_eq!(normalise_progress(0.5), 50.0);
        assert_eq!(normalise_progress(150.0), 100.0);
        assert_eq!(normalise_progress(-3.0), 0.0);
        assert_eq!(normalise_progress(f64::NAN), 0.0);
    }
}
