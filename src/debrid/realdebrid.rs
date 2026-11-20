//! Real-Debrid API client (REST `1.0` + OAuth `v2`).
//!
//! Contract derived from `electron/realdebrid.ts` (see `docs/port-spec.md` §1.2):
//! `Authorization: Bearer <token>`, `401/403` maps to an auth error, magnets need
//! an explicit `selectFiles` step, and download links must be unrestricted via
//! `POST /unrestrict/link` before they can be fetched.

use std::path::Path;
use std::time::Duration;

use serde::Deserialize;
use serde_json::Value;

use super::{
    AddResult, BaseUrls, DebridProvider, DownloadFile, TorrentFile, TorrentInfo, TorrentState,
    UserInfo, no_id_error,
};
use crate::db::Provider;
use crate::error::{AppError, Result};
use crate::http::{api_error, build_client};

/// Public open-source client id used by the original app.
pub const OPENSOURCE_CLIENT_ID: &str = "X245A4XAIBGVM";
const DEVICE_GRANT: &str = "http://oauth.net/grant_type/device/1.0";
const ATTEMPTS: u32 = 3;

/// Real-Debrid client.
#[derive(Clone)]
pub struct RealdebridClient {
    client: reqwest::Client,
    rest: String,
    oauth: String,
}

/// Real-Debrid device authorisation payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceCode {
    pub user_code: String,
    pub device_code: String,
    pub verification_url: String,
}

/// Tokens obtained after the user approves the device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tokens {
    pub access_token: String,
    pub refresh_token: String,
    pub client_id: String,
    pub client_secret: String,
}

impl RealdebridClient {
    pub fn new(client: reqwest::Client, rest: impl Into<String>, oauth: impl Into<String>) -> Self {
        Self {
            client,
            rest: rest.into(),
            oauth: oauth.into(),
        }
    }

    pub fn production() -> Result<Self> {
        let base = BaseUrls::default();
        Ok(Self::new(
            build_client()?,
            base.realdebrid_api,
            base.realdebrid_oauth,
        ))
    }

    fn rest_url(&self, path: &str) -> String {
        format!("{}{}", self.rest.trim_end_matches('/'), path)
    }

    fn oauth_url(&self, path: &str) -> String {
        format!("{}{}", self.oauth.trim_end_matches('/'), path)
    }

    /// REST call returning the raw body.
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
            .header(reqwest::header::USER_AGENT, "TorDownloader/2.0")
            .send()
            .await?;

        let status = response.status().as_u16();
        let body = response.text().await.unwrap_or_default();

        if status == 401 || status == 403 {
            return Err(AppError::Api {
                provider: "realdebrid",
                status,
                message: "token de Real-Debrid inválido o caducado".to_string(),
            });
        }
        if !(200..300).contains(&status) {
            return Err(api_error(
                "realdebrid",
                status,
                &extract_error_message(&body),
            ));
        }
        serde_json::from_str::<T>(&body).map_err(|e| AppError::Api {
            provider: "realdebrid",
            status,
            message: format!("respuesta ilegible: {e}"),
        })
    }

    /// OAuth call returning the raw body.
    async fn send_oauth(&self, request: reqwest::RequestBuilder) -> Result<(u16, Value)> {
        let response = request
            .header(reqwest::header::ACCEPT, "application/json")
            .header(reqwest::header::USER_AGENT, "TorDownloader/2.0")
            .send()
            .await?;
        let status = response.status().as_u16();
        let body = response.text().await.unwrap_or_default();
        let value = serde_json::from_str::<Value>(&body).unwrap_or(Value::Null);
        Ok((status, value))
    }

    // ---- device auth ------------------------------------------------------

    pub async fn auth_start(&self) -> Result<DeviceCode> {
        let (status, value) = self
            .send_oauth(self.client.get(self.oauth_url("/device/code")).query(&[
                ("client_id", OPENSOURCE_CLIENT_ID),
                ("new_credentials", "yes"),
            ]))
            .await?;
        if !(200..300).contains(&status) {
            return Err(api_error("realdebrid", status, &value.to_string()));
        }
        let device_code = value
            .get("device_code")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if device_code.is_empty() {
            return Err(AppError::Validation(
                "Real-Debrid no devolvió un código de dispositivo".to_string(),
            ));
        }
        Ok(DeviceCode {
            user_code: value
                .get("user_code")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            device_code,
            verification_url: value
                .get("verification_url")
                .and_then(Value::as_str)
                .unwrap_or("https://real-debrid.com/device")
                .to_string(),
        })
    }

    /// One poll: `Ok(None)` while the user has not approved yet.
    ///
    /// Ports the original two-step flow: `/device/credentials` then `/token`.
    pub async fn auth_poll(&self, device_code: &str) -> Result<Option<Tokens>> {
        let (status, creds) = self
            .send_oauth(
                self.client
                    .get(self.oauth_url("/device/credentials"))
                    .query(&[("client_id", OPENSOURCE_CLIENT_ID), ("code", device_code)]),
            )
            .await?;

        // 400/403 => authorization still pending (not an error for the UI).
        if status == 400 || status == 403 {
            return Ok(None);
        }
        if !(200..300).contains(&status) {
            return Err(api_error("realdebrid", status, &creds.to_string()));
        }

        let client_id = creds
            .get("client_id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let client_secret = creds
            .get("client_secret")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if client_id.is_empty() || client_secret.is_empty() {
            return Err(AppError::Validation(
                "respuesta de credenciales inválida".to_string(),
            ));
        }

        let (status, token) = self
            .send_oauth(self.client.post(self.oauth_url("/token")).form(&[
                ("client_id", client_id.as_str()),
                ("client_secret", client_secret.as_str()),
                ("code", device_code),
                ("grant_type", DEVICE_GRANT),
            ]))
            .await?;

        if !(200..300).contains(&status) {
            return Err(AppError::Validation(format!(
                "no se pudo obtener el token: {}",
                extract_error_message(&token.to_string())
            )));
        }

        let access_token = token
            .get("access_token")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if access_token.is_empty() {
            return Err(AppError::Validation(
                "la respuesta no incluyó access_token".to_string(),
            ));
        }

        Ok(Some(Tokens {
            access_token,
            refresh_token: token
                .get("refresh_token")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            client_id,
            client_secret,
        }))
    }
}

fn extract_error_message(body: &str) -> String {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| {
            v.get("error")
                .or_else(|| v.get("error_details"))
                .or_else(|| v.get("message"))
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_else(|| body.to_string())
}

/// Parse one `/torrents` item (or `/torrents/info/{id}` body).
pub(crate) fn parse_item(value: &Value) -> Option<TorrentInfo> {
    let id = value
        .get("id")
        .map(|v| match v {
            Value::String(s) => s.trim().to_string(),
            Value::Number(n) => n.to_string(),
            _ => String::new(),
        })
        .unwrap_or_default();
    if id.is_empty() {
        return None;
    }

    let hash = value
        .get("hash")
        .and_then(Value::as_str)
        .map(|h| h.trim().to_ascii_lowercase())
        .filter(|h| !h.is_empty());

    let filename = value
        .get("filename")
        .and_then(Value::as_str)
        .map(str::to_string);
    let name = value
        .get("filename")
        .or_else(|| value.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("Pending...")
        .to_string();

    let status_raw = value
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("unknown");

    let progress = value
        .get("progress")
        .and_then(|v| {
            v.as_f64()
                .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
        })
        .map(|p| p.clamp(0.0, 100.0))
        .unwrap_or_else(|| {
            if TorrentState::parse(status_raw).is_ready() {
                100.0
            } else {
                0.0
            }
        });

    let bytes = value
        .get("bytes")
        .or_else(|| value.get("original_bytes"))
        .and_then(|v| {
            v.as_u64()
                .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
        })
        .unwrap_or(0);

    let links = value
        .get("links")
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .filter_map(Value::as_str)
                .filter(|link| link.starts_with("http"))
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();

    let files = value
        .get("files")
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .map(|entry| {
                    let id = entry
                        .get("id")
                        .map(|v| match v {
                            Value::Number(n) => n.to_string(),
                            Value::String(s) => s.clone(),
                            _ => String::new(),
                        })
                        .unwrap_or_default();
                    let path = entry
                        .get("path")
                        .or_else(|| entry.get("name"))
                        .and_then(Value::as_str)
                        .unwrap_or_default()
                        .to_string();
                    TorrentFile {
                        id,
                        path,
                        size: entry
                            .get("bytes")
                            .or_else(|| entry.get("size"))
                            .and_then(Value::as_u64)
                            .unwrap_or(0),
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    Some(TorrentInfo {
        id,
        hash,
        name,
        state: TorrentState::parse(status_raw),
        progress,
        bytes,
        files,
        links,
        filename,
    })
}

#[async_trait::async_trait]
impl DebridProvider for RealdebridClient {
    fn provider(&self) -> Provider {
        Provider::Realdebrid
    }

    async fn add_magnet(&self, magnet: &str, token: &str) -> Result<AddResult> {
        let data: Value = self
            .send(
                self.client
                    .post(self.rest_url("/torrents/addMagnet"))
                    .form(&[("magnet", magnet)]),
                Some(token),
            )
            .await?;
        let id = data
            .get("id")
            .map(|v| match v {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                _ => String::new(),
            })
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
            name: data
                .get("filename")
                .and_then(Value::as_str)
                .map(str::to_string),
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
        let form = reqwest::multipart::Form::new().part("file", part);

        let data: Value = self
            .send(
                self.client
                    .put(self.rest_url("/torrents/addTorrent"))
                    .multipart(form),
                Some(token),
            )
            .await?;
        let id = data
            .get("id")
            .map(|v| match v {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                _ => String::new(),
            })
            .unwrap_or_default();
        if id.is_empty() {
            return Err(no_id_error());
        }
        Ok(AddResult {
            id,
            hash: None,
            name: data
                .get("filename")
                .and_then(Value::as_str)
                .map(str::to_string),
            already_existed: false,
        })
    }

    async fn list_torrents(&self, token: &str) -> Result<Vec<TorrentInfo>> {
        let data: Value = self
            .send(self.client.get(self.rest_url("/torrents")), Some(token))
            .await?;
        Ok(match data {
            Value::Array(entries) => entries.iter().filter_map(parse_item).collect(),
            Value::Object(_) => parse_item(&data).into_iter().collect(),
            _ => Vec::new(),
        })
    }

    async fn torrent_info(&self, id: &str, token: &str) -> Result<TorrentInfo> {
        let data: Value = self
            .send(
                self.client
                    .get(self.rest_url(&format!("/torrents/info/{id}"))),
                Some(token),
            )
            .await?;
        parse_item(&data).ok_or_else(|| AppError::NotFound(format!("torrent Real-Debrid {id}")))
    }

    async fn select_all_files(&self, id: &str, token: &str, info: &TorrentInfo) -> Result<()> {
        let ids: Vec<String> = info
            .files
            .iter()
            .map(|f| f.id.clone())
            .filter(|id| !id.is_empty())
            .collect();
        if ids.is_empty() {
            return Err(AppError::Validation(
                "Real-Debrid no devolvió archivos que seleccionar".to_string(),
            ));
        }
        let joined = ids.join(",");
        let _: Value = self
            .send(
                self.client
                    .post(self.rest_url(&format!("/torrents/selectFiles/{id}")))
                    .form(&[("files", joined.as_str())]),
                Some(token),
            )
            .await?;
        Ok(())
    }

    async fn resolve_downloads(
        &self,
        info: &TorrentInfo,
        token: &str,
        // Real-Debrid already returns a link per file, video or not.
        _allow_any_file: bool,
    ) -> Result<Vec<DownloadFile>> {
        if info.links.is_empty() {
            return Err(AppError::Api {
                provider: "realdebrid",
                status: 200,
                message: "Real-Debrid no devolvió enlaces para este torrent".to_string(),
            });
        }

        let mut out = Vec::new();
        for (index, link) in info.links.iter().enumerate() {
            let mut last_error: Option<AppError> = None;
            for attempt in 1..=ATTEMPTS {
                let result: Result<Value> = self
                    .send(
                        self.client
                            .post(self.rest_url("/unrestrict/link"))
                            .form(&[("link", link.as_str())]),
                        Some(token),
                    )
                    .await;
                match result {
                    Ok(value) => {
                        let url = value
                            .get("download")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_string();
                        if url.is_empty() {
                            last_error = Some(AppError::Validation(format!(
                                "respuesta sin URL de descarga para el enlace {}/{}",
                                index + 1,
                                info.links.len()
                            )));
                        } else {
                            let filename = value
                                .get("filename")
                                .and_then(Value::as_str)
                                .map(str::to_string)
                                .unwrap_or_else(|| {
                                    url.rsplit('/').next().unwrap_or("archivo").to_string()
                                });
                            let size = value.get("filesize").and_then(Value::as_u64).unwrap_or(0);
                            out.push(DownloadFile {
                                url,
                                file_name: filename,
                                size,
                                file_id: None,
                            });
                            last_error = None;
                            break;
                        }
                    }
                    Err(err) => last_error = Some(err),
                }
                if attempt < ATTEMPTS {
                    tokio::time::sleep(Duration::from_millis(u64::from(attempt) * 2000)).await;
                }
            }
            if let Some(err) = last_error {
                tracing::warn!(link = index + 1, error = %err, "no se pudo des-restringir el enlace");
            }
        }

        if out.is_empty() {
            return Err(AppError::Api {
                provider: "realdebrid",
                status: 200,
                message: format!(
                    "no se pudo des-restringir ninguno de los {} enlaces",
                    info.links.len()
                ),
            });
        }
        Ok(out)
    }

    async fn delete_torrent(&self, id: &str, token: &str) -> Result<()> {
        let _: Value = self
            .send(
                self.client
                    .delete(self.rest_url(&format!("/torrents/delete/{id}"))),
                Some(token),
            )
            .await?;
        Ok(())
    }

    async fn user_info(&self, token: &str) -> Result<UserInfo> {
        let data: Value = self
            .send(self.client.get(self.rest_url("/user")), Some(token))
            .await?;
        Ok(UserInfo {
            identity: data
                .get("email")
                .or_else(|| data.get("username"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            plan: data
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            premium: data
                .get("premium")
                .and_then(|v| v.as_i64().map(|n| n > 0).or_else(|| v.as_bool()))
                .unwrap_or(false),
        })
    }

    async fn has_hash(&self, hash: &str, token: &str) -> Result<bool> {
        let wanted = hash.trim().to_ascii_lowercase();
        Ok(self
            .list_torrents(token)
            .await?
            .iter()
            .any(|item| item.hash.as_deref() == Some(wanted.as_str())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_torrent_info_with_links_and_files() {
        let json = serde_json::json!({
            "id": "ABCDEF",
            "hash": "00112233445566778899AABBCCDDEEFF00112233",
            "status": "downloaded",
            "filename": "Show.S01E01.mkv",
            "bytes": 1234,
            "progress": 100,
            "links": ["https://real-debrid.com/d/AAA", "not-a-link"],
            "files": [{"id": 1, "path": "/Show.S01E01.mkv", "bytes": 1234}]
        });
        let info = parse_item(&json).expect("info");
        assert_eq!(info.id, "ABCDEF");
        assert!(info.state.is_ready());
        assert_eq!(info.links.len(), 1, "non-http entries are dropped");
        assert_eq!(info.files.len(), 1);
        assert_eq!(info.filename.as_deref(), Some("Show.S01E01.mkv"));
        assert_eq!(
            info.hash.as_deref(),
            Some("00112233445566778899aabbccddeeff00112233")
        );
    }

    #[test]
    fn numeric_ids_are_stringified() {
        let json = serde_json::json!({"id": 98765, "status": "magnet_conversion", "files": [{"id": 3, "path": "a.mkv", "bytes": 5}]});
        let info = parse_item(&json).expect("info");
        assert_eq!(info.id, "98765");
        assert_eq!(info.state, TorrentState::MagnetConversion);
        assert_eq!(info.files[0].id, "3");
    }

    #[test]
    fn error_message_extraction_prefers_api_fields() {
        assert_eq!(
            extract_error_message(r#"{"error":"bad_token","error_code":8}"#),
            "bad_token"
        );
        assert_eq!(extract_error_message("plain text"), "plain text");
    }

    #[test]
    fn missing_id_is_rejected() {
        assert!(parse_item(&serde_json::json!({"status":"downloaded"})).is_none());
    }
}
