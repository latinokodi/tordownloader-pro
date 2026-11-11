//! Debrid account linking via **Token Auth** (device / OAuth flow).
//!
//! Ported from the Electron originals (`electron/realdebrid.ts` device flow and
//! the TorBox `user/auth/device/*` handlers in `electron/main.ts`). API keys are
//! not used to authorize an account: every provider issues a short user code plus
//! a verification URL, the user approves in a browser, and the app polls until a
//! token is issued.
//!
//! The token (and Real-Debrid's refresh/client credentials) is stored **only** in
//! the [`SecretStore`] (Windows Credential Manager) — never in SQLite, never in
//! logs, never in `Debug` output. A Tauri command reports only *whether* a token
//! is linked; the value never crosses the bridge.
//!
//! Protocols:
//! * Real-Debrid: `GET {oauth}/device/code` → `GET {oauth}/device/credentials`
//!   (pending while the user has not approved) → `POST {oauth}/token` (form,
//!   `grant_type=http://oauth.net/grant_type/device/1.0`).
//! * TorBox: `GET {api}/user/auth/device/start?app=TorDownloader` →
//!   `POST {api}/user/auth/device/token` body `{"device_code": "…"}`.

use std::fmt;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::db::Provider;
use crate::error::{AppError, Result};
use crate::secrets::{self, SecretStore};

/// Open-source client id Real-Debrid publishes for public apps.
pub const RD_OPENSOURCE_CLIENT_ID: &str = "X245A4XAIBGVM";
/// Device grant type required by Real-Debrid's token endpoint.
pub const RD_DEVICE_GRANT: &str = "http://oauth.net/grant_type/device/1.0";
/// App name TorBox shows on its verification page.
pub const TORBOX_APP_NAME: &str = "TorDownloader";

/// What the UI needs to complete the authorization.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceAuth {
    /// Code the user types on the provider's page (`POWCSG3L`).
    pub user_code: String,
    /// Page where the code is entered (`https://real-debrid.com/device`).
    pub verification_url: String,
    /// Opaque token used for polling; never logged.
    pub device_code: String,
    /// Seconds between polls (provider-requested).
    pub interval_secs: u64,
    /// Lifetime of the device code.
    pub expires_in: u64,
}

impl fmt::Debug for DeviceAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DeviceAuth")
            .field("user_code", &self.user_code)
            .field("verification_url", &self.verification_url)
            .field("device_code", &"***")
            .field("interval_secs", &self.interval_secs)
            .field("expires_in", &self.expires_in)
            .finish()
    }
}

/// One poll result. `Pending`/`SlowDown` mean "keep polling".
#[derive(Clone, PartialEq, Eq)]
pub enum AuthPoll {
    /// User has not approved yet.
    Pending,
    /// Provider asked us to increase the polling interval.
    SlowDown,
    /// Token issued and persisted in the secret store.
    Success { token: String, account: String },
    /// The device code expired; start over.
    Expired,
    /// The user explicitly denied the request.
    Denied,
}

impl AuthPoll {
    /// Stable status string for the UI/DTO (`pending`, `success`, …).
    pub fn status(&self) -> &'static str {
        match self {
            AuthPoll::Pending => "pending",
            AuthPoll::SlowDown => "slow_down",
            AuthPoll::Success { .. } => "success",
            AuthPoll::Expired => "expired",
            AuthPoll::Denied => "denied",
        }
    }
}

impl fmt::Debug for AuthPoll {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AuthPoll::Pending => write!(f, "Pending"),
            AuthPoll::SlowDown => write!(f, "SlowDown"),
            AuthPoll::Success { account, .. } => f
                .debug_struct("Success")
                .field("token", &"***")
                .field("account", account)
                .finish(),
            AuthPoll::Expired => write!(f, "Expired"),
            AuthPoll::Denied => write!(f, "Denied"),
        }
    }
}

/// Provider-agnostic Token Auth client.
#[async_trait::async_trait]
pub trait TokenAuth: Send + Sync {
    fn provider(&self) -> Provider;

    /// Ask the provider for a user code + verification URL.
    async fn start(&self, http: &reqwest::Client) -> Result<DeviceAuth>;

    /// Poll once; on success the token is already saved in the secret store.
    async fn poll(&self, http: &reqwest::Client, device_code: &str) -> Result<AuthPoll>;
}

/// Secret-store key that holds the access token for a provider.
pub fn token_key(provider: Provider) -> &'static str {
    match provider {
        Provider::Torbox => secrets::KEY_TORBOX,
        Provider::Realdebrid => secrets::KEY_REALDEBRID,
    }
}

/// Persist an access token in the secret store (never in SQLite).
pub fn store_token(store: &dyn SecretStore, provider: Provider, token: &str) -> Result<()> {
    store.set(token_key(provider), token.trim())
}

/// Real-Debrid device authorization.
pub struct RealdebridAuth {
    oauth_base: String,
    api_base: String,
    store: Arc<dyn SecretStore>,
}

impl RealdebridAuth {
    pub fn new(
        oauth_base: impl Into<String>,
        api_base: impl Into<String>,
        store: Arc<dyn SecretStore>,
    ) -> Self {
        Self {
            oauth_base: oauth_base.into(),
            api_base: api_base.into(),
            store,
        }
    }

    /// Client bound to the production endpoints.
    pub fn production(store: Arc<dyn SecretStore>) -> Self {
        let urls = crate::debrid::BaseUrls::default();
        Self::new(urls.realdebrid_oauth, urls.realdebrid_api, store)
    }
}

#[async_trait::async_trait]
impl TokenAuth for RealdebridAuth {
    fn provider(&self) -> Provider {
        Provider::Realdebrid
    }

    async fn start(&self, http: &reqwest::Client) -> Result<DeviceAuth> {
        let url = format!(
            "{}/device/code?client_id={}&new_credentials=yes",
            self.oauth_base.trim_end_matches('/'),
            urlencoding::encode(RD_OPENSOURCE_CLIENT_ID)
        );
        let response = http.get(&url).send().await?;
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(crate::http::api_error("realdebrid", status.as_u16(), &body));
        }
        parse_rd_device_code(&body)
    }

    async fn poll(&self, http: &reqwest::Client, device_code: &str) -> Result<AuthPoll> {
        let oauth = self.oauth_base.trim_end_matches('/');

        // Step 1: per-user client credentials become available once approved.
        let credentials_url = format!(
            "{oauth}/device/credentials?client_id={}&code={}",
            urlencoding::encode(RD_OPENSOURCE_CLIENT_ID),
            urlencoding::encode(device_code)
        );
        let response = http.get(&credentials_url).send().await?;
        let status = response.status().as_u16();
        let body = response.text().await.unwrap_or_default();
        if !(200..300).contains(&status) {
            return map_rd_error(status, &body);
        }
        let Some((client_id, client_secret)) = parse_rd_credentials(&body)? else {
            return Ok(AuthPoll::Pending);
        };

        // Step 2: exchange the device code for an access token.
        let form = [
            ("client_id", client_id.as_str()),
            ("client_secret", client_secret.as_str()),
            ("code", device_code),
            ("grant_type", RD_DEVICE_GRANT),
        ];
        let response = http
            .post(format!("{oauth}/token"))
            .form(&form)
            .send()
            .await?;
        let status = response.status().as_u16();
        let body = response.text().await.unwrap_or_default();
        if !(200..300).contains(&status) {
            return map_rd_error(status, &body);
        }

        let (token, refresh) = parse_rd_token(&body)?;
        store_token(self.store.as_ref(), Provider::Realdebrid, &token)?;
        if let Some(refresh) = refresh {
            self.store.set(secrets::KEY_REALDEBRID_REFRESH, &refresh)?;
        }
        self.store
            .set(secrets::KEY_REALDEBRID_CLIENT_ID, &client_id)?;
        self.store
            .set(secrets::KEY_REALDEBRID_CLIENT_SECRET, &client_secret)?;

        let account = fetch_account(http, &self.api_base, Provider::Realdebrid, &token).await;
        tracing::info!(provider = "realdebrid", "cuenta de debrid vinculada");
        Ok(AuthPoll::Success { token, account })
    }
}

/// TorBox device authorization.
pub struct TorboxAuth {
    api_base: String,
    store: Arc<dyn SecretStore>,
}

impl TorboxAuth {
    pub fn new(api_base: impl Into<String>, store: Arc<dyn SecretStore>) -> Self {
        Self {
            api_base: api_base.into(),
            store,
        }
    }

    pub fn production(store: Arc<dyn SecretStore>) -> Self {
        Self::new(crate::debrid::BaseUrls::default().torbox_api, store)
    }
}

#[async_trait::async_trait]
impl TokenAuth for TorboxAuth {
    fn provider(&self) -> Provider {
        Provider::Torbox
    }

    async fn start(&self, http: &reqwest::Client) -> Result<DeviceAuth> {
        let url = format!(
            "{}/user/auth/device/start?app={}",
            self.api_base.trim_end_matches('/'),
            urlencoding::encode(TORBOX_APP_NAME)
        );
        let response = http.get(&url).send().await?;
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(crate::http::api_error("torbox", status.as_u16(), &body));
        }
        parse_torbox_device(&body)
    }

    async fn poll(&self, http: &reqwest::Client, device_code: &str) -> Result<AuthPoll> {
        let url = format!(
            "{}/user/auth/device/token",
            self.api_base.trim_end_matches('/')
        );
        let response = http
            .post(&url)
            .json(&serde_json::json!({ "device_code": device_code }))
            .send()
            .await?;
        let status = response.status().as_u16();
        let body = response.text().await.unwrap_or_default();

        match parse_torbox_token(status, &body)? {
            TorboxToken::Success(token) => {
                store_token(self.store.as_ref(), Provider::Torbox, &token)?;
                let account = fetch_account(http, &self.api_base, Provider::Torbox, &token).await;
                tracing::info!(provider = "torbox", "cuenta de debrid vinculada");
                Ok(AuthPoll::Success { token, account })
            }
            TorboxToken::Pending => Ok(AuthPoll::Pending),
            TorboxToken::SlowDown => Ok(AuthPoll::SlowDown),
            TorboxToken::Expired => Ok(AuthPoll::Expired),
            TorboxToken::Denied => Ok(AuthPoll::Denied),
        }
    }
}

// ---------------------------------------------------------------------------
// Pure parsers / mappers (offline-testable)
// ---------------------------------------------------------------------------

/// Parse Real-Debrid's `device/code` response.
///
/// Real payload:
/// ```json
/// {"device_code":"NSIPYAG…","user_code":"POWCSG3L","interval":5,"expires_in":900,
///  "verification_url":"https://real-debrid.com/device"}
/// ```
pub fn parse_rd_device_code(body: &str) -> Result<DeviceAuth> {
    let value: serde_json::Value = serde_json::from_str(body)?;
    let user_code = text_field(&value, &["user_code"]);
    let device_code = text_field(&value, &["device_code"]);
    if user_code.is_empty() || device_code.is_empty() {
        return Err(AppError::Validation(
            "Real-Debrid no devolvió un código de dispositivo válido".to_string(),
        ));
    }
    Ok(DeviceAuth {
        user_code,
        verification_url: non_empty(text_field(&value, &["verification_url"]))
            .unwrap_or_else(|| "https://real-debrid.com/device".to_string()),
        device_code,
        interval_secs: number_field(&value, &["interval"]).unwrap_or(5),
        expires_in: number_field(&value, &["expires_in"]).unwrap_or(900),
    })
}

/// Parse `device/credentials`.
///
/// While the user has not approved, Real-Debrid answers **200 with nulls**
/// (`{"client_id": null, "client_secret": null}`); `None` means "keep polling".
pub fn parse_rd_credentials(body: &str) -> Result<Option<(String, String)>> {
    let value: serde_json::Value = serde_json::from_str(body)?;
    let client_id = text_field(&value, &["client_id"]);
    let client_secret = text_field(&value, &["client_secret"]);
    if client_id.is_empty() || client_secret.is_empty() {
        return Ok(None);
    }
    Ok(Some((client_id, client_secret)))
}

/// Parse the OAuth token response into `(access_token, refresh_token)`.
pub fn parse_rd_token(body: &str) -> Result<(String, Option<String>)> {
    let value: serde_json::Value = serde_json::from_str(body)?;
    let access = text_field(&value, &["access_token"]);
    if access.is_empty() {
        return Err(AppError::Validation(
            "Real-Debrid no devolvió un token de acceso".to_string(),
        ));
    }
    Ok((access, non_empty(text_field(&value, &["refresh_token"]))))
}

/// Map a Real-Debrid OAuth failure to a poll state.
///
/// Real-Debrid signals "not approved yet" with 400/403 + `authorization_pending`
/// and asks for slower polling with `slow_down`.
pub fn map_rd_error(status: u16, body: &str) -> Result<AuthPoll> {
    let text = body.to_ascii_lowercase();
    if text.contains("slow_down") {
        return Ok(AuthPoll::SlowDown);
    }
    if text.contains("expired") {
        return Ok(AuthPoll::Expired);
    }
    if text.contains("denied") {
        return Ok(AuthPoll::Denied);
    }
    match status {
        400 | 401 | 403 => Ok(AuthPoll::Pending),
        429 => Ok(AuthPoll::SlowDown),
        _ => Err(crate::http::api_error("realdebrid", status, body)),
    }
}

/// Parse TorBox's `device/start` envelope (real payload has a `data` object).
pub fn parse_torbox_device(body: &str) -> Result<DeviceAuth> {
    let value: serde_json::Value = serde_json::from_str(body)?;
    let data = value.get("data").unwrap_or(&value);

    // TorBox calls the typed code `code`; the polling secret is `device_code`.
    let user_code = text_field(data, &["code", "user_code"]);
    let device_code = text_field(data, &["device_code"]);
    if user_code.is_empty() || device_code.is_empty() {
        return Err(AppError::Validation(
            "TorBox no devolvió un código de dispositivo válido".to_string(),
        ));
    }
    let verification_url = non_empty(text_field(data, &["friendly_verification_url"]))
        .or_else(|| non_empty(text_field(data, &["verification_url"])))
        .unwrap_or_else(|| "https://tor.box/link".to_string());

    Ok(DeviceAuth {
        user_code,
        verification_url,
        device_code,
        interval_secs: number_field(data, &["interval"]).unwrap_or(5),
        expires_in: number_field(data, &["expires_in"]).unwrap_or(600),
    })
}

/// Intermediate TorBox poll outcome before the account name is resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TorboxToken {
    Success(String),
    Pending,
    SlowDown,
    Expired,
    Denied,
}

/// Map TorBox's `device/token` answer.
///
/// Real success body: `{"success": true, "data": "<access_token>"}` (the token may
/// also arrive as an object with `access_token`/`token`). Real failure body uses
/// `{"success": false, "error": "ITEM_NOT_FOUND"}` for an unknown/expired code.
pub fn parse_torbox_token(status: u16, body: &str) -> Result<TorboxToken> {
    let value: serde_json::Value = serde_json::from_str(body).unwrap_or(serde_json::Value::Null);
    let success = value
        .get("success")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    if success {
        let data = value.get("data").unwrap_or(&value);
        let token = match data {
            serde_json::Value::String(raw) => raw.trim().to_string(),
            other => text_field(other, &["access_token", "token"]),
        };
        if token.is_empty() {
            return Err(AppError::Validation(
                "TorBox no devolvió un token de acceso".to_string(),
            ));
        }
        return Ok(TorboxToken::Success(token));
    }

    let error = text_field(&value, &["error"]).to_ascii_uppercase();
    let detail = text_field(&value, &["detail"]).to_ascii_lowercase();
    let combined = format!("{error} {detail}");
    if combined.contains("DENIED") || combined.contains("DECLINED") {
        return Ok(TorboxToken::Denied);
    }
    if combined.contains("PENDING") || status == 401 || status == 403 {
        return Ok(TorboxToken::Pending);
    }
    if combined.contains("SLOW") || status == 429 {
        return Ok(TorboxToken::SlowDown);
    }
    if combined.contains("EXPIRED")
        || combined.contains("ITEM_NOT_FOUND")
        || combined.contains("INVALID")
        || status == 404
    {
        return Ok(TorboxToken::Expired);
    }
    Err(crate::http::api_error("torbox", status, body))
}

/// Best-effort account label (`username`/`email`) after a successful link.
async fn fetch_account(
    http: &reqwest::Client,
    api_base: &str,
    provider: Provider,
    token: &str,
) -> String {
    let fallback = provider.label().to_string();
    let path = match provider {
        Provider::Torbox => "/user/me",
        Provider::Realdebrid => "/user",
    };
    let url = format!("{}{path}", api_base.trim_end_matches('/'));
    let response = match http.get(&url).bearer_auth(token).send().await {
        Ok(response) => response,
        Err(_) => return fallback,
    };
    if !response.status().is_success() {
        return fallback;
    }
    let body = response.text().await.unwrap_or_default();
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&body) else {
        return fallback;
    };
    let data = value.get("data").unwrap_or(&value);
    non_empty(text_field(data, &["username", "email", "name"])).unwrap_or(fallback)
}

fn text_field(value: &serde_json::Value, keys: &[&str]) -> String {
    keys.iter()
        .find_map(|key| value.get(*key).and_then(|v| v.as_str()))
        .unwrap_or_default()
        .trim()
        .to_string()
}

fn number_field(value: &serde_json::Value, keys: &[&str]) -> Option<u64> {
    keys.iter()
        .find_map(|key| value.get(*key).and_then(|v| v.as_u64()))
}

fn non_empty(value: String) -> Option<String> {
    if value.is_empty() { None } else { Some(value) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::MemoryStore;

    /// Real response captured from `GET https://api.real-debrid.com/oauth/v2/device/code`.
    const RD_DEVICE_FIXTURE: &str = r#"{
        "device_code": "NSIPYAGPFNSO3RDF3VTEIIXJVA7ZZLG2XPQLDVGZY6OLWESZ5UCQ",
        "user_code": "POWCSG3L",
        "interval": 5,
        "expires_in": 900,
        "verification_url": "https://real-debrid.com/device",
        "direct_verification_url": "https://real-debrid.com/authorize?client_id=X245A4XAIBGVM&device_id=NSIPYAGPFNSO3RDF3VTEIIXJVA7ZZLG2XPQLDVGZY6OLWESZ5UCQ"
    }"#;

    /// Real response captured from `GET https://api.torbox.app/v1/api/user/auth/device/start`.
    const TORBOX_DEVICE_FIXTURE: &str = r#"{
        "success": true,
        "error": null,
        "detail": "Successfully created your device code authorization.",
        "data": {
            "device_code": "mKiKiINvLcKeHBHiqA4a8_LvHbTCud0evSPG5hZjaa0",
            "code": "776188",
            "interval": 5,
            "expires_in": 600,
            "expires_at": "2026-11-11T14:34:00Z",
            "verification_url": "https://torbox.app/oauth/device?app=TorDownloader",
            "verification_url_complete": "https://torbox.app/oauth/device?app=TorDownloader&code=776188",
            "friendly_verification_url": "https://tor.box/link"
        }
    }"#;

    #[test]
    fn parses_the_real_realdebrid_device_code() {
        let auth = parse_rd_device_code(RD_DEVICE_FIXTURE).expect("device auth");
        assert_eq!(auth.user_code, "POWCSG3L");
        assert_eq!(auth.verification_url, "https://real-debrid.com/device");
        assert_eq!(auth.interval_secs, 5);
        assert_eq!(auth.expires_in, 900);
        assert!(auth.device_code.starts_with("NSIPYAGP"));
    }

    #[test]
    fn parses_the_real_torbox_device_code() {
        let auth = parse_torbox_device(TORBOX_DEVICE_FIXTURE).expect("device auth");
        assert_eq!(auth.user_code, "776188", "TorBox's `code` is the user code");
        assert_eq!(auth.verification_url, "https://tor.box/link");
        assert_eq!(auth.interval_secs, 5);
        assert_eq!(auth.expires_in, 600);
        assert_eq!(
            auth.device_code,
            "mKiKiINvLcKeHBHiqA4a8_LvHbTCud0evSPG5hZjaa0"
        );
    }

    #[test]
    fn realdebrid_null_credentials_mean_pending() {
        // Real pending payload: HTTP 200 with both values null.
        let body = r#"{"client_id": null, "client_secret": null}"#;
        assert_eq!(parse_rd_credentials(body).unwrap(), None);
        // Reconstructed approved payload (protocol per realdebrid.ts).
        let approved = r#"{"client_id": "ABCDEFGH", "client_secret": "s3cr3t"}"#;
        assert_eq!(
            parse_rd_credentials(approved).unwrap(),
            Some(("ABCDEFGH".to_string(), "s3cr3t".to_string()))
        );
    }

    #[test]
    fn oauth_errors_map_to_poll_states() {
        assert_eq!(
            map_rd_error(403, r#"{"error":"authorization_pending"}"#).unwrap(),
            AuthPoll::Pending
        );
        assert_eq!(
            map_rd_error(400, r#"{"error":"slow_down"}"#).unwrap(),
            AuthPoll::SlowDown
        );
        assert_eq!(
            map_rd_error(400, r#"{"error":"expired_token"}"#).unwrap(),
            AuthPoll::Expired
        );
        assert_eq!(
            map_rd_error(403, r#"{"error":"access_denied"}"#).unwrap(),
            AuthPoll::Denied
        );
        assert_eq!(
            map_rd_error(429, "").unwrap(),
            AuthPoll::SlowDown,
            "429 means back off"
        );
        assert!(map_rd_error(500, "boom").is_err(), "5xx is a real error");
    }

    #[test]
    fn parses_realdebrid_token_and_refresh() {
        // Reconstructed from the documented token response.
        let body =
            r#"{"access_token":"AT","expires_in":3600,"refresh_token":"RT","token_type":"Bearer"}"#;
        let (token, refresh) = parse_rd_token(body).expect("token");
        assert_eq!(token, "AT");
        assert_eq!(refresh.as_deref(), Some("RT"));
        assert!(parse_rd_token(r#"{"expires_in":1}"#).is_err());
    }

    #[test]
    fn torbox_token_mapping_handles_real_error_and_success() {
        // Real answer for an unknown/expired device code (HTTP 404).
        let expired = r#"{"success": false, "error": "ITEM_NOT_FOUND", "detail": "The device code you entered is invalid or has expired.", "data": null}"#;
        assert_eq!(
            parse_torbox_token(404, expired).unwrap(),
            TorboxToken::Expired
        );
        // Reconstructed success payloads (string and object token).
        assert_eq!(
            parse_torbox_token(200, r#"{"success":true,"data":"tok123"}"#).unwrap(),
            TorboxToken::Success("tok123".to_string())
        );
        assert_eq!(
            parse_torbox_token(200, r#"{"success":true,"data":{"access_token":"tok456"}}"#)
                .unwrap(),
            TorboxToken::Success("tok456".to_string())
        );
        // Reconstructed pending / denied.
        assert_eq!(
            parse_torbox_token(400, r#"{"success":false,"error":"AUTHORIZATION_PENDING"}"#)
                .unwrap(),
            TorboxToken::Pending
        );
        assert_eq!(
            parse_torbox_token(403, r#"{"success":false,"error":"ACCESS_DENIED"}"#).unwrap(),
            TorboxToken::Denied
        );
    }

    #[test]
    fn token_is_redacted_from_debug_and_never_in_settings() {
        let poll = AuthPoll::Success {
            token: "SUPER-SECRET-TOKEN".to_string(),
            account: "user@example.com".to_string(),
        };
        let debug = format!("{poll:?}");
        assert!(
            !debug.contains("SUPER-SECRET-TOKEN"),
            "token leaked: {debug}"
        );
        assert!(debug.contains("user@example.com"));
        assert_eq!(poll.status(), "success");

        let device = parse_rd_device_code(RD_DEVICE_FIXTURE).unwrap();
        let device_debug = format!("{device:?}");
        assert!(
            !device_debug.contains("NSIPYAGPFNSO3RDF3VTEIIXJVA7ZZLG2"),
            "device_code leaked: {device_debug}"
        );

        // The token lives in the secret store only; persisted settings never carry it.
        let store = MemoryStore::new();
        store_token(&store, Provider::Torbox, "SUPER-SECRET-TOKEN").unwrap();
        assert_eq!(
            store.get(secrets::KEY_TORBOX).unwrap().as_deref(),
            Some("SUPER-SECRET-TOKEN")
        );
        let settings_json = serde_json::to_string(&crate::db::Settings::default()).unwrap();
        assert!(!settings_json.contains("SUPER-SECRET-TOKEN"));
        assert_eq!(token_key(Provider::Torbox), secrets::KEY_TORBOX);
        assert_eq!(token_key(Provider::Realdebrid), secrets::KEY_REALDEBRID);
    }

    #[tokio::test]
    #[ignore = "network: starts a real device authorization with both providers"]
    async fn starts_real_device_flows() {
        let http = crate::http::build_client().expect("http client");
        let store: Arc<dyn SecretStore> = Arc::new(MemoryStore::new());

        let rd = RealdebridAuth::production(store.clone());
        let rd_auth = rd.start(&http).await.expect("realdebrid start");
        assert!(!rd_auth.user_code.is_empty());
        assert!(
            rd_auth
                .verification_url
                .starts_with("https://real-debrid.com")
        );

        let tb = TorboxAuth::production(store);
        let tb_auth = tb.start(&http).await.expect("torbox start");
        assert!(!tb_auth.user_code.is_empty());
        assert!(!tb_auth.device_code.is_empty());
    }
}
