//! egui desktop shell (egui/eframe 0.35 API).
//!
//! Rules applied (`docs/standards/delivery-ui.md`): the UI thread never performs
//! I/O — every action is spawned on the tokio runtime and reported back through a
//! channel; repaints are event driven (only while transfers are active); every
//! async action exposes busy/empty/error states with Spanish, actionable messages.

use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui;
use tokio::sync::mpsc;

use tordownloader_pro::app::{AddOutcome, AddRequest, AddTarget, AppService};
use tordownloader_pro::db::{Provider, Settings, Transfer, TransferStatus};
use tordownloader_pro::metasearch::SearchResult;
use tordownloader_pro::secrets;

/// Palette from the original app (zero-radius brutalist dark).
const BG: egui::Color32 = egui::Color32::from_rgb(0x0A, 0x0A, 0x0A);
const ACCENT: egui::Color32 = egui::Color32::from_rgb(0xFF, 0xC1, 0x07);
const OK: egui::Color32 = egui::Color32::from_rgb(0x4A, 0xF6, 0x26);
const ERR: egui::Color32 = egui::Color32::from_rgb(0xFF, 0x2A, 0x2A);
const TEXT: egui::Color32 = egui::Color32::from_rgb(0xE8, 0xE8, 0xE8);
const MUTED: egui::Color32 = egui::Color32::from_rgb(0x8A, 0x8A, 0x8A);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Transfers,
    Search,
    Settings,
    Log,
}

/// Messages produced by background tasks.
enum UiMsg {
    Transfers(Result<Vec<Transfer>, String>),
    Search(Result<Vec<SearchResult>, String>),
    Added(Result<AddOutcome, String>),
    Refreshed(Result<usize, String>),
    SettingsSaved(Result<(), String>),
    Action(Result<String, String>),
}

/// Editable settings form (kept separate from the persisted `Settings`).
struct FormState {
    settings: Settings,
    torbox_token: String,
    realdebrid_token: String,
    tmdb_key: String,
    jackett_key: String,
}

/// Search tab state.
struct SearchState {
    query: String,
    kind: &'static str,
    season: String,
    episode: String,
    results: Vec<SearchResult>,
    busy: bool,
    error: Option<String>,
    status: String,
}

impl Default for SearchState {
    fn default() -> Self {
        Self {
            query: String::new(),
            kind: "series",
            season: String::new(),
            episode: String::new(),
            results: Vec::new(),
            busy: false,
            error: None,
            status: String::new(),
        }
    }
}

/// Initial data handed to the UI (settings + tokens already read).
pub struct InitialState {
    pub settings: Settings,
    pub tokens: Vec<(String, String)>,
}

pub struct UiApp {
    service: Arc<AppService>,
    runtime: tokio::runtime::Runtime,
    tx: mpsc::UnboundedSender<UiMsg>,
    rx: mpsc::UnboundedReceiver<UiMsg>,
    tab: Tab,
    form: FormState,
    search: SearchState,
    transfers: Vec<Transfer>,
    log: Vec<String>,
    toast: Option<(bool, String)>,
    last_transfer_poll: Instant,
    transient_error: Option<String>,
}

impl UiApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        service: Arc<AppService>,
        runtime: tokio::runtime::Runtime,
        initial: InitialState,
    ) -> Self {
        apply_theme(&cc.egui_ctx, initial.settings.theme_dark);
        let find = |key: &str| {
            initial
                .tokens
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.clone())
                .unwrap_or_default()
        };
        let form = FormState {
            torbox_token: find(secrets::KEY_TORBOX),
            realdebrid_token: find(secrets::KEY_REALDEBRID),
            tmdb_key: find(secrets::KEY_TMDB),
            jackett_key: find(secrets::KEY_JACKETT),
            settings: initial.settings,
        };
        let (tx, rx) = mpsc::unbounded_channel();

        Self {
            service,
            runtime,
            tx,
            rx,
            tab: Tab::Transfers,
            form,
            search: SearchState::default(),
            transfers: Vec::new(),
            log: Vec::new(),
            toast: None,
            last_transfer_poll: Instant::now() - Duration::from_secs(10),
            transient_error: None,
        }
    }

    fn log_line(&mut self, text: impl Into<String>) {
        let stamp = chrono::Local::now().format("%H:%M:%S");
        self.log.push(format!("[{stamp}] {}", text.into()));
        if self.log.len() > 500 {
            self.log.remove(0);
        }
    }

    fn spawn<F>(&self, ctx: &egui::Context, future: F)
    where
        F: std::future::Future<Output = UiMsg> + Send + 'static,
    {
        let tx = self.tx.clone();
        let ctx = ctx.clone();
        self.runtime.spawn(async move {
            let _ = tx.send(future.await);
            ctx.request_repaint();
        });
    }

    fn reload_transfers(&self, ctx: &egui::Context) {
        let service = self.service.clone();
        self.spawn(ctx, async move {
            UiMsg::Transfers(service.transfers().await.map_err(|e| e.to_string()))
        });
    }

    fn poll_messages(&mut self) {
        while let Ok(message) = self.rx.try_recv() {
            match message {
                UiMsg::Transfers(Ok(mut list)) => {
                    list.sort_by(|a, b| b.created_at.cmp(&a.created_at));
                    self.transfers = list;
                }
                UiMsg::Transfers(Err(e)) => self.transient_error = Some(e),
                UiMsg::Search(Ok(results)) => {
                    self.search.status = format!("{} resultados", results.len());
                    self.search.results = results;
                    self.search.busy = false;
                    self.search.error = None;
                }
                UiMsg::Search(Err(e)) => {
                    self.search.busy = false;
                    self.search.error = Some(e.clone());
                    self.log_line(format!("Búsqueda fallida: {e}"));
                }
                UiMsg::Added(Ok(outcome)) => {
                    let text = if outcome.duplicate {
                        format!("«{}» ya estaba en la lista; se actualizó.", outcome.name)
                    } else {
                        format!("Añadido: {} ({})", outcome.name, outcome.provider.label())
                    };
                    self.log_line(text.clone());
                    self.toast = Some((true, text));
                }
                UiMsg::Added(Err(e)) => {
                    self.log_line(format!("No se pudo añadir: {e}"));
                    self.toast = Some((false, e));
                }
                UiMsg::Refreshed(Ok(changed)) => {
                    self.log_line(format!("Sincronizado con el debrid ({changed} cambios)"));
                }
                UiMsg::Refreshed(Err(e)) => {
                    self.log_line(format!("No se pudo sincronizar: {e}"));
                    self.toast = Some((false, e));
                }
                UiMsg::SettingsSaved(Ok(())) => {
                    self.log_line("Ajustes guardados");
                    self.toast = Some((true, "Ajustes guardados".to_string()));
                }
                UiMsg::SettingsSaved(Err(e)) => {
                    self.log_line(format!("No se pudieron guardar los ajustes: {e}"));
                    self.toast = Some((false, e));
                }
                UiMsg::Action(Ok(text)) => {
                    self.log_line(text.clone());
                    self.toast = Some((true, text));
                }
                UiMsg::Action(Err(e)) => {
                    self.log_line(e.clone());
                    self.toast = Some((false, e));
                }
            }
        }
    }

    fn save_settings(&mut self, ctx: &egui::Context) {
        let service = self.service.clone();
        let settings = self.form.settings.clone();
        let values = [
            (secrets::KEY_TORBOX, self.form.torbox_token.clone()),
            (secrets::KEY_REALDEBRID, self.form.realdebrid_token.clone()),
            (secrets::KEY_TMDB, self.form.tmdb_key.clone()),
            (secrets::KEY_JACKETT, self.form.jackett_key.clone()),
        ];
        self.spawn(ctx, async move {
            let mut result = service
                .save_settings(settings)
                .await
                .map_err(|e| e.to_string());
            if result.is_ok() {
                for (key, value) in values {
                    if let Err(e) = service.save_secret(key, &value) {
                        result = Err(e.to_string());
                        break;
                    }
                }
            }
            UiMsg::SettingsSaved(result)
        });
    }

    fn draw_header(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            for (tab, label) in [
                (Tab::Transfers, "Transferencias"),
                (Tab::Search, "Buscar"),
                (Tab::Settings, "Ajustes"),
                (Tab::Log, "Registro"),
            ] {
                if ui
                    .selectable_label(self.tab == tab, egui::RichText::new(label).size(15.0))
                    .clicked()
                {
                    self.tab = tab;
                }
            }
            ui.label(
                egui::RichText::new(format!("v{}", tordownloader_pro::VERSION))
                    .color(MUTED)
                    .size(11.0),
            );
        });
        ui.separator();
    }

    fn draw_toast(&mut self, ui: &mut egui::Ui) {
        if let Some((ok, message)) = self.toast.clone() {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(message)
                        .color(if ok { OK } else { ERR })
                        .size(12.0),
                );
                if ui.small_button("cerrar").clicked() {
                    self.toast = None;
                }
            });
            ui.separator();
        }
    }

    fn draw_transfers(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.horizontal(|ui| {
            if ui.button("Sincronizar con el debrid").clicked() {
                let service = self.service.clone();
                self.spawn(ctx, async move {
                    UiMsg::Refreshed(service.refresh().await.map_err(|e| e.to_string()))
                });
            }
            if ui.button("Limpiar completadas").clicked() {
                let service = self.service.clone();
                self.spawn(ctx, async move {
                    UiMsg::Action(
                        service
                            .clear_completed()
                            .await
                            .map(|n| format!("{n} transferencias eliminadas"))
                            .map_err(|e| e.to_string()),
                    )
                });
            }
            ui.label(
                egui::RichText::new(format!("{} en la lista", self.transfers.len()))
                    .color(MUTED)
                    .size(11.0),
            );
        });
        if let Some(error) = &self.transient_error {
            ui.label(egui::RichText::new(error).color(ERR).size(12.0));
        }
        ui.separator();

        if self.transfers.is_empty() {
            ui.label(egui::RichText::new("No hay transferencias todavía.").color(MUTED));
            ui.label(
                egui::RichText::new("Busca un título, elige un resultado y pulsa «Añadir».")
                    .color(MUTED)
                    .size(11.0),
            );
            return;
        }

        let mut pending_action: Option<(i64, &'static str)> = None;
        egui::ScrollArea::vertical().show(ui, |ui| {
            for transfer in &self.transfers {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(&transfer.name).color(TEXT).strong());
                    ui.label(
                        egui::RichText::new(transfer.provider.label())
                            .color(MUTED)
                            .size(11.0),
                    );
                });
                ui.horizontal(|ui| {
                    let (label, colour) = status_label(transfer);
                    ui.label(egui::RichText::new(label).color(colour).size(12.0));
                    if transfer.bytes_total > 0 {
                        let ratio = (transfer.bytes_done as f32 / transfer.bytes_total as f32)
                            .clamp(0.0, 1.0);
                        ui.add(
                            egui::ProgressBar::new(ratio)
                                .desired_width(180.0)
                                .text(format!("{:.0}%", ratio * 100.0)),
                        );
                    }
                });
                if let Some(error) = &transfer.error {
                    ui.label(egui::RichText::new(error).color(ERR).size(11.0));
                }
                ui.horizontal(|ui| {
                    if matches!(
                        transfer.status,
                        TransferStatus::Failed | TransferStatus::Cancelled
                    ) && ui.button("Reintentar").clicked()
                    {
                        pending_action = Some((transfer.id, "retry"));
                    }
                    if matches!(
                        transfer.status,
                        TransferStatus::Queued
                            | TransferStatus::Downloading
                            | TransferStatus::Pending
                    ) && ui.button("Cancelar").clicked()
                    {
                        pending_action = Some((transfer.id, "cancel"));
                    }
                    if !matches!(transfer.status, TransferStatus::Downloading)
                        && ui.button("Quitar").clicked()
                    {
                        pending_action = Some((transfer.id, "remove"));
                    }
                });
                ui.separator();
            }
        });

        if let Some((id, kind)) = pending_action {
            let service = self.service.clone();
            self.spawn(ctx, async move {
                let result = match kind {
                    "retry" => service.retry(id).await.map(|_| "Reintentando".to_string()),
                    "cancel" => service.cancel(id).await.map(|_| "Cancelada".to_string()),
                    _ => service.remove(id).await.map(|_| "Eliminada".to_string()),
                };
                UiMsg::Action(result.map_err(|e| e.to_string()))
            });
        }
    }

    fn draw_search(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.horizontal(|ui| {
            ui.label("Buscar:");
            ui.add(
                egui::TextEdit::singleline(&mut self.search.query)
                    .desired_width(320.0)
                    .hint_text("p. ej. La casa del dragón S03"),
            );
            if ui
                .add_enabled(!self.search.busy, egui::Button::new("Buscar"))
                .clicked()
            {
                self.search.busy = true;
                self.search.error = None;
                let service = self.service.clone();
                let query = self.search.query.clone();
                self.spawn(ctx, async move {
                    UiMsg::Search(service.search(&query).await.map_err(|e| e.to_string()))
                });
            }
            if self.search.busy {
                ui.spinner();
            }
        });

        ui.horizontal(|ui| {
            ui.label("Tipo:");
            ui.selectable_value(&mut self.search.kind, "series", "Serie");
            ui.selectable_value(&mut self.search.kind, "movie", "Película");
            ui.label("Temporada:");
            ui.add(egui::TextEdit::singleline(&mut self.search.season).desired_width(38.0));
            ui.label("Episodio:");
            ui.add(egui::TextEdit::singleline(&mut self.search.episode).desired_width(38.0));
        });

        if let Some(error) = &self.search.error {
            ui.label(egui::RichText::new(error).color(ERR));
        } else if !self.search.status.is_empty() {
            ui.label(
                egui::RichText::new(&self.search.status)
                    .color(MUTED)
                    .size(11.0),
            );
        }
        ui.separator();

        if self.search.results.is_empty() {
            ui.label(
                egui::RichText::new(
                    "Sin resultados. Configura Jackett/Prowlarr en Ajustes y busca de nuevo.",
                )
                .color(MUTED),
            );
            return;
        }

        let mut to_add: Option<SearchResult> = None;
        egui::ScrollArea::vertical().show(ui, |ui| {
            egui::Grid::new("search-grid")
                .num_columns(5)
                .spacing([12.0, 6.0])
                .striped(true)
                .show(ui, |ui| {
                    ui.label(egui::RichText::new("Título").strong());
                    ui.label(egui::RichText::new("Tamaño").strong());
                    ui.label(egui::RichText::new("Seeds").strong());
                    ui.label(egui::RichText::new("Indexer").strong());
                    ui.label("");
                    ui.end_row();

                    for result in &self.search.results {
                        ui.label(egui::RichText::new(&result.title).color(TEXT).size(12.0));
                        ui.label(result.size_human());
                        ui.label(result.seeders.to_string());
                        ui.label(egui::RichText::new(&result.indexer).color(MUTED).size(11.0));
                        if ui.button("Añadir").clicked() {
                            to_add = Some(result.clone());
                        }
                        ui.end_row();
                    }
                });
        });

        if let Some(result) = to_add {
            let service = self.service.clone();
            let kind = self.search.kind.to_string();
            let season = self.search.season.trim().parse::<u32>().ok();
            let episode = self.search.episode.trim().parse::<u32>().ok();
            let target = result.add_target();
            self.log_line(format!("Añadiendo: {}", result.title));
            self.spawn(ctx, async move {
                match target {
                    Some(target) if target.starts_with("magnet:") => {
                        let request = AddRequest {
                            target: AddTarget::Magnet(target),
                            kind,
                            season,
                            episode,
                        };
                        UiMsg::Added(service.add(request).await.map_err(|e| e.to_string()))
                    }
                    Some(_) => UiMsg::Added(Err(
                        "solo se añaden enlaces magnet desde la búsqueda".to_string()
                    )),
                    None => UiMsg::Added(Err(
                        "el resultado no tiene magnet ni enlace .torrent".to_string()
                    )),
                }
            });
        }
    }

    fn draw_settings(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.heading(egui::RichText::new("Biblioteca").color(ACCENT).size(15.0));
            folder_row(ui, "Carpeta de series:", &mut self.form.settings.series_folder);
            folder_row(ui, "Carpeta de películas:", &mut self.form.settings.movies_folder);
            folder_row(ui, "Carpeta genérica:", &mut self.form.settings.destination_folder);

            ui.add_space(8.0);
            ui.heading(egui::RichText::new("Debrid").color(ACCENT).size(15.0));
            ui.horizontal(|ui| {
                ui.label("Servicio:");
                ui.selectable_value(&mut self.form.settings.provider, Provider::Torbox, "TorBox");
                ui.selectable_value(
                    &mut self.form.settings.provider,
                    Provider::Realdebrid,
                    "Real-Debrid",
                );
            });
            secret_row(ui, "Token TorBox:", &mut self.form.torbox_token);
            secret_row(ui, "Token Real-Debrid:", &mut self.form.realdebrid_token);
            ui.label(
                egui::RichText::new(
                    "Los tokens se guardan en el Administrador de credenciales de Windows, nunca en la base de datos ni en los registros.",
                )
                .color(MUTED)
                .size(10.0),
            );

            ui.add_space(8.0);
            ui.heading(egui::RichText::new("Metadatos y búsqueda").color(ACCENT).size(15.0));
            secret_row(ui, "Clave TMDB:", &mut self.form.tmdb_key);
            folder_row(ui, "URL Jackett/Prowlarr:", &mut self.form.settings.jackett_url);
            secret_row(ui, "Clave Jackett/Prowlarr:", &mut self.form.jackett_key);

            ui.add_space(8.0);
            ui.heading(egui::RichText::new("Descargas").color(ACCENT).size(15.0));
            ui.horizontal(|ui| {
                ui.label("Descargas simultáneas:");
                ui.add(egui::Slider::new(
                    &mut self.form.settings.max_concurrent_downloads,
                    1..=8,
                ));
                ui.label(egui::RichText::new("(por defecto 3)").color(MUTED).size(10.0));
            });
            ui.checkbox(
                &mut self.form.settings.auto_remove_completed,
                "Borrar del debrid al completar",
            );
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.form.settings.subtitles_enabled, "Descargar subtítulos");
                ui.label("Idioma:");
                ui.add(
                    egui::TextEdit::singleline(&mut self.form.settings.subtitle_languages)
                        .desired_width(50.0),
                );
                ui.label(egui::RichText::new("(es / en)").color(MUTED).size(10.0));
            });

            ui.add_space(12.0);
            if ui.button("Guardar ajustes").clicked() {
                self.save_settings(ctx);
            }
        });
    }

    fn draw_log(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical()
            .stick_to_bottom(true)
            .show(ui, |ui| {
                if self.log.is_empty() {
                    ui.label(egui::RichText::new("Sin actividad todavía.").color(MUTED));
                }
                for line in &self.log {
                    ui.label(egui::RichText::new(line).monospace().size(11.0).color(TEXT));
                }
            });
    }
}

fn folder_row(ui: &mut egui::Ui, label: &str, value: &mut String) {
    ui.horizontal(|ui| {
        ui.label(label);
        ui.add(egui::TextEdit::singleline(value).desired_width(400.0));
    });
}

fn secret_row(ui: &mut egui::Ui, label: &str, value: &mut String) {
    ui.horizontal(|ui| {
        ui.label(label);
        ui.add(
            egui::TextEdit::singleline(value)
                .password(true)
                .desired_width(400.0),
        );
    });
}

fn status_label(transfer: &Transfer) -> (String, egui::Color32) {
    match transfer.status {
        TransferStatus::Queued => ("En cola".to_string(), MUTED),
        TransferStatus::Pending => ("Pendiente en el debrid".to_string(), MUTED),
        TransferStatus::Downloading => {
            let percent = if transfer.bytes_total > 0 {
                format!(
                    " {:.0}%",
                    (transfer.bytes_done as f64 / transfer.bytes_total as f64) * 100.0
                )
            } else {
                String::new()
            };
            (format!("Descargando{percent}"), ACCENT)
        }
        TransferStatus::Done => ("Completada".to_string(), OK),
        TransferStatus::Failed => ("Fallida".to_string(), ERR),
        TransferStatus::Cancelled => ("Cancelada".to_string(), MUTED),
    }
}

fn apply_theme(ctx: &egui::Context, dark: bool) {
    let mut visuals = if dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    if dark {
        visuals.panel_fill = BG;
        visuals.override_text_color = Some(TEXT);
    }
    visuals.selection.bg_fill = ACCENT.gamma_multiply(0.45);
    ctx.set_visuals(visuals);
    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(10.0, 6.0);
    });
}

impl eframe::App for UiApp {
    /// Called before every frame; no painting allowed here.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_messages();
        let active = self
            .transfers
            .iter()
            .any(|t| matches!(t.status, TransferStatus::Downloading));
        if active && self.last_transfer_poll.elapsed() >= Duration::from_millis(800) {
            self.last_transfer_poll = Instant::now();
            self.reload_transfers(ctx);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        ui.vertical(|ui| {
            self.draw_header(ui);
            self.draw_toast(ui);
            match self.tab {
                Tab::Transfers => self.draw_transfers(ui, &ctx),
                Tab::Search => self.draw_search(ui, &ctx),
                Tab::Settings => self.draw_settings(ui, &ctx),
                Tab::Log => self.draw_log(ui),
            }
        });

        let active = self
            .transfers
            .iter()
            .any(|t| matches!(t.status, TransferStatus::Downloading));
        if active {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
    }
}
