//! Tauri 2 desktop shell.
//!
//! The entire domain lives in the `tordownloader-pro` library; this crate is
//! only a thin IPC bridge: one command per action the
//! UI can trigger, plus DTOs shaped for the webview.
//!
//! Secrets never cross the bridge: the frontend learns *whether* a token is
//! configured, never its value.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod cloudflare;

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tauri::{Manager, State};

use tordownloader_pro::app::{AddRequest, AddTarget, AppService};
use tordownloader_pro::db::{Db, DbHandle, Provider, Settings, Transfer};
use tordownloader_pro::debrid::BaseUrls;
use tordownloader_pro::debrid::auth::{AuthPoll, RealdebridAuth, TokenAuth, TorboxAuth};
use tordownloader_pro::paths;
use tordownloader_pro::secrets::{self, KeyringStore, SecretStore};
use tordownloader_pro::sources::SearchResult;

/// State shared by every command.
struct AppState {
    service: Arc<AppService>,
}

fn bridge_error(error: tordownloader_pro::error::AppError) -> String {
    error.to_string()
}

// ---------------------------------------------------------------------------
// DTOs
// ---------------------------------------------------------------------------

#[derive(Serialize)]
struct AppInfo {
    version: &'static str,
    provider: String,
    provider_label: String,
    connected: bool,
    database: String,
    slots: usize,
    /// Debug builds only: lets the webview render sample rows for screenshots.
    preview: bool,
    /// Debug builds only: open a specific view (`TDP_UI_VIEW`).
    initial_view: Option<String>,
    /// Debug builds only: open the configuration modal (`TDP_UI_SETTINGS`).
    open_settings: bool,
}

#[derive(Serialize)]
struct SettingsView {
    settings: Settings,
    torbox_token_set: bool,
    realdebrid_token_set: bool,
    tmdb_key_set: bool,
}

/// `None` leaves a secret untouched, `Some("")` clears it.
#[derive(Deserialize)]
struct SettingsPayload {
    settings: Settings,
    torbox_token: Option<String>,
    realdebrid_token: Option<String>,
    tmdb_key: Option<String>,
}

#[derive(Serialize)]
struct TransferDto {
    id: i64,
    provider: String,
    provider_label: String,
    name: String,
    kind: String,
    season: Option<u32>,
    episode: Option<u32>,
    status: String,
    bytes_total: u64,
    bytes_done: u64,
    error: Option<String>,
    dest_folder: Option<String>,
    file_name: Option<String>,
    /// The debrid's own state wording (`stalled (no seeds)`, `checking`, …).
    provider_state: Option<String>,
    created_at: String,
}

impl From<Transfer> for TransferDto {
    fn from(transfer: Transfer) -> Self {
        Self {
            id: transfer.id,
            provider: transfer.provider.as_str().to_string(),
            provider_label: transfer.provider.label().to_string(),
            name: transfer.name,
            kind: transfer.kind,
            season: transfer.season,
            episode: transfer.episode,
            status: transfer.status.as_str().to_string(),
            bytes_total: transfer.bytes_total,
            bytes_done: transfer.bytes_done,
            error: transfer.error,
            dest_folder: transfer.dest_folder,
            file_name: transfer.file_name,
            provider_state: transfer.provider_state,
            created_at: transfer.created_at,
        }
    }
}

#[derive(Serialize)]
struct RefreshResult {
    changed: usize,
}

#[derive(Serialize)]
struct AddOutcomeDto {
    transfer_id: i64,
    name: String,
    duplicate: bool,
    provider_label: String,
    /// The debrid accepted the item into its waiting queue (no free slot).
    queued: bool,
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

#[tauri::command]
async fn app_info(state: State<'_, AppState>) -> Result<AppInfo, String> {
    let settings = state.service.settings().await;
    let connected = match settings.provider {
        Provider::Torbox => state
            .service
            .secret(secrets::KEY_TORBOX)
            .map(|value| value.is_some_and(|token| !token.trim().is_empty()))
            .unwrap_or(false),
        Provider::Realdebrid => state
            .service
            .secret(secrets::KEY_REALDEBRID)
            .map(|value| value.is_some_and(|token| !token.trim().is_empty()))
            .unwrap_or(false),
    };
    Ok(AppInfo {
        version: tordownloader_pro::VERSION,
        provider: settings.provider.as_str().to_string(),
        provider_label: settings.provider.label().to_string(),
        connected,
        database: paths::database_path().to_string_lossy().to_string(),
        slots: settings.effective_slots(),
        preview: cfg!(debug_assertions) && std::env::var("TDP_UI_PREVIEW").is_ok(),
        initial_view: if cfg!(debug_assertions) {
            std::env::var("TDP_UI_VIEW").ok()
        } else {
            None
        },
        open_settings: cfg!(debug_assertions) && std::env::var("TDP_UI_SETTINGS").is_ok(),
    })
}

#[tauri::command]
async fn get_settings(state: State<'_, AppState>) -> Result<SettingsView, String> {
    let settings = state.service.settings().await;
    let set = |key: &str| {
        state
            .service
            .secret(key)
            .map(|value| value.is_some_and(|token| !token.trim().is_empty()))
            .unwrap_or(false)
    };
    Ok(SettingsView {
        settings,
        torbox_token_set: set(secrets::KEY_TORBOX),
        realdebrid_token_set: set(secrets::KEY_REALDEBRID),
        tmdb_key_set: set(secrets::KEY_TMDB),
    })
}

#[tauri::command]
async fn save_settings(state: State<'_, AppState>, payload: SettingsPayload) -> Result<(), String> {
    state
        .service
        .save_settings(payload.settings)
        .await
        .map_err(bridge_error)?;

    for (key, value) in [
        (secrets::KEY_TORBOX, payload.torbox_token),
        (secrets::KEY_REALDEBRID, payload.realdebrid_token),
        (secrets::KEY_TMDB, payload.tmdb_key),
    ] {
        if let Some(value) = value {
            state
                .service
                .save_secret(key, value.trim())
                .map_err(bridge_error)?;
        }
    }
    Ok(())
}

#[tauri::command]
async fn list_transfers(state: State<'_, AppState>) -> Result<Vec<TransferDto>, String> {
    state
        .service
        .transfers()
        .await
        .map(|rows| rows.into_iter().map(TransferDto::from).collect())
        .map_err(bridge_error)
}

#[tauri::command]
async fn refresh_now(state: State<'_, AppState>) -> Result<RefreshResult, String> {
    state
        .service
        .refresh()
        .await
        .map(|changed| RefreshResult { changed })
        .map_err(bridge_error)
}

#[tauri::command]
async fn clear_completed(state: State<'_, AppState>) -> Result<usize, String> {
    state.service.clear_completed().await.map_err(bridge_error)
}

#[tauri::command]
async fn transfer_action(
    state: State<'_, AppState>,
    id: i64,
    action: String,
) -> Result<String, String> {
    let result: Result<String, tordownloader_pro::error::AppError> = match action.as_str() {
        "retry" => state
            .service
            .retry(id)
            .await
            .map(|_| "Reintentando la descarga".to_string()),
        "cancel" => state
            .service
            .cancel(id)
            .await
            .map(|_| "Transferencia cancelada".to_string()),
        "remove" => state
            .service
            .remove(id)
            .await
            .map(|_| "Transferencia eliminada".to_string()),
        other => Err(tordownloader_pro::error::AppError::Validation(format!(
            "acción desconocida: {other}"
        ))),
    };
    result.map_err(bridge_error)
}

#[tauri::command]
async fn search(state: State<'_, AppState>, query: String) -> Result<Vec<SearchResult>, String> {
    state
        .service
        .search_sources(&query, None, None, None)
        .await
        .map_err(bridge_error)
}

#[tauri::command]
async fn add_magnet(
    state: State<'_, AppState>,
    magnet: String,
    kind: String,
    season: Option<u32>,
    episode: Option<u32>,
) -> Result<AddOutcomeDto, String> {
    if !magnet.starts_with("magnet:") {
        return Err("solo se añaden enlaces magnet desde la búsqueda".to_string());
    }
    let request = AddRequest {
        target: AddTarget::Magnet(magnet),
        kind,
        season,
        episode,
    };
    let outcome = state.service.add(request).await.map_err(bridge_error)?;

    // Poll the provider right away so the new row does not sit at "pending"
    // until some later UI tick: the queue only advances on a provider refresh.
    {
        let service = Arc::clone(&state.service);
        tauri::async_runtime::spawn(async move {
            if let Err(error) = service.refresh().await {
                tracing::debug!(%error, "post-add refresh failed");
            }
        });
    }

    Ok(AddOutcomeDto {
        transfer_id: outcome.transfer_id,
        name: outcome.name,
        duplicate: outcome.duplicate,
        provider_label: outcome.provider.label().to_string(),
        queued: outcome.queued,
    })
    .map_err(bridge_error)
}

#[derive(Serialize)]
struct TmdbCheck {
    ok: bool,
    detail: String,
}

/// Validate a TMDB API key. `key: None` checks the key already stored in the
/// credential manager (used when the settings modal opens); a provided key is
/// checked without saving it, so the form can give immediate feedback.
#[tauri::command]
async fn validate_tmdb_key(
    state: State<'_, AppState>,
    key: Option<String>,
) -> Result<TmdbCheck, String> {
    let candidate = key
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .or_else(|| {
            state
                .service
                .secret(secrets::KEY_TMDB)
                .ok()
                .flatten()
                .filter(|value| !value.trim().is_empty())
        });

    let Some(candidate) = candidate else {
        return Ok(TmdbCheck {
            ok: false,
            detail: "Sin clave: pega la clave v3 y pulsa Validar.".to_string(),
        });
    };

    let client = tordownloader_pro::tmdb::TmdbClient::new(
        state.service.http().clone(),
        BaseUrls::default().tmdb_api,
        Some(candidate),
    );
    Ok(match client.validate().await {
        Ok(()) => TmdbCheck {
            ok: true,
            detail: "Clave válida — TMDB responde correctamente.".to_string(),
        },
        Err(error) => TmdbCheck {
            ok: false,
            detail: format!("Clave rechazada: {error}"),
        },
    })
}

#[derive(Serialize)]
struct TmdbHit {
    title: String,
    year: Option<u32>,
    rating: f64,
    poster: Option<String>,
    overview: String,
}

#[derive(Serialize)]
struct CometStatus {
    manifest_url: String,
    name: String,
    version: String,
    has_streams: bool,
}

/// Comet manifest status — proves which manifest this build is pinned to.
#[tauri::command]
async fn comet_status(state: State<'_, AppState>) -> Result<CometStatus, String> {
    let client = tordownloader_pro::comet::CometClient::production(state.service.http().clone());
    let manifest = client.manifest().await.map_err(bridge_error)?;
    Ok(CometStatus {
        manifest_url: client.manifest_url().to_string(),
        name: manifest.name,
        version: manifest.version,
        has_streams: manifest.has_streams,
    })
}

/// Whether Cloudflare verification is available, plus the hosts with a cached
/// clearance. Cookie values never cross the bridge.
#[tauri::command]
fn cloudflare_status() -> cloudflare::CloudflareStatus {
    cloudflare::status()
}

/// Search the two torrent sources (Comet + Torrentio) for a title.
///
/// The title is resolved to an IMDb id through TMDB; each source failure is
/// tolerated, so a partial list is a normal answer.
#[tauri::command]
async fn search_sources(
    state: State<'_, AppState>,
    title: String,
    kind: String,
    season: Option<u32>,
    episode: Option<u32>,
) -> Result<Vec<SearchResult>, String> {
    state
        .service
        .search_sources(&title, Some(&kind), season, episode)
        .await
        .map_err(bridge_error)
}

/// TMDB search for the Discover view (poster grid).
#[tauri::command]
async fn tmdb_search(
    state: State<'_, AppState>,
    query: String,
    kind: String,
) -> Result<Vec<TmdbHit>, String> {
    let key = state
        .service
        .secret(secrets::KEY_TMDB)
        .map_err(bridge_error)?
        .unwrap_or_default();
    if key.trim().is_empty() {
        return Err("Configura la clave de TMDB en Ajustes › Metadatos.".to_string());
    }
    let client = tordownloader_pro::tmdb::TmdbClient::new(
        state.service.http().clone(),
        BaseUrls::default().tmdb_api,
        Some(key),
    );
    let media = tordownloader_pro::layout::MediaKind::from_type_str(&kind);
    let hits = client.search(&query, media).await.map_err(bridge_error)?;
    Ok(hits
        .into_iter()
        .map(|hit| TmdbHit {
            title: hit.display_title(),
            year: hit.year(),
            rating: hit.vote_average.unwrap_or(0.0),
            poster: hit
                .poster_path
                .map(|path| format!("https://image.tmdb.org/t/p/w342{path}")),
            overview: hit.overview.unwrap_or_default(),
        })
        .collect())
}

// ---------------------------------------------------------------------------
// Debrid Token Auth (device / OAuth flow)
// ---------------------------------------------------------------------------

#[derive(Serialize)]
struct AuthStartView {
    user_code: String,
    verification_url: String,
    device_code: String,
    interval_secs: u64,
    expires_in: u64,
}

/// Poll outcome for the webview.
///
/// The token itself never crosses the bridge: it is written directly into the
/// Windows Credential Manager, and the UI only learns whether it is linked.
#[derive(Serialize)]
struct AuthPollView {
    status: &'static str,
    account: Option<String>,
    token_set: bool,
}

fn auth_store() -> Arc<dyn SecretStore> {
    Arc::new(KeyringStore::new())
}

/// Start the device authorization; the UI shows `user_code` + `verification_url`.
#[tauri::command]
async fn auth_start(state: State<'_, AppState>, provider: String) -> Result<AuthStartView, String> {
    let http = state.service.http();
    let store = auth_store();
    let auth = match Provider::parse(&provider) {
        Provider::Torbox => TorboxAuth::production(store).start(http).await,
        Provider::Realdebrid => RealdebridAuth::production(store).start(http).await,
    }
    .map_err(bridge_error)?;
    Ok(AuthStartView {
        user_code: auth.user_code,
        verification_url: auth.verification_url,
        device_code: auth.device_code,
        interval_secs: auth.interval_secs,
        expires_in: auth.expires_in,
    })
}

/// Poll once. On success the token is already persisted server-side.
#[tauri::command]
async fn auth_poll(
    state: State<'_, AppState>,
    provider: String,
    device_code: String,
) -> Result<AuthPollView, String> {
    if device_code.trim().is_empty() {
        return Err("falta el código de dispositivo".to_string());
    }
    let http = state.service.http();
    let store = auth_store();
    let poll = match Provider::parse(&provider) {
        Provider::Torbox => TorboxAuth::production(store).poll(http, &device_code).await,
        Provider::Realdebrid => {
            RealdebridAuth::production(store)
                .poll(http, &device_code)
                .await
        }
    }
    .map_err(bridge_error)?;
    let (account, token_set) = match &poll {
        AuthPoll::Success { account, .. } => (Some(account.clone()), true),
        _ => (None, false),
    };
    Ok(AuthPollView {
        status: poll.status(),
        account,
        token_set,
    })
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

fn main() {
    init_tracing();

    tauri::Builder::default()
        .setup(|app| {
            let db_path = paths::database_path();
            if let Some(parent) = db_path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let db = Db::open(&db_path)?;
            let settings = db.load_settings()?;
            let handle = DbHandle::new(db);
            let store: Arc<dyn SecretStore> = Arc::new(KeyringStore::new());

            let service = tauri::async_runtime::block_on(async {
                AppService::start(handle, settings, store, BaseUrls::default())
            })?;
            app.manage(AppState { service });
            tracing::info!(db = %db_path.display(), "servicio iniciado");

            // Cloudflare challenges are solved in a hidden WebView2 window that
            // shares this app's cookie profile (see `src-tauri/src/cloudflare.rs`).
            tordownloader_pro::cloudflare::install_solver(Arc::new(
                cloudflare::WebViewSolver::new(app.handle().clone()),
            ));
            tracing::info!("solucionador de Cloudflare (WebView2) instalado");
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            app_info,
            get_settings,
            save_settings,
            list_transfers,
            refresh_now,
            clear_completed,
            transfer_action,
            search,
            add_magnet,
            validate_tmdb_key,
            tmdb_search,
            comet_status,
            cloudflare_status,
            cloudflare::cloudflare_pending,
            cloudflare::cloudflare_open,
            search_sources,
            auth_start,
            auth_poll,
        ])
        .run(tauri::generate_context!())
        .expect("no se pudo iniciar la ventana");
}

fn init_tracing() {
    use tracing_subscriber::{EnvFilter, fmt};
    let filter = EnvFilter::try_from_env("TORDOWNLOADER_LOG")
        .unwrap_or_else(|_| EnvFilter::new("info,tordownloader_desktop=debug"));
    let _ = fmt()
        .with_env_filter(filter)
        .with_target(false)
        .compact()
        .try_init();
}
