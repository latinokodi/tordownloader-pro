//! TorDownloader PRO — pure-Rust desktop client.
//!
//! Single binary: `tokio` runtime for I/O, `egui`/`eframe` for the window, SQLite
//! for persistence, Windows Credential Manager for secrets.

// No console window in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![forbid(unsafe_code)]

mod ui;

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Context as _;

use tordownloader_pro::app::AppService;
use tordownloader_pro::db::{Db, DbHandle};
use tordownloader_pro::debrid::BaseUrls;
use tordownloader_pro::secrets::{self, KeyringStore, SecretStore};

fn main() -> anyhow::Result<()> {
    init_tracing();

    let data_dir = data_directory()?;
    std::fs::create_dir_all(&data_dir)
        .with_context(|| format!("no se pudo crear {}", data_dir.display()))?;
    let db_path = data_dir.join("tordownloader.db");

    let db = Db::open(&db_path)
        .with_context(|| format!("no se pudo abrir la base de datos {}", db_path.display()))?;
    let settings = db
        .load_settings()
        .context("no se pudieron leer los ajustes")?;
    let db_handle = DbHandle::new(db);

    let secret_store: Arc<dyn SecretStore> = Arc::new(KeyringStore::new());
    let tokens: Vec<(String, String)> = secrets::ALL_KEYS
        .iter()
        .filter_map(|key| {
            secret_store
                .get(key)
                .ok()
                .flatten()
                .map(|value| (key.to_string(), value))
        })
        .collect();

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .worker_threads(4)
        .build()
        .context("no se pudo iniciar el runtime de tokio")?;

    let service = runtime
        .block_on(async {
            AppService::start(
                db_handle,
                settings.clone(),
                secret_store,
                BaseUrls::default(),
            )
        })
        .context("no se pudo iniciar el servicio")?;

    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([1180.0, 760.0])
            .with_min_inner_size([940.0, 600.0])
            .with_title("TorDownloader PRO"),
        ..Default::default()
    };

    let initial = ui::InitialState { settings, tokens };
    eframe::run_native(
        "TorDownloader PRO",
        options,
        Box::new(move |cc| {
            Ok(
                Box::new(ui::UiApp::new(cc, service.clone(), runtime, initial))
                    as Box<dyn eframe::App>,
            )
        }),
    )
    .map_err(|e| anyhow::anyhow!("no se pudo iniciar la interfaz: {e}"))?;

    Ok(())
}

/// `%APPDATA%\tordownloader-pro-rust` on Windows, platform data dir elsewhere.
///
/// Deliberately NOT the Electron app's directory (`tordownloader-pro`): the two
/// builds must never open the same SQLite file.
fn data_directory() -> anyhow::Result<PathBuf> {
    let base =
        dirs::data_dir().context("no se pudo determinar el directorio de datos del usuario")?;
    Ok(base.join("tordownloader-pro-rust"))
}

fn init_tracing() {
    use tracing_subscriber::{EnvFilter, fmt};
    let filter = EnvFilter::try_from_env("TORDOWNLOADER_LOG")
        .unwrap_or_else(|_| EnvFilter::new("info,tordownloader_pro=debug"));
    let _ = fmt()
        .with_env_filter(filter)
        .with_target(false)
        .compact()
        .try_init();
}
