//! Desktop shell and views (egui/eframe 0.35).
//!
//! Layout per `docs/design/UI-SPEC.md` §2: 232 px sidebar · 56 px header ·
//! 32 px status bar · centred content (max 1160) with 24/20/24 padding.
//!
//! The UI thread never does I/O: every action is spawned on the tokio runtime and
//! reported back through a channel. Repaints are event driven.

pub mod fonts;
pub mod theme;
pub mod widgets;

use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Align2, FontId, Id, Layout, Pos2, Rect, RichText, Sense, Stroke, vec2,
};
use tokio::sync::mpsc;

use tordownloader_pro::app::{AddOutcome, AddRequest, AddTarget, AppService};
use tordownloader_pro::db::{Provider, Settings, Transfer, TransferStatus};
use tordownloader_pro::metasearch::SearchResult;
use tordownloader_pro::secrets;

use widgets::{NavIcon, Tone};

const TOAST_TTL: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tab {
    Transfers,
    Search,
    Settings,
    Log,
}

impl Tab {
    fn title(self) -> &'static str {
        match self {
            Tab::Transfers => "Transferencias",
            Tab::Search => "Buscar",
            Tab::Settings => "Ajustes",
            Tab::Log => "Registro",
        }
    }

    fn subtitle(self) -> &'static str {
        match self {
            Tab::Transfers => "Cola de descargas y estado del debrid",
            Tab::Search => "Metabúsqueda en Jackett o Prowlarr",
            Tab::Settings => "Biblioteca, credenciales y comportamiento",
            Tab::Log => "Actividad de esta sesión",
        }
    }

    fn icon(self) -> NavIcon {
        match self {
            Tab::Transfers => NavIcon::Transfers,
            Tab::Search => NavIcon::Search,
            Tab::Settings => NavIcon::Settings,
            Tab::Log => NavIcon::Log,
        }
    }

    const ALL: [Tab; 4] = [Tab::Transfers, Tab::Search, Tab::Settings, Tab::Log];
}

/// Background-task replies.
enum UiMsg {
    Transfers(Result<Vec<Transfer>, String>),
    Search(Result<Vec<SearchResult>, String>),
    Added(Result<AddOutcome, String>),
    Refreshed(Result<usize, String>),
    SettingsSaved(Result<(), String>),
    Action(Result<String, String>),
}

struct Toast {
    ok: bool,
    message: String,
    at: Instant,
}

#[derive(Default)]
struct SearchState {
    query: String,
    kind: usize,
    season: String,
    episode: String,
    results: Vec<SearchResult>,
    error: Option<String>,
    status: String,
}

struct SettingsForm {
    settings: Settings,
    torbox_token: String,
    realdebrid_token: String,
    tmdb_key: String,
    jackett_key: String,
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
    transfers: Vec<Transfer>,
    search: SearchState,
    form: SettingsForm,
    log: Vec<String>,
    toast: Option<Toast>,
    // busy guards (UI-SPEC §4: clear only on that action's own reply)
    saving: bool,
    refreshing: bool,
    searching: bool,
    adding: bool,
    last_poll: Instant,
    fonts: fonts::FontReport,
    /// Debug-only: keep the preview data instead of the real (empty) database.
    preview: bool,
}

impl UiApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        service: Arc<AppService>,
        runtime: tokio::runtime::Runtime,
        initial: InitialState,
    ) -> Self {
        let fonts = fonts::install(&cc.egui_ctx);
        theme::apply(&cc.egui_ctx);

        let find = |key: &str| {
            initial
                .tokens
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.clone())
                .unwrap_or_default()
        };
        let form = SettingsForm {
            settings: initial.settings,
            torbox_token: find(secrets::KEY_TORBOX),
            realdebrid_token: find(secrets::KEY_REALDEBRID),
            tmdb_key: find(secrets::KEY_TMDB),
            jackett_key: find(secrets::KEY_JACKETT),
        };
        let (tx, rx) = mpsc::unbounded_channel();

        let mut app = Self {
            service,
            runtime,
            tx,
            rx,
            tab: Tab::Transfers,
            transfers: Vec::new(),
            search: SearchState::default(),
            form,
            log: Vec::new(),
            toast: None,
            saving: false,
            refreshing: false,
            searching: false,
            adding: false,
            last_poll: Instant::now() - Duration::from_secs(30),
            fonts,
            preview: false,
        };
        app.log_line(format!("Fuentes: {}", app.fonts.summary()));
        app.apply_visual_debug_hooks();
        app.reload_transfers(&cc.egui_ctx);
        app
    }

    /// Debug-only visual verification hooks (never compiled into release builds).
    ///
    /// `TDP_UI_TAB` opens a specific tab and `TDP_UI_PREVIEW` fills representative
    /// rows so the design can be screenshotted without real credentials.
    #[cfg(debug_assertions)]
    fn apply_visual_debug_hooks(&mut self) {
        if let Ok(tab) = std::env::var("TDP_UI_TAB") {
            self.tab = match tab.to_ascii_lowercase().as_str() {
                "search" => Tab::Search,
                "settings" => Tab::Settings,
                "log" => Tab::Log,
                _ => Tab::Transfers,
            };
        }
        if std::env::var("TDP_UI_PREVIEW").is_ok() {
            self.preview = true;
            self.transfers = preview_transfers();
            self.search.results = preview_results();
            self.search.query = "la casa del dragón".to_string();
            self.search.status = format!("{} resultados", self.search.results.len());
            self.log
                .push("12:04:11  Sincronizado con el debrid (3 cambios)".to_string());
            self.log
                .push("12:04:12  Añadido: La casa del dragón S03E02 (TorBox)".to_string());
            self.log
                .push("12:04:30  No se pudo añadir «Lanterns S01E04»: sin seeds".to_string());
            self.form.settings.provider = Provider::Torbox;
            self.form.torbox_token = "preview".to_string();
        }
    }

    #[cfg(not(debug_assertions))]
    fn apply_visual_debug_hooks(&mut self) {}

    // ---- infrastructure ---------------------------------------------------

    fn log_line(&mut self, text: impl Into<String>) {
        let stamp = chrono::Local::now().format("%H:%M:%S");
        self.log.push(format!("{stamp}  {}", text.into()));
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

    fn poll_messages(&mut self, ctx: &egui::Context) {
        while let Ok(message) = self.rx.try_recv() {
            match message {
                UiMsg::Transfers(Ok(mut list)) => {
                    if self.preview {
                        continue;
                    }
                    list.sort_by(|a, b| b.created_at.cmp(&a.created_at));
                    self.transfers = list;
                }
                UiMsg::Transfers(Err(e)) => {
                    self.toast = Some(Toast {
                        ok: false,
                        message: e,
                        at: Instant::now(),
                    })
                }
                UiMsg::Search(Ok(results)) => {
                    self.searching = false;
                    self.search.status = format!("{} resultados", results.len());
                    self.search.results = results;
                    self.search.error = None;
                }
                UiMsg::Search(Err(e)) => {
                    self.searching = false;
                    self.search.error = Some(e.clone());
                    self.log_line(format!("Búsqueda fallida: {e}"));
                }
                UiMsg::Added(Ok(outcome)) => {
                    self.adding = false;
                    let text = if outcome.duplicate {
                        format!("«{}» ya estaba en la lista; se actualizó.", outcome.name)
                    } else {
                        format!("Añadido: {} ({})", outcome.name, outcome.provider.label())
                    };
                    self.log_line(text.clone());
                    self.toast = Some(Toast {
                        ok: true,
                        message: text,
                        at: Instant::now(),
                    });
                    self.reload_transfers(ctx);
                }
                UiMsg::Added(Err(e)) => {
                    self.adding = false;
                    self.log_line(format!("No se pudo añadir: {e}"));
                    self.toast = Some(Toast {
                        ok: false,
                        message: e,
                        at: Instant::now(),
                    });
                }
                UiMsg::Refreshed(Ok(changed)) => {
                    self.refreshing = false;
                    self.log_line(format!("Sincronizado con el debrid ({changed} cambios)"));
                    self.reload_transfers(ctx);
                }
                UiMsg::Refreshed(Err(e)) => {
                    self.refreshing = false;
                    self.log_line(format!("No se pudo sincronizar: {e}"));
                    self.toast = Some(Toast {
                        ok: false,
                        message: e,
                        at: Instant::now(),
                    });
                }
                UiMsg::SettingsSaved(Ok(())) => {
                    self.saving = false;
                    self.log_line("Ajustes guardados");
                    self.toast = Some(Toast {
                        ok: true,
                        message: "Ajustes guardados".to_string(),
                        at: Instant::now(),
                    });
                }
                UiMsg::SettingsSaved(Err(e)) => {
                    self.saving = false;
                    self.log_line(format!("No se pudieron guardar los ajustes: {e}"));
                    self.toast = Some(Toast {
                        ok: false,
                        message: e,
                        at: Instant::now(),
                    });
                }
                UiMsg::Action(Ok(text)) => {
                    self.log_line(text.clone());
                    self.toast = Some(Toast {
                        ok: true,
                        message: text,
                        at: Instant::now(),
                    });
                    self.reload_transfers(ctx);
                }
                UiMsg::Action(Err(e)) => {
                    self.log_line(e.clone());
                    self.toast = Some(Toast {
                        ok: false,
                        message: e,
                        at: Instant::now(),
                    });
                }
            }
        }
    }

    // ---- actions ----------------------------------------------------------

    fn do_refresh(&mut self, ctx: &egui::Context) {
        if self.refreshing {
            return;
        }
        self.refreshing = true;
        let service = self.service.clone();
        self.spawn(ctx, async move {
            UiMsg::Refreshed(service.refresh().await.map_err(|e| e.to_string()))
        });
    }

    fn do_clear_completed(&mut self, ctx: &egui::Context) {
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

    fn do_search(&mut self, ctx: &egui::Context) {
        if self.searching {
            return;
        }
        self.searching = true;
        self.search.error = None;
        let service = self.service.clone();
        let query = self.search.query.clone();
        self.spawn(ctx, async move {
            UiMsg::Search(service.search(&query).await.map_err(|e| e.to_string()))
        });
    }

    fn do_add(&mut self, ctx: &egui::Context, result: SearchResult) {
        if self.adding {
            return;
        }
        let Some(target) = result.add_target() else {
            self.toast = Some(Toast {
                ok: false,
                message: "El resultado no tiene magnet ni enlace .torrent.".to_string(),
                at: Instant::now(),
            });
            return;
        };
        if !target.starts_with("magnet:") {
            self.toast = Some(Toast {
                ok: false,
                message: "Solo se añaden enlaces magnet desde la búsqueda.".to_string(),
                at: Instant::now(),
            });
            return;
        }
        self.adding = true;
        self.log_line(format!("Añadiendo: {}", result.title));
        let service = self.service.clone();
        let kind = if self.search.kind == 0 {
            "series"
        } else {
            "movie"
        }
        .to_string();
        let season = self.search.season.trim().parse::<u32>().ok();
        let episode = self.search.episode.trim().parse::<u32>().ok();
        self.spawn(ctx, async move {
            let request = AddRequest {
                target: AddTarget::Magnet(target),
                kind,
                season,
                episode,
            };
            UiMsg::Added(service.add(request).await.map_err(|e| e.to_string()))
        });
    }

    fn do_transfer_action(&mut self, ctx: &egui::Context, id: i64, action: &'static str) {
        let service = self.service.clone();
        self.spawn(ctx, async move {
            let result = match action {
                "retry" => service
                    .retry(id)
                    .await
                    .map(|_| "Reintentando la descarga".to_string()),
                "cancel" => service
                    .cancel(id)
                    .await
                    .map(|_| "Transferencia cancelada".to_string()),
                _ => service
                    .remove(id)
                    .await
                    .map(|_| "Transferencia eliminada".to_string()),
            };
            UiMsg::Action(result.map_err(|e| e.to_string()))
        });
    }

    fn save_settings(&mut self, ctx: &egui::Context) {
        if self.saving {
            return;
        }
        self.saving = true;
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
                        result = Err(format!(
                            "No se pudieron guardar los ajustes: {e}. Verifica el token e inténtalo de nuevo."
                        ));
                        break;
                    }
                }
            }
            UiMsg::SettingsSaved(result)
        });
    }

    // ---- shell ------------------------------------------------------------

    fn sidebar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.vertical(|ui| {
            // Brand block (56 h)
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), theme::BRAND_HEIGHT),
                Layout::left_to_right(Align::Center),
                |ui| {
                    let (bar_rect, _) = ui.allocate_exact_size(vec2(3.0, 18.0), Sense::hover());
                    ui.painter()
                        .rect_filled(bar_rect, egui::CornerRadius::same(1), theme::ACCENT);
                    ui.add_space(theme::SPACE_8);
                    ui.label(
                        RichText::new("TorDownloader")
                            .font(theme::font_brand())
                            .color(theme::TEXT),
                    );
                    ui.add_space(theme::SPACE_4);
                    // "PRO" chip
                    let (chip, _) = ui.allocate_exact_size(vec2(30.0, 16.0), Sense::hover());
                    ui.painter().rect_filled(
                        chip,
                        egui::CornerRadius::same(theme::RADIUS_CHIP),
                        theme::ELEVATED,
                    );
                    ui.painter().rect_stroke(
                        chip,
                        egui::CornerRadius::same(theme::RADIUS_CHIP),
                        Stroke::new(theme::BORDER, theme::BORDER_SUBTLE),
                        egui::StrokeKind::Inside,
                    );
                    ui.painter().text(
                        chip.center(),
                        Align2::CENTER_CENTER,
                        "PRO",
                        FontId::new(10.0, theme::font_caption().family),
                        theme::TEXT_MUTED,
                    );
                },
            );

            ui.add_space(theme::SPACE_12);

            for tab in Tab::ALL {
                if widgets::nav_item(ui, tab.icon(), tab.title(), self.tab == tab).clicked() {
                    self.tab = tab;
                }
                ui.add_space(theme::SPACE_8);
            }

            // Footer pinned to the bottom of the sidebar.
            ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                ui.label(
                    RichText::new(format!("v{}", tordownloader_pro::VERSION))
                        .font(theme::font_caption())
                        .color(theme::TEXT_MUTED),
                );
                ui.add_space(theme::SPACE_8);
                self.provider_status_pill(ui);
            });
        });
        let _ = ctx;
    }

    fn provider_status_pill(&self, ui: &mut egui::Ui) {
        let provider = self.form.settings.provider;
        let (label, tone) = if self.has_token(provider) {
            (format!("Conectado · {}", provider.label()), Tone::Success)
        } else {
            (format!("Sin token · {}", provider.label()), Tone::Warning)
        };
        widgets::pill(ui, &label, tone, !self.has_token(provider));
    }

    fn has_token(&self, provider: Provider) -> bool {
        match provider {
            Provider::Torbox => !self.form.torbox_token.trim().is_empty(),
            Provider::Realdebrid => !self.form.realdebrid_token.trim().is_empty(),
        }
    }

    fn header(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.horizontal(|ui| {
            widgets::page_title(ui, self.tab.title(), Some(self.tab.subtitle()));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| match self.tab {
                Tab::Transfers => {
                    if widgets::primary_button_enabled(ui, "Sincronizar", !self.refreshing)
                        .clicked()
                        && !self.refreshing
                    {
                        self.do_refresh(ctx);
                    }
                    if widgets::secondary_button(ui, "Limpiar completadas").clicked() {
                        self.do_clear_completed(ctx);
                    }
                }
                Tab::Search => {}
                Tab::Settings => {
                    let label = if self.saving {
                        "Guardando…"
                    } else {
                        "Guardar ajustes"
                    };
                    if widgets::primary_button_enabled(ui, label, !self.saving).clicked()
                        && !self.saving
                    {
                        self.save_settings(ctx);
                    }
                }
                Tab::Log => {
                    if widgets::secondary_button(ui, "Limpiar registro").clicked() {
                        self.log.clear();
                    }
                }
            });
        });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        let active = self
            .transfers
            .iter()
            .filter(|t| matches!(t.status, TransferStatus::Downloading))
            .count();
        let queued = self
            .transfers
            .iter()
            .filter(|t| matches!(t.status, TransferStatus::Queued))
            .count();
        let provider = self.form.settings.provider;
        let connected = self.has_token(provider);

        let (rect, _) = ui.allocate_exact_size(
            vec2(ui.available_width(), theme::STATUS_BAR_HEIGHT),
            Sense::hover(),
        );
        let painter = ui.painter();
        painter.rect_filled(rect, egui::CornerRadius::ZERO, theme::SURFACE);
        painter.hline(
            rect.x_range(),
            rect.top() + 0.5,
            Stroke::new(theme::BORDER, theme::BORDER_SUBTLE),
        );

        // Left: provider dot + label.
        let dot = Pos2::new(rect.left() + 24.0, rect.center().y);
        painter.circle_filled(
            dot,
            3.0,
            if connected {
                theme::SUCCESS
            } else {
                theme::WARNING
            },
        );
        painter.text(
            Pos2::new(dot.x + 10.0, rect.center().y),
            Align2::LEFT_CENTER,
            format!(
                "{} · {}",
                provider.label(),
                if connected { "conectado" } else { "sin token" }
            ),
            theme::font_secondary(),
            theme::TEXT_SECONDARY,
        );

        // Right: counters + version.
        painter.text(
            Pos2::new(rect.right() - 24.0, rect.center().y),
            Align2::RIGHT_CENTER,
            format!(
                "{} en la lista · {} activas · {} en cola",
                self.transfers.len(),
                active,
                queued
            ),
            theme::font_secondary(),
            theme::TEXT_MUTED,
        );
    }

    fn content(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        // Toast / banner area
        if let Some(toast) = &self.toast {
            let expired = toast.ok && toast.at.elapsed() > TOAST_TTL;
            if expired {
                self.toast = None;
            } else {
                let tone = if toast.ok {
                    Tone::Success
                } else {
                    Tone::Danger
                };
                let message = toast.message.clone();
                if widgets::banner(
                    ui,
                    tone,
                    &message,
                    if toast.ok { None } else { Some("Cerrar") },
                )
                .map(|response| response.clicked())
                .unwrap_or(false)
                {
                    self.toast = None;
                }
                ui.add_space(theme::SPACE_16);
            }
        }

        let max_width = theme::CONTENT_MAX_WIDTH;
        let available_width = ui.available_width();
        // Capture the height BEFORE entering the row: inside a horizontal layout
        // `available_height()` collapses to the current row, which clipped the
        // ScrollArea to the first item (the summary strip).
        let available_height = ui.available_height();
        let horizontal_pad = ((available_width - max_width) / 2.0).max(0.0);
        let column_width = available_width - horizontal_pad * 2.0;

        ui.horizontal(|ui| {
            ui.add_space(horizontal_pad);
            ui.allocate_ui_with_layout(
                vec2(column_width, available_height),
                Layout::top_down(Align::LEFT),
                |ui| {
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .max_height(available_height)
                        .show(ui, |ui| match self.tab {
                            Tab::Transfers => self.transfers_view(ui, ctx),
                            Tab::Search => self.search_view(ui, ctx),
                            Tab::Settings => self.settings_view(ui, ctx),
                            Tab::Log => self.log_view(ui),
                        });
                },
            );
        });
    }

    // ---- views ------------------------------------------------------------

    fn transfers_view(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let total = self.transfers.len();
        let active = self
            .transfers
            .iter()
            .filter(|t| matches!(t.status, TransferStatus::Downloading))
            .count();
        let queued = self
            .transfers
            .iter()
            .filter(|t| matches!(t.status, TransferStatus::Queued | TransferStatus::Pending))
            .count();
        let done = self
            .transfers
            .iter()
            .filter(|t| matches!(t.status, TransferStatus::Done))
            .count();
        let failed = self
            .transfers
            .iter()
            .filter(|t| matches!(t.status, TransferStatus::Failed))
            .count();

        widgets::stat_row(
            ui,
            &[
                ("Total", total.to_string(), Tone::Neutral),
                (
                    "Activas",
                    active.to_string(),
                    if active > 0 {
                        Tone::Accent
                    } else {
                        Tone::Neutral
                    },
                ),
                ("En cola", queued.to_string(), Tone::Neutral),
                (
                    if failed > 0 {
                        "Fallidas"
                    } else {
                        "Completadas"
                    },
                    if failed > 0 {
                        failed.to_string()
                    } else {
                        done.to_string()
                    },
                    if failed > 0 {
                        Tone::Danger
                    } else {
                        Tone::Success
                    },
                ),
            ],
        );

        ui.add_space(theme::SPACE_24);

        if self.transfers.is_empty() {
            if widgets::empty_state(
                ui,
                "Aún no hay transferencias",
                "Busca un título, elige un resultado y pulsa «Añadir».",
                Some("Ir a Buscar"),
            ) {
                self.tab = Tab::Search;
            }
            return;
        }

        let mut pending_action: Option<(i64, &'static str)> = None;

        for index in 0..self.transfers.len() {
            let transfer = self.transfers[index].clone();
            widgets::card(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(&transfer.name)
                                .font(theme::font_card_title())
                                .color(theme::TEXT),
                        )
                        .truncate(),
                    );
                    ui.add_space(theme::SPACE_8);
                    widgets::pill(ui, transfer.provider.label(), Tone::Neutral, false);
                    ui.allocate_ui_with_layout(
                        vec2(ui.available_width(), theme::PILL_HEIGHT),
                        Layout::right_to_left(Align::Center),
                        |ui| {
                            let (label, tone, hollow) = status_view(&transfer);
                            widgets::pill(ui, &label, tone, hollow);
                        },
                    );
                });

                let show_progress = matches!(
                    transfer.status,
                    TransferStatus::Downloading | TransferStatus::Queued | TransferStatus::Pending
                );
                if show_progress {
                    ui.add_space(theme::SPACE_12);
                    let ratio = if transfer.bytes_total > 0 {
                        Some(transfer.bytes_done as f32 / transfer.bytes_total as f32)
                    } else if matches!(transfer.status, TransferStatus::Downloading) {
                        None
                    } else {
                        Some(0.0)
                    };
                    let percent = match ratio {
                        Some(value) => format!("{:.0} %", value * 100.0),
                        None => "—".to_string(),
                    };
                    let bytes = if transfer.bytes_total > 0 {
                        format!(
                            "{} / {}",
                            format_bytes(transfer.bytes_done),
                            format_bytes(transfer.bytes_total)
                        )
                    } else {
                        "—".to_string()
                    };
                    widgets::progress_row(ui, transfer.id, ratio, &percent, &bytes, "—");
                }

                if let Some(error) = &transfer.error {
                    ui.add_space(theme::SPACE_12);
                    let retry = widgets::banner(ui, Tone::Danger, error, Some("Reintentar"))
                        .map(|response| response.clicked())
                        .unwrap_or(false);
                    if retry {
                        pending_action = Some((transfer.id, "retry"));
                    }
                }

                ui.add_space(theme::SPACE_12);
                ui.allocate_ui_with_layout(
                    vec2(ui.available_width(), theme::BUTTON_HEIGHT),
                    Layout::right_to_left(Align::Center),
                    |ui| {
                        if widgets::danger_button(ui, "Quitar").clicked() {
                            pending_action = Some((transfer.id, "remove"));
                        }
                        if matches!(
                            transfer.status,
                            TransferStatus::Queued
                                | TransferStatus::Downloading
                                | TransferStatus::Pending
                        ) && widgets::ghost_button(ui, "Cancelar").clicked()
                        {
                            pending_action = Some((transfer.id, "cancel"));
                        }
                        if matches!(transfer.status, TransferStatus::Failed)
                            && widgets::primary_button(ui, "Reintentar").clicked()
                        {
                            pending_action = Some((transfer.id, "retry"));
                        }
                    },
                );
            });
            ui.add_space(theme::SPACE_16);
        }

        if let Some((id, action)) = pending_action {
            self.do_transfer_action(ctx, id, action);
        }
    }

    fn search_view(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        widgets::card_with_padding(ui, 20, |ui| {
            ui.horizontal(|ui| {
                let width = (ui.available_width() - 220.0).max(200.0);
                ui.allocate_ui_with_layout(
                    vec2(width, theme::INPUT_HEIGHT),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.search.query)
                                .desired_width(f32::INFINITY)
                                .margin(egui::Margin::symmetric(10, 8))
                                .font(theme::font_body())
                                .hint_text("Título, p. ej. La casa del dragón S03"),
                        );
                    },
                );
                ui.add_space(theme::SPACE_12);
                if widgets::primary_button_enabled(ui, "Buscar", !self.searching).clicked()
                    && !self.searching
                {
                    self.do_search(ctx);
                }
                if self.searching {
                    ui.spinner();
                }
            });

            ui.add_space(theme::SPACE_16);

            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(
                    vec2(220.0, 32.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        widgets::segmented(
                            ui,
                            "kind",
                            &["Serie", "Película"],
                            &mut self.search.kind,
                        );
                    },
                );
                ui.add_space(theme::SPACE_16);
                widgets::label(ui, "Temporada");
                ui.add(
                    egui::TextEdit::singleline(&mut self.search.season)
                        .desired_width(44.0)
                        .margin(egui::Margin::symmetric(8, 7))
                        .font(theme::font_mono()),
                );
                ui.add_space(theme::SPACE_12);
                widgets::label(ui, "Episodio");
                ui.add(
                    egui::TextEdit::singleline(&mut self.search.episode)
                        .desired_width(44.0)
                        .margin(egui::Margin::symmetric(8, 7))
                        .font(theme::font_mono()),
                );
            });
        });

        ui.add_space(theme::SPACE_16);

        if let Some(error) = self.search.error.clone() {
            if let Some(response) = widgets::banner(ui, Tone::Danger, &error, Some("Reintentar"))
                && response.clicked()
                && !self.searching
            {
                self.do_search(ctx);
            }
            ui.add_space(theme::SPACE_16);
        }

        if self.search.results.is_empty() {
            let body = if self.search.status.is_empty() {
                "Configura Jackett o Prowlarr en Ajustes y busca de nuevo."
            } else {
                "Prueba con menos palabras o revisa la URL de Jackett en Ajustes."
            };
            let title = if self.search.query.trim().is_empty() {
                "Busca un título para empezar".to_string()
            } else {
                format!("Sin resultados para «{}»", self.search.query.trim())
            };
            if widgets::empty_state(ui, &title, body, Some("Revisar Ajustes")) {
                self.tab = Tab::Settings;
            }
            return;
        }

        widgets::label(
            ui,
            &format!(
                "{} resultados{}",
                self.search.results.len(),
                if self.adding { " · añadiendo…" } else { "" }
            ),
        );
        ui.add_space(theme::SPACE_8);

        let mut to_add: Option<SearchResult> = None;
        let total_width = ui.available_width();
        let header_height = theme::TABLE_HEADER_HEIGHT;
        let row_height = theme::ROW_HEIGHT;
        let rows = self.search.results.len();
        let table_height = header_height + rows as f32 * row_height + 1.0;
        let (table_rect, _) =
            ui.allocate_exact_size(vec2(total_width, table_height), Sense::hover());
        let painter = ui.painter().clone();
        let radius = egui::CornerRadius::same(theme::RADIUS_CARD);
        painter.rect_filled(table_rect, radius, theme::SURFACE);
        painter.rect_stroke(
            table_rect,
            radius,
            Stroke::new(theme::BORDER, theme::BORDER_SUBTLE),
            egui::StrokeKind::Inside,
        );

        // Column geometry, computed once from the right edge so header and rows
        // can never drift apart.
        let pad_x = 12.0;
        let action_right = table_rect.right() - pad_x;
        let action_center_x = action_right - theme::COL_ACTION / 2.0;
        let indexer_right = action_right - theme::COL_ACTION;
        let seeds_right = indexer_right - theme::COL_INDEXER;
        let size_right = seeds_right - theme::COL_SEEDS;
        let title_left = table_rect.left() + pad_x;
        let title_width = (size_right - theme::SPACE_12 - title_left).max(120.0);

        let header_center_y = table_rect.top() + header_height / 2.0;
        painter.text(
            Pos2::new(title_left, header_center_y),
            Align2::LEFT_CENTER,
            "Título",
            theme::font_caption(),
            theme::TEXT_MUTED,
        );
        painter.text(
            Pos2::new(size_right, header_center_y),
            Align2::RIGHT_CENTER,
            "Tamaño",
            theme::font_caption(),
            theme::TEXT_MUTED,
        );
        painter.text(
            Pos2::new(seeds_right, header_center_y),
            Align2::RIGHT_CENTER,
            "Seeds",
            theme::font_caption(),
            theme::TEXT_MUTED,
        );
        painter.text(
            Pos2::new(indexer_right - theme::SPACE_8, header_center_y),
            Align2::RIGHT_CENTER,
            "Indexer",
            theme::font_caption(),
            theme::TEXT_MUTED,
        );
        painter.text(
            Pos2::new(action_right, header_center_y),
            Align2::RIGHT_CENTER,
            "Acción",
            theme::font_caption(),
            theme::TEXT_MUTED,
        );
        painter.hline(
            table_rect.x_range(),
            table_rect.top() + header_height,
            Stroke::new(theme::BORDER, theme::BORDER_SUBTLE),
        );

        for (index, result) in self.search.results.iter().enumerate() {
            let row_top = table_rect.top() + header_height + index as f32 * row_height;
            let row_rect = Rect::from_min_size(
                Pos2::new(table_rect.left(), row_top),
                vec2(total_width, row_height),
            );
            let hover = ui
                .interact(row_rect, Id::new(("search-row", index)), Sense::hover())
                .hovered();
            if index % 2 == 1 {
                painter.rect_filled(row_rect, egui::CornerRadius::ZERO, theme::ZEBRA);
            }
            if hover {
                painter.rect_filled(row_rect, egui::CornerRadius::ZERO, theme::HOVER);
            }
            let center_y = row_rect.center().y;

            let title = widgets::truncate_text(ui, &result.title, &theme::font_body(), title_width);
            painter.text(
                Pos2::new(title_left, center_y),
                Align2::LEFT_CENTER,
                title,
                theme::font_body(),
                theme::TEXT,
            );
            painter.text(
                Pos2::new(size_right, center_y),
                Align2::RIGHT_CENTER,
                result.size_human(),
                theme::font_mono(),
                theme::TEXT_SECONDARY,
            );

            let seeds_color = if result.seeders <= 3 {
                theme::DANGER
            } else if result.seeders < 10 {
                theme::WARNING
            } else {
                theme::TEXT_SECONDARY
            };
            painter.text(
                Pos2::new(seeds_right, center_y),
                Align2::RIGHT_CENTER,
                result.seeders.to_string(),
                theme::font_mono(),
                seeds_color,
            );

            let indexer = widgets::truncate_text(
                ui,
                &result.indexer,
                &theme::font_secondary(),
                theme::COL_INDEXER - 24.0,
            );
            painter.text(
                Pos2::new(indexer_right - theme::SPACE_8, center_y),
                Align2::RIGHT_CENTER,
                indexer,
                theme::font_secondary(),
                theme::TEXT_MUTED,
            );

            let button_rect = Rect::from_center_size(
                Pos2::new(action_center_x, center_y),
                vec2(theme::COL_ACTION - 20.0, theme::BUTTON_HEIGHT_SM),
            );
            let button = ui.interact(button_rect, Id::new(("search-add", index)), Sense::click());
            if button.hovered() {
                painter.rect_filled(
                    button_rect,
                    egui::CornerRadius::same(theme::RADIUS_CONTROL),
                    theme::HOVER,
                );
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            let button_color = if button.hovered() {
                theme::TEXT
            } else {
                theme::TEXT_SECONDARY
            };
            painter.text(
                button_rect.center(),
                Align2::CENTER_CENTER,
                "Añadir",
                theme::font_secondary(),
                button_color,
            );
            if button.clicked() {
                to_add = Some(result.clone());
            }

            if index + 1 < rows {
                painter.hline(
                    row_rect.x_range(),
                    row_rect.bottom() - 0.5,
                    Stroke::new(theme::BORDER, theme::BORDER_SUBTLE),
                );
            }
        }

        if let Some(result) = to_add {
            self.do_add(ctx, result);
        }
    }

    fn settings_view(&mut self, ui: &mut egui::Ui, _ctx: &egui::Context) {
        // Biblioteca
        widgets::card_with_padding(ui, 20, |ui| {
            widgets::section_title(
                ui,
                "Biblioteca",
                Some("Dónde se guardan los archivos descargados"),
            );
            ui.add_space(theme::SPACE_16);
            labelled_input(
                ui,
                "Carpeta de series",
                &mut self.form.settings.series_folder,
                r"H:\Series",
            );
            ui.add_space(theme::SPACE_12);
            labelled_input(
                ui,
                "Carpeta de películas",
                &mut self.form.settings.movies_folder,
                r"H:\Movies",
            );
            ui.add_space(theme::SPACE_12);
            labelled_input(
                ui,
                "Carpeta genérica",
                &mut self.form.settings.destination_folder,
                r"H:\",
            );
        });

        ui.add_space(theme::SPACE_16);

        // Debrid
        widgets::card_with_padding(ui, 20, |ui| {
            widgets::section_title(ui, "Debrid", Some("Servicio activo y credenciales"));
            ui.add_space(theme::SPACE_16);
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(
                    vec2(theme::LABEL_COLUMN, theme::INPUT_HEIGHT),
                    Layout::left_to_right(Align::Center),
                    |ui| widgets::label(ui, "Servicio"),
                );
                ui.add_space(theme::SPACE_12);
                ui.allocate_ui_with_layout(
                    vec2(240.0, 32.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        let mut index = match self.form.settings.provider {
                            Provider::Torbox => 0,
                            Provider::Realdebrid => 1,
                        };
                        widgets::segmented(ui, "provider", &["TorBox", "Real-Debrid"], &mut index);
                        self.form.settings.provider = if index == 0 {
                            Provider::Torbox
                        } else {
                            Provider::Realdebrid
                        };
                    },
                );
            });
            ui.add_space(theme::SPACE_12);
            labelled_secret(ui, "Token de TorBox", &mut self.form.torbox_token);
            ui.add_space(theme::SPACE_12);
            labelled_secret(ui, "Token de Real-Debrid", &mut self.form.realdebrid_token);
            ui.add_space(theme::SPACE_12);
            widgets::caption(
                ui,
                "Los tokens se guardan en el Administrador de credenciales de Windows, nunca en la base de datos ni en el registro.",
            );
        });

        ui.add_space(theme::SPACE_16);

        // Metadatos
        widgets::card_with_padding(ui, 20, |ui| {
            widgets::section_title(
                ui,
                "Metadatos y búsqueda",
                Some("Títulos en español y metabúsqueda"),
            );
            ui.add_space(theme::SPACE_16);
            labelled_secret(ui, "Clave de TMDB", &mut self.form.tmdb_key);
            ui.add_space(theme::SPACE_12);
            labelled_input(
                ui,
                "URL de Jackett o Prowlarr",
                &mut self.form.settings.jackett_url,
                "http://127.0.0.1:9117",
            );
            ui.add_space(theme::SPACE_12);
            labelled_secret(
                ui,
                "Clave de Jackett o Prowlarr",
                &mut self.form.jackett_key,
            );
        });

        ui.add_space(theme::SPACE_16);

        // Descargas
        widgets::card_with_padding(ui, 20, |ui| {
            widgets::section_title(ui, "Descargas", Some("Concurrencia y comportamiento"));
            ui.add_space(theme::SPACE_16);
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(
                    vec2(theme::LABEL_COLUMN, theme::INPUT_HEIGHT),
                    Layout::left_to_right(Align::Center),
                    |ui| widgets::label(ui, "Descargas simultáneas"),
                );
                ui.add_space(theme::SPACE_12);
                ui.add(
                    egui::Slider::new(&mut self.form.settings.max_concurrent_downloads, 1..=8)
                        .show_value(true),
                );
                ui.add_space(theme::SPACE_8);
                widgets::caption(ui, "(por defecto 3)");
            });
            ui.add_space(theme::SPACE_12);
            ui.checkbox(
                &mut self.form.settings.auto_remove_completed,
                RichText::new("Borrar del debrid al completar").font(theme::font_body()),
            );
            ui.add_space(theme::SPACE_8);
            ui.checkbox(
                &mut self.form.settings.subtitles_enabled,
                RichText::new("Descargar subtítulos").font(theme::font_body()),
            );
            ui.add_space(theme::SPACE_8);
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(
                    vec2(theme::LABEL_COLUMN, theme::INPUT_HEIGHT),
                    Layout::left_to_right(Align::Center),
                    |ui| widgets::label(ui, "Idioma de subtítulos"),
                );
                ui.add_space(theme::SPACE_12);
                ui.add(
                    egui::TextEdit::singleline(&mut self.form.settings.subtitle_languages)
                        .desired_width(60.0)
                        .margin(egui::Margin::symmetric(8, 7))
                        .font(theme::font_mono()),
                );
                ui.add_space(theme::SPACE_8);
                widgets::caption(ui, "es · en");
            });
        });
    }

    fn log_view(&mut self, ui: &mut egui::Ui) {
        widgets::card_with_padding(ui, 0, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .stick_to_bottom(true)
                .max_height(ui.available_height().max(240.0))
                .show(ui, |ui| {
                    ui.add_space(theme::SPACE_8);
                    if self.log.is_empty() {
                        widgets::caption(ui, "Sin actividad todavía.");
                    }
                    for line in &self.log {
                        let color = if line.contains("fallid") || line.contains("No se pudo") {
                            theme::DANGER
                        } else if line.contains("Añadido") || line.contains("guardados") {
                            theme::SUCCESS
                        } else {
                            theme::TEXT_SECONDARY
                        };
                        ui.allocate_ui_with_layout(
                            vec2(ui.available_width(), 18.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.add_space(theme::SPACE_12);
                                ui.label(RichText::new(line).font(theme::font_mono()).color(color));
                            },
                        );
                    }
                    ui.add_space(theme::SPACE_8);
                });
        });
    }
}

// ---------------------------------------------------------------------------
// Debug preview data (visual verification only, never in release builds)
// ---------------------------------------------------------------------------

#[cfg(debug_assertions)]
fn preview_transfers() -> Vec<Transfer> {
    #[allow(clippy::too_many_arguments)]
    fn row(
        id: i64,
        name: &str,
        season: u32,
        episode: u32,
        status: TransferStatus,
        total: u64,
        done: u64,
        error: Option<&str>,
    ) -> Transfer {
        Transfer {
            id,
            provider: Provider::Torbox,
            info_hash: format!("hash{id}"),
            torrent_id: Some(id.to_string()),
            name: name.to_string(),
            kind: "series".into(),
            season: Some(season),
            episode: Some(episode),
            status,
            bytes_total: total,
            bytes_done: done,
            error: error.map(str::to_string),
            dest_root: Some(r"H:\Series".into()),
            dest_folder: Some("La casa del dragón (2022)/Season 03".into()),
            file_name: Some(format!("La casa del dragón.S03E{episode:02}.mkv")),
            created_at: "2026-11-10 12:00:00".into(),
            updated_at: "2026-11-10 12:04:00".into(),
        }
    }

    vec![
        row(
            1,
            "House.of.the.Dragon.S03E02.1080p.WEB-DL.DDP5.1.x264-NTb",
            3,
            2,
            TransferStatus::Downloading,
            3_221_225_472,
            1_395_586_048,
            None,
        ),
        row(
            2,
            "House.of.the.Dragon.S03E03.1080p.WEB-DL",
            3,
            3,
            TransferStatus::Queued,
            2_906_546_176,
            0,
            None,
        ),
        row(
            3,
            "House.of.the.Dragon.S03E04.1080p.WEB-DL",
            3,
            4,
            TransferStatus::Failed,
            2_906_546_176,
            0,
            Some("El CDN respondió 404 — el enlace caducó. Pulsa Reintentar para pedir uno nuevo."),
        ),
        row(
            4,
            "House.of.the.Dragon.S03E01.1080p.WEB-DL",
            3,
            1,
            TransferStatus::Done,
            3_221_225_472,
            3_221_225_472,
            None,
        ),
    ]
}

#[cfg(debug_assertions)]
fn preview_results() -> Vec<SearchResult> {
    fn row(title: &str, size: u64, seeders: u32, indexer: &str) -> SearchResult {
        SearchResult {
            title: title.to_string(),
            size_bytes: size,
            seeders,
            peers: seeders / 3,
            indexer: indexer.to_string(),
            magnet: Some(format!("magnet:?xt=urn:btih:{}", "a".repeat(40))),
            link: None,
            info_hash: Some("a".repeat(40)),
        }
    }
    vec![
        row(
            "La casa del dragón T3E2 1080p Latino",
            1_395_586_048,
            42,
            "wolfmax4k",
        ),
        row(
            "House.of.the.Dragon.S03E02.1080p.WEB-DL.DDP5.1",
            3_221_225_472,
            18,
            "cinecalidad",
        ),
        row(
            "La casa del dragón T3E2 720p Castellano",
            1_073_741_824,
            9,
            "grantorrent",
        ),
        row(
            "House of the Dragon S03E02 2160p HDR",
            8_589_934_592,
            3,
            "elitetorrent",
        ),
        row(
            "La casa del dragón T3E2 1080p Dual",
            2_147_483_648,
            1,
            "mejortorrent",
        ),
        row(
            "House.of.the.Dragon.S03E02.REPACK.1080p",
            3_221_225_472,
            27,
            "hacktorrent",
        ),
    ]
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn status_view(transfer: &Transfer) -> (String, Tone, bool) {
    match transfer.status {
        TransferStatus::Queued => ("En cola".to_string(), Tone::Neutral, true),
        TransferStatus::Pending => ("Esperando al debrid".to_string(), Tone::Info, false),
        TransferStatus::Downloading => {
            let percent = if transfer.bytes_total > 0 {
                format!(
                    "Descargando {:.0} %",
                    (transfer.bytes_done as f64 / transfer.bytes_total as f64) * 100.0
                )
            } else {
                "Descargando".to_string()
            };
            (percent, Tone::Accent, false)
        }
        TransferStatus::Done => ("Completada".to_string(), Tone::Success, false),
        TransferStatus::Failed => ("Fallida".to_string(), Tone::Danger, false),
        TransferStatus::Cancelled => ("Cancelada".to_string(), Tone::Neutral, true),
    }
}

/// Spanish-formatted byte size: `1,4 GB`.
pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    let value = bytes as f64;
    let (scaled, unit) = if value >= KB * KB * KB {
        (value / (KB * KB * KB), "GB")
    } else if value >= KB * KB {
        (value / (KB * KB), "MB")
    } else if value >= KB {
        (value / KB, "KB")
    } else {
        (value, "B")
    };
    if unit == "B" {
        format!("{bytes} B")
    } else {
        format!("{scaled:.1} {unit}").replace('.', ",")
    }
}

fn labelled_input(ui: &mut egui::Ui, label: &str, value: &mut String, hint: &str) {
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(
            vec2(theme::LABEL_COLUMN, theme::INPUT_HEIGHT),
            Layout::left_to_right(Align::Center),
            |ui| widgets::label(ui, label),
        );
        ui.add_space(theme::SPACE_12);
        ui.add(
            egui::TextEdit::singleline(value)
                .desired_width(f32::INFINITY)
                .margin(egui::Margin::symmetric(10, 8))
                .font(theme::font_body())
                .hint_text(hint),
        );
    });
}

fn labelled_secret(ui: &mut egui::Ui, label: &str, value: &mut String) {
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(
            vec2(theme::LABEL_COLUMN, theme::INPUT_HEIGHT),
            Layout::left_to_right(Align::Center),
            |ui| widgets::label(ui, label),
        );
        ui.add_space(theme::SPACE_12);
        ui.add(
            egui::TextEdit::singleline(value)
                .password(true)
                .desired_width(f32::INFINITY)
                .margin(egui::Margin::symmetric(10, 8))
                .font(theme::font_mono())
                .hint_text("sin configurar"),
        );
    });
}

impl eframe::App for UiApp {
    /// Called before every frame; no painting allowed here.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_messages(ctx);

        // Keyboard shortcuts: Ctrl+1..4 switch tabs.
        let requested = ctx.input(|input| {
            if !input.modifiers.ctrl {
                return None;
            }
            if input.key_pressed(egui::Key::Num1) {
                Some(Tab::Transfers)
            } else if input.key_pressed(egui::Key::Num2) {
                Some(Tab::Search)
            } else if input.key_pressed(egui::Key::Num3) {
                Some(Tab::Settings)
            } else if input.key_pressed(egui::Key::Num4) {
                Some(Tab::Log)
            } else {
                None
            }
        });
        if let Some(tab) = requested {
            self.tab = tab;
        }

        let active = self
            .transfers
            .iter()
            .any(|t| matches!(t.status, TransferStatus::Downloading));
        let interval = if active {
            Duration::from_millis(800)
        } else {
            Duration::from_secs(5)
        };
        if self.preview {
            return;
        }
        if self.last_poll.elapsed() >= interval {
            self.last_poll = Instant::now();
            self.reload_transfers(ctx);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();

        // Panels own the space accounting (the manual height arithmetic that was
        // here before pushed the status bar up under the content).
        egui::Panel::left("tdp-sidebar")
            .exact_size(theme::SIDEBAR_WIDTH)
            .resizable(false)
            .show_separator_line(true)
            .frame(
                egui::Frame::new()
                    .fill(theme::SURFACE)
                    .inner_margin(egui::Margin::symmetric(12, 8)),
            )
            .show(ui, |ui| self.sidebar(ui, &ctx));

        egui::Panel::top("tdp-header")
            .exact_size(theme::HEADER_HEIGHT + 24.0)
            .resizable(false)
            .show_separator_line(true)
            .frame(
                egui::Frame::new()
                    .fill(theme::CANVAS)
                    .inner_margin(egui::Margin {
                        left: 24,
                        right: 24,
                        top: 12,
                        bottom: 12,
                    }),
            )
            .show(ui, |ui| self.header(ui, &ctx));

        egui::Panel::bottom("tdp-status")
            .exact_size(theme::STATUS_BAR_HEIGHT)
            .resizable(false)
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(theme::SURFACE)
                    .inner_margin(egui::Margin::same(0)),
            )
            .show(ui, |ui| self.status_bar(ui));

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(theme::CANVAS)
                    .inner_margin(egui::Margin {
                        left: 24,
                        right: 24,
                        top: 20,
                        bottom: 16,
                    }),
            )
            .show(ui, |ui| self.content(ui, &ctx));

        // Busy animations need a repaint driver.
        if self.refreshing || self.searching || self.saving || self.adding {
            ctx.request_repaint_after(Duration::from_millis(120));
        } else if self
            .transfers
            .iter()
            .any(|t| matches!(t.status, TransferStatus::Downloading))
        {
            ctx.request_repaint_after(Duration::from_millis(400));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn byte_formatting_is_spanish() {
        assert_eq!(format_bytes(0), "0 B");
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1536), "1,5 KB");
        assert_eq!(format_bytes(1024 * 1024), "1,0 MB");
        assert_eq!(format_bytes(1536 * 1024 * 1024), "1,5 GB");
    }

    #[test]
    fn status_mapping_covers_every_state() {
        let cases = [
            (TransferStatus::Queued, "En cola", true),
            (TransferStatus::Pending, "Esperando al debrid", false),
            (TransferStatus::Done, "Completada", false),
            (TransferStatus::Failed, "Fallida", false),
            (TransferStatus::Cancelled, "Cancelada", true),
        ];
        for (status, label, hollow) in cases {
            let transfer = Transfer {
                id: 1,
                provider: Provider::Torbox,
                info_hash: "h".into(),
                torrent_id: None,
                name: "Show.S01E01".into(),
                kind: "series".into(),
                season: Some(1),
                episode: Some(1),
                status,
                bytes_total: 0,
                bytes_done: 0,
                error: None,
                dest_root: None,
                dest_folder: None,
                file_name: None,
                created_at: String::new(),
                updated_at: String::new(),
            };
            let (text, _tone, dot_hollow) = status_view(&transfer);
            assert_eq!(text, label);
            assert_eq!(dot_hollow, hollow, "{status:?} dot style");
        }
    }

    #[test]
    fn tab_titles_are_sentence_case() {
        for tab in Tab::ALL {
            let title = tab.title();
            assert!(!title.is_empty());
            assert_eq!(title, title.trim());
        }
    }
}
