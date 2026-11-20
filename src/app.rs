//! Application service: the only place that composes debrid + TMDB + layout +
//! queue + database.
//!
//! Flow: `add` registers a transfer, `refresh` polls the provider and, once the
//! torrent is ready, resolves the CDN link and enqueues one download; the queue
//! event loop finalizes each completed file (Jellyfin rename + subtitle sidecars)
//! and records the outcome.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::sync::{RwLock, broadcast};

use crate::cache::{SessionCache, resolution_key};
use crate::db::{
    DbHandle, NewTransfer, Provider, Settings, Transfer, TransferPatch, TransferStatus,
};
use crate::debrid::{AddResult, BaseUrls, DebridClient, TorrentInfo, TorrentState};
use crate::downloader::Downloader;
use crate::error::{AppError, Result};
use crate::http::build_client;
use crate::layout::{self, CanonicalMeta, MediaKind};
use crate::secrets::{self, SecretStore};
use crate::sources::SearchResult;
use crate::subtitles::SubtitleClient;
use crate::tmdb::TmdbClient;
use crate::worker::{self, DownloadJob, QueueConfig, QueueEvent, QueueHandle, RealEngine};

/// What to add.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddTarget {
    Magnet(String),
    TorrentFile(PathBuf),
}

/// Add request from the UI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddRequest {
    pub target: AddTarget,
    /// `movie` | `series`
    pub kind: String,
    pub season: Option<u32>,
    pub episode: Option<u32>,
}

/// Result of an add.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddOutcome {
    pub transfer_id: i64,
    pub name: String,
    /// True when the same (provider, hash/id) was already tracked.
    pub duplicate: bool,
    pub provider: Provider,
}

/// Episodes already on disk / already queued for a season.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EpisodeScan {
    pub episodes: Vec<u32>,
    pub queued: Vec<u32>,
}

/// Orchestrator shared by the UI and background tasks.
pub struct AppService {
    db: DbHandle,
    settings: RwLock<Settings>,
    secrets: Arc<dyn SecretStore>,
    http: reqwest::Client,
    bases: BaseUrls,
    tmdb: TmdbClient,
    subtitles: SubtitleClient,
    queue: QueueHandle,
    season_cache: tokio::sync::Mutex<SessionCache<String, Vec<u32>>>,
    events: broadcast::Sender<ServiceEvent>,
}

/// Coarse events for the UI (fine-grained progress travels on the queue channel).
#[derive(Debug, Clone)]
pub enum ServiceEvent {
    TransfersChanged,
    Log(String),
}

impl AppService {
    /// Build the service and start the queue + event loop.
    pub fn start(
        db: DbHandle,
        settings: Settings,
        secrets: Arc<dyn SecretStore>,
        bases: BaseUrls,
    ) -> Result<Arc<Self>> {
        let http = build_client()?;
        let tmdb = TmdbClient::new(
            http.clone(),
            bases.tmdb_api.clone(),
            secrets.get(secrets::KEY_TMDB)?,
        );
        let subtitles = SubtitleClient::production(http.clone());

        let engine = Arc::new(RealEngine {
            downloader: Downloader::new(http.clone()),
        });
        let (queue, queue_events) = worker::spawn(
            engine,
            QueueConfig {
                slots: settings.effective_slots(),
                ..QueueConfig::default()
            },
        );
        let (events, _) = broadcast::channel(256);

        let service = Arc::new(Self {
            db,
            settings: RwLock::new(settings),
            secrets,
            http,
            bases,
            tmdb,
            subtitles,
            queue,
            season_cache: tokio::sync::Mutex::new(SessionCache::new(
                std::time::Duration::from_secs(60 * 60),
                100,
            )),
            events,
        });

        let loop_service = service.clone();
        tokio::spawn(async move { loop_service.consume_queue_events(queue_events).await });

        Ok(service)
    }

    /// Subscribe to coarse service events.
    pub fn subscribe(&self) -> broadcast::Receiver<ServiceEvent> {
        self.events.subscribe()
    }

    fn notify_transfers(&self) {
        let _ = self.events.send(ServiceEvent::TransfersChanged);
    }

    pub async fn settings(&self) -> Settings {
        self.settings.read().await.clone()
    }

    pub async fn save_settings(&self, settings: Settings) -> Result<()> {
        let to_store = settings.clone();
        self.db.run(move |db| db.save_settings(&to_store)).await?;
        *self.settings.write().await = settings;
        self.notify_transfers();
        Ok(())
    }

    pub fn secret(&self, key: &str) -> Result<Option<String>> {
        self.secrets.get(key)
    }

    pub fn save_secret(&self, key: &str, value: &str) -> Result<()> {
        self.secrets.set(key, value)
    }

    /// Provider client for the currently selected service.
    pub fn provider(&self) -> DebridClient {
        match self.provider_kind() {
            Provider::Torbox => DebridClient::Torbox(crate::debrid::torbox::TorboxClient::new(
                self.http.clone(),
                self.bases.torbox_api.clone(),
            )),
            Provider::Realdebrid => {
                DebridClient::Realdebrid(crate::debrid::realdebrid::RealdebridClient::new(
                    self.http.clone(),
                    self.bases.realdebrid_api.clone(),
                    self.bases.realdebrid_oauth.clone(),
                ))
            }
        }
    }

    fn provider_kind(&self) -> Provider {
        self.settings
            .try_read()
            .map(|s| s.provider)
            .unwrap_or(Provider::Torbox)
    }

    fn token_key(provider: Provider) -> &'static str {
        match provider {
            Provider::Torbox => secrets::KEY_TORBOX,
            Provider::Realdebrid => secrets::KEY_REALDEBRID,
        }
    }

    /// Token for `provider`, or a user-actionable error naming the field.
    pub fn require_token(&self, provider: Provider) -> Result<String> {
        match self.secrets.get(Self::token_key(provider))? {
            Some(token) if !token.trim().is_empty() => Ok(token),
            _ => Err(AppError::Config(format!(
                "no hay token de {} configurado (Ajustes → {}).",
                provider.label(),
                provider.label()
            ))),
        }
    }

    /// Name used for a transfer until the provider reports the real torrent name.
    pub const PENDING_NAME: &str = "Pendiente…";

    /// Replace the placeholder once the provider knows the torrent's name.
    fn provider_name_override(stored: &str, provider: &str) -> Option<String> {
        let provider = provider.trim();
        if provider.is_empty() {
            return None;
        }
        let stored = stored.trim();
        let is_placeholder =
            stored.is_empty() || stored == Self::PENDING_NAME || stored == "Pendiente...";
        (is_placeholder && stored != provider).then(|| provider.to_string())
    }

    /// Register a magnet / `.torrent` on the provider and in the database.
    pub async fn add(&self, request: AddRequest) -> Result<AddOutcome> {
        let provider = self.provider();
        let provider_kind = provider.provider();
        let api = provider.as_provider();
        let token = self.require_token(provider_kind)?;

        let added: AddResult = match &request.target {
            AddTarget::Magnet(magnet) => {
                if !magnet.starts_with("magnet:") {
                    return Err(AppError::Validation(
                        "el enlace no es un magnet válido".to_string(),
                    ));
                }
                api.add_magnet(magnet, &token).await?
            }
            AddTarget::TorrentFile(path) => api.add_torrent_file(path, &token).await?,
        };

        // Dedupe key: the info hash when the provider returns one, else a
        // provider-scoped synthetic key (Real-Debrid rarely returns a hash).
        let hash = added
            .hash
            .clone()
            .or_else(|| match &request.target {
                AddTarget::Magnet(magnet) => crate::debrid::info_hash_from_magnet(magnet),
                AddTarget::TorrentFile(_) => None,
            })
            .unwrap_or_else(|| format!("id:{}", added.id));

        let existing = self
            .db
            .run({
                let hash = hash.clone();
                move |db| db.find_transfer_by_hash(provider_kind, &hash)
            })
            .await?;

        let name = added
            .name
            .clone()
            .unwrap_or_else(|| Self::PENDING_NAME.to_string());

        let new = NewTransfer {
            provider: provider_kind,
            info_hash: hash,
            torrent_id: Some(added.id.clone()),
            name: name.clone(),
            kind: request.kind.clone(),
            season: request.season,
            episode: request.episode,
            status: TransferStatus::Pending,
            bytes_total: 0,
            dest_root: None,
            dest_folder: None,
            file_name: None,
        };
        let transfer_id = self.db.run(move |db| db.upsert_transfer(&new)).await?;
        self.notify_transfers();

        Ok(AddOutcome {
            transfer_id,
            name,
            duplicate: existing.is_some(),
            provider: provider_kind,
        })
    }

    /// Poll the provider once and advance every tracked transfer.
    ///
    /// Returns how many transfers changed state.
    pub async fn refresh(&self) -> Result<usize> {
        let provider = self.provider();
        let provider_kind = provider.provider();
        let api = provider.as_provider();
        let token = self.require_token(provider_kind)?;

        let remote = api.list_torrents(&token).await?;
        let mut changed = 0;

        for info in remote {
            let info_clone = info.clone();
            let row = self
                .db
                .run(move |db| {
                    if let Some(hash) = info_clone.hash.as_deref()
                        && let Some(found) = db.find_transfer_by_hash(provider_kind, hash)?
                    {
                        return Ok(Some(found));
                    }
                    db.find_transfer_by_torrent_id(provider_kind, &info_clone.id)
                })
                .await?;

            // The worker never creates rows for torrents the user did not add.
            let Some(row) = row else { continue };

            let status = match &info.state {
                TorrentState::Completed
                    if !matches!(
                        row.status,
                        TransferStatus::Done | TransferStatus::Downloading
                    ) =>
                {
                    TransferStatus::Queued
                }
                TorrentState::Completed => row.status,
                TorrentState::Downloading => TransferStatus::Downloading,
                TorrentState::WaitingFilesSelection | TorrentState::MagnetConversion => {
                    TransferStatus::Pending
                }
                TorrentState::Error(message) => {
                    let message = message.clone();
                    self.db
                        .run(move |db| {
                            db.update_transfer(
                                row.id,
                                &TransferPatch {
                                    status: Some(TransferStatus::Failed),
                                    error: Some(Some(message)),
                                    ..Default::default()
                                },
                            )
                        })
                        .await?;
                    changed += 1;
                    continue;
                }
                _ => row.status,
            };

            let resolved_name = Self::provider_name_override(&row.name, &info.name);
            if status != row.status || info.bytes != row.bytes_total || resolved_name.is_some() {
                let row_id = row.id;
                let bytes = info.bytes;
                let name_for_patch = resolved_name.clone();
                self.db
                    .run(move |db| {
                        db.update_transfer(
                            row_id,
                            &TransferPatch {
                                name: name_for_patch,
                                status: Some(status),
                                bytes_total: Some(bytes),
                                ..Default::default()
                            },
                        )
                    })
                    .await?;
                changed += 1;
            }

            if info.state.is_ready() {
                // Real-Debrid needs explicit file selection before it can hand
                // out links; TorBox's implementation is a no-op.
                if info.state == TorrentState::WaitingFilesSelection
                    || info.files.iter().all(|f| f.id.is_empty())
                {
                    let _ = api.select_all_files(&info.id, &token, &info).await;
                }
                let still_valid = matches!(
                    row.status,
                    TransferStatus::Pending | TransferStatus::Queued | TransferStatus::Failed
                );
                if still_valid || row.status == TransferStatus::Downloading {
                    let display_name = resolved_name.clone().unwrap_or_else(|| row.name.clone());
                    if let Err(err) = self
                        .prepare_download(&row, &display_name, &info, &token)
                        .await
                    {
                        let message = err.to_string();
                        let row_id = row.id;
                        self.db
                            .run(move |db| {
                                db.update_transfer(
                                    row_id,
                                    &TransferPatch {
                                        status: Some(TransferStatus::Failed),
                                        error: Some(Some(message)),
                                        ..Default::default()
                                    },
                                )
                            })
                            .await?;
                        changed += 1;
                    } else {
                        changed += 1;
                    }
                }
            }
        }

        if changed > 0 {
            self.notify_transfers();
        }
        Ok(changed)
    }

    /// Resolve the CDN link for the transfer's target file and enqueue it.
    async fn prepare_download(
        &self,
        row: &Transfer,
        display_name: &str,
        info: &TorrentInfo,
        token: &str,
    ) -> Result<()> {
        let provider = self.provider();
        let api = provider.as_provider();

        // The toggle decides whether a torrent without video may be downloaded
        // at all; the provider needs it to pick the files to resolve.
        let settings = self.settings().await;
        let downloads = api
            .resolve_downloads(info, token, settings.allow_any_file)
            .await?;
        let chosen = choose_file(&downloads, row).ok_or_else(|| {
            AppError::Validation("el torrent no contiene ningún archivo descargable".to_string())
        })?;

        let kind = MediaKind::from_type_str(&row.kind);
        // Metadata is only meaningful for media: asking TMDB about an ISO gave
        // folders like "El pendiente (1951)" for an Ubuntu image.
        let meta = if !is_media_file(&chosen.file_name) {
            None
        } else {
            let parsed = layout::parse_release_name(display_name);
            self.tmdb.resolve(&parsed.title, kind).await.ok().flatten()
        };
        let destination =
            self.compute_destination(&settings, display_name, kind, row.season, meta.as_ref())?;

        let file_name = layout::safe_segment(&sanitize_file_name(&chosen.file_name));
        let dest_dir = destination.root.join(&destination.folder);
        let dest_path = dest_dir.join(&file_name);

        let job = DownloadJob {
            transfer_id: row.id,
            url: chosen.url.clone(),
            dest: dest_path.clone(),
            expected_size: chosen.size,
            label: file_name.clone(),
        };
        self.queue.add(job)?;

        let root = destination.root.to_string_lossy().to_string();
        let folder = destination.folder.clone();
        let row_id = row.id;
        let total = chosen.size;
        self.db
            .run(move |db| {
                db.update_transfer(
                    row_id,
                    &TransferPatch {
                        status: Some(TransferStatus::Downloading),
                        bytes_total: Some(total),
                        error: Some(None),
                        dest_root: Some(root),
                        dest_folder: Some(folder),
                        file_name: Some(file_name),
                        ..Default::default()
                    },
                )
            })
            .await?;
        self.notify_transfers();
        Ok(())
    }

    /// Destination calculation, with the TMDB canonical title when available.
    fn compute_destination(
        &self,
        settings: &Settings,
        torrent_name: &str,
        kind: MediaKind,
        season_override: Option<u32>,
        meta: Option<&CanonicalMeta>,
    ) -> Result<crate::error::Destination> {
        layout::compute_destination_with_meta(
            &settings.effective_roots(),
            torrent_name,
            kind,
            season_override,
            meta,
        )
    }

    /// Queue event loop: finalize completed files, record failures.
    async fn consume_queue_events(self: Arc<Self>, mut events: broadcast::Receiver<QueueEvent>) {
        loop {
            let event = match events.recv().await {
                Ok(event) => event,
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            };
            match event {
                QueueEvent::Completed { id, bytes } => {
                    if let Err(err) = self.finalize_transfer(id, bytes).await {
                        tracing::warn!(transfer = id, error = %err, "no se pudo finalizar la descarga");
                        let message = err.to_string();
                        let _ = self
                            .db
                            .run(move |db| {
                                db.update_transfer(
                                    id,
                                    &TransferPatch {
                                        status: Some(TransferStatus::Failed),
                                        error: Some(Some(message)),
                                        ..Default::default()
                                    },
                                )
                            })
                            .await;
                    }
                }
                QueueEvent::Failed { id, error, .. } => {
                    let _ = self
                        .db
                        .run(move |db| {
                            db.update_transfer(
                                id,
                                &TransferPatch {
                                    status: Some(TransferStatus::Failed),
                                    error: Some(Some(error)),
                                    ..Default::default()
                                },
                            )
                        })
                        .await;
                    self.notify_transfers();
                }
                QueueEvent::Cancelled { id } => {
                    let _ = self
                        .db
                        .run(move |db| {
                            db.update_transfer(
                                id,
                                &TransferPatch {
                                    status: Some(TransferStatus::Cancelled),
                                    ..Default::default()
                                },
                            )
                        })
                        .await;
                    self.notify_transfers();
                }
                QueueEvent::Progress { .. } | QueueEvent::Started { .. } => {}
                _ => {}
            }
        }
    }

    /// Rename the finished file into the canonical Jellyfin name, move its
    /// subtitle sidecars, optionally fetch a subtitle, and mark the row done.
    pub async fn finalize_transfer(&self, transfer_id: i64, bytes: u64) -> Result<()> {
        let row = self
            .db
            .run(move |db| db.get_transfer(transfer_id))
            .await?
            .ok_or_else(|| AppError::NotFound(format!("transferencia {transfer_id}")))?;

        let (Some(root), Some(folder), Some(file_name)) = (
            row.dest_root.clone(),
            row.dest_folder.clone(),
            row.file_name.clone(),
        ) else {
            return Err(AppError::Validation(
                "la transferencia no tiene destino calculado".to_string(),
            ));
        };

        let dest_dir = PathBuf::from(&root).join(&folder);
        let source = dest_dir.join(&file_name);
        let kind = MediaKind::from_type_str(&row.kind);
        let extension = Path::new(&file_name)
            .extension()
            .map(|e| e.to_string_lossy().to_string())
            .unwrap_or_else(|| "mkv".to_string());

        // Metadata only makes sense for media: an ISO or an archive is renamed
        // from its own release name, never through TMDB.
        let meta = if is_media_file(&file_name) {
            let parsed = layout::parse_release_name(&row.name);
            self.tmdb.resolve(&parsed.title, kind).await.ok().flatten()
        } else {
            None
        };
        let (new_name, _label) =
            layout::rename_template(&row.name, kind, meta.as_ref(), &extension);
        let target = dest_dir.join(&new_name);

        if source != target && tokio::fs::try_exists(&source).await.unwrap_or(false) {
            if tokio::fs::try_exists(&target).await.unwrap_or(false) {
                // Collision: the canonical name already exists, so the fresh
                // duplicate is discarded and its sidecars cleaned up.
                let _ = tokio::fs::remove_file(&source).await;
            } else {
                tokio::fs::rename(&source, &target).await?;
            }
            let _ = crate::subtitles::move_sidecars(&source, &target);
        }

        // Best-effort subtitles (never fails the transfer).
        let settings = self.settings().await;
        if settings.subtitles_enabled {
            let _ = self
                .fetch_subtitle(&row, &target, &settings.subtitle_languages)
                .await;
        }

        let final_name = if target.exists() { new_name } else { file_name };
        let _ = self
            .db
            .run(move |db| {
                db.update_transfer(
                    transfer_id,
                    &TransferPatch {
                        status: Some(TransferStatus::Done),
                        bytes_done: Some(bytes),
                        error: Some(None),
                        file_name: Some(final_name),
                        ..Default::default()
                    },
                )
            })
            .await;
        self.notify_transfers();
        Ok(())
    }

    /// Resolve the IMDb id through TMDB and store one subtitle next to the video.
    async fn fetch_subtitle(&self, row: &Transfer, video: &Path, language: &str) -> Result<()> {
        let parsed = layout::parse_release_name(&row.name);
        let kind = MediaKind::from_type_str(&row.kind);
        let Some(imdb_id) = self.tmdb.imdb_id(&parsed.title, kind).await? else {
            return Ok(());
        };
        let is_series = kind == MediaKind::Series;
        self.subtitles
            .fetch_for(
                &imdb_id,
                is_series,
                row.season,
                row.episode,
                video,
                language,
            )
            .await?;
        Ok(())
    }

    /// Search Comet + Torrentio. `kind` is `movie`/`series` (TMDB is asked when
    /// it is `None`), and series searches may pin a season/episode.
    pub async fn search_sources(
        &self,
        query: &str,
        kind: Option<&str>,
        season: Option<u32>,
        episode: Option<u32>,
    ) -> Result<Vec<SearchResult>> {
        let key = self
            .secret(secrets::KEY_TMDB)?
            .filter(|k| !k.trim().is_empty())
            .ok_or_else(|| {
                AppError::Config("configura la clave de TMDB en Ajustes para buscar".to_string())
            })?;
        let media = kind.map(layout::MediaKind::from_type_str);
        crate::sources::search_by_title(
            self.http(),
            &key,
            &crate::debrid::BaseUrls::default().tmdb_api,
            query,
            media,
            season,
            episode,
        )
        .await
    }

    /// Which episodes of `season` are already on disk or already queued.
    pub async fn downloaded_episodes(
        &self,
        show_title: &str,
        season: u32,
        series_root: &str,
    ) -> Result<EpisodeScan> {
        let tokens = layout::title_tokens(show_title);
        let root = PathBuf::from(series_root);
        let season_for_scan = season;
        let tokens_for_scan = tokens.clone();

        let on_disk = tokio::task::spawn_blocking(move || {
            scan_episodes_on_disk(&root, &tokens_for_scan, season_for_scan)
        })
        .await
        .map_err(|e| AppError::Validation(format!("escaneo abortado: {e}")))??;

        let queued_rows = self
            .db
            .run(|db| db.list_transfers())
            .await?
            .into_iter()
            .filter(|t| {
                t.season == Some(season)
                    && layout::title_tokens(&t.name)
                        .iter()
                        .any(|token| tokens.contains(token))
                    && matches!(
                        t.status,
                        TransferStatus::Queued
                            | TransferStatus::Downloading
                            | TransferStatus::Pending
                    )
            })
            .filter_map(|t| t.episode)
            .collect::<Vec<u32>>();

        let mut episodes = on_disk;
        episodes.sort_unstable();
        episodes.dedup();
        let mut queued = queued_rows;
        queued.sort_unstable();
        queued.dedup();
        Ok(EpisodeScan { episodes, queued })
    }

    /// Remember the resolved files for a season (session only, cleared on exit).
    pub async fn remember_season(&self, series_id: &str, season: u32, episodes: Vec<u32>) {
        let key = resolution_key(series_id, season);
        self.season_cache.lock().await.insert(key, episodes);
    }

    /// Read back a season resolution from the session cache.
    pub async fn cached_season(&self, series_id: &str, season: u32) -> Option<Vec<u32>> {
        let key = resolution_key(series_id, season);
        self.season_cache.lock().await.get(&key)
    }

    /// Cancel a transfer (queue + provider side best-effort).
    pub async fn cancel(&self, transfer_id: i64) -> Result<()> {
        self.queue.cancel(transfer_id)?;
        let provider = self.provider();
        let provider_kind = provider.provider();
        let row = self.db.run(move |db| db.get_transfer(transfer_id)).await?;
        if let Some(row) = row
            && let Some(torrent_id) = row.torrent_id.clone()
            && let Ok(token) = self.require_token(provider_kind)
        {
            let _ = provider
                .as_provider()
                .delete_torrent(&torrent_id, &token)
                .await;
        }
        let _ = self
            .db
            .run(move |db| {
                db.update_transfer(
                    transfer_id,
                    &TransferPatch {
                        status: Some(TransferStatus::Cancelled),
                        ..Default::default()
                    },
                )
            })
            .await;
        self.notify_transfers();
        Ok(())
    }

    /// Retry a failed transfer.
    pub async fn retry(&self, transfer_id: i64) -> Result<()> {
        // The queue may no longer hold a job (after a cancel or an app restart),
        // in which case `queue.retry` is a no-op — so reset the row and re-drive
        // it through the provider poll, which re-enqueues the download.
        self.queue.retry(transfer_id)?;
        let _ = self
            .db
            .run(move |db| {
                db.update_transfer(
                    transfer_id,
                    &TransferPatch {
                        status: Some(TransferStatus::Queued),
                        error: Some(None),
                        ..Default::default()
                    },
                )
            })
            .await;
        self.notify_transfers();

        if let Err(error) = self.refresh().await {
            tracing::debug!(%error, transfer = transfer_id, "retry refresh failed");
        }
        Ok(())
    }

    /// Remove a finished/cancelled transfer from the list.
    pub async fn remove(&self, transfer_id: i64) -> Result<()> {
        self.queue.cancel(transfer_id)?;
        let _ = self
            .db
            .run(move |db| db.delete_transfer(transfer_id))
            .await?;
        self.notify_transfers();
        Ok(())
    }

    pub async fn clear_completed(&self) -> Result<usize> {
        let removed = self.db.run(|db| db.clear_completed()).await?;
        self.notify_transfers();
        Ok(removed)
    }

    pub async fn transfers(&self) -> Result<Vec<Transfer>> {
        self.db.run(|db| db.list_transfers()).await
    }

    pub fn http(&self) -> &reqwest::Client {
        &self.http
    }
}

/// Pick which resolved file belongs to this transfer.
///
/// When the transfer knows its episode, match the episode marker in the file
/// name; otherwise take the largest file (the original preferred the biggest
/// video in a pack).
pub fn choose_file<'a>(
    downloads: &'a [crate::debrid::DownloadFile],
    row: &Transfer,
) -> Option<&'a crate::debrid::DownloadFile> {
    if downloads.is_empty() {
        return None;
    }
    if let (Some(season), Some(episode)) = (row.season, row.episode) {
        let needle = format!("s{season:02}e{episode:02}");
        if let Some(found) = downloads.iter().find(|file| {
            let name = file
                .file_name
                .to_ascii_lowercase()
                .replace(['.', '_', '-'], "");
            name.contains(&needle)
                || name.contains(&format!("s{season}e{episode}"))
                || name.contains(&format!("t{season}e{episode}"))
        }) {
            return Some(found);
        }
    }
    downloads.iter().max_by_key(|file| file.size)
}

/// True when the file is something a media library understands (and TMDB can
/// describe). ISOs, archives and software are not.
fn is_media_file(name: &str) -> bool {
    let extension = Path::new(name)
        .extension()
        .map(|value| value.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    matches!(
        extension.as_str(),
        "mkv" | "mp4" | "avi" | "m4v" | "mov" | "wmv" | "webm" | "mpg" | "mpeg" | "ts" | "flv"
    )
}

/// Strip directory components and illegal characters from a provider file name.
fn sanitize_file_name(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or(raw);
    if base.trim().is_empty() {
        "archivo".to_string()
    } else {
        base.to_string()
    }
}

/// Recursively scan a series root for `SxxExx` files belonging to `tokens`.
///
/// Ported from `main.ts#get-downloaded-episodes`: depth ≤ 6, any ancestor folder
/// must contain a show token, and the file name must match the season marker.
pub fn scan_episodes_on_disk(root: &Path, tokens: &[String], season: u32) -> Result<Vec<u32>> {
    if !root.exists() {
        return Ok(Vec::new());
    }
    let pattern = format!(r"(?i)S0?{season}E0?(\d{{1,3}})");
    let regex = regex::Regex::new(&pattern)
        .map_err(|e| AppError::Validation(format!("patrón de episodios inválido: {e}")))?;

    let mut episodes = Vec::new();
    let walker = walkdir::WalkDir::new(root)
        .max_depth(6)
        .follow_links(false)
        .into_iter()
        .filter_map(|entry| entry.ok());

    for entry in walker {
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        if !layout::is_video_file(&path.to_string_lossy()) {
            continue;
        }

        // Eligible only when some path component carries a show token.
        let folded_path = layout::fold_accents(&path.to_string_lossy()).to_lowercase();
        if !tokens.iter().any(|token| folded_path.contains(token)) {
            continue;
        }

        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        if let Some(captures) = regex.captures(&name)
            && let Some(number) = captures.get(1)
            && let Ok(episode) = number.as_str().parse::<u32>()
        {
            episodes.push(episode);
        }
    }

    episodes.sort_unstable();
    episodes.dedup();
    Ok(episodes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Provider;
    use crate::debrid::DownloadFile;

    #[test]
    fn provider_name_replaces_the_placeholder_only() {
        assert_eq!(
            AppService::provider_name_override(AppService::PENDING_NAME, "Show.S01E01.1080p"),
            Some("Show.S01E01.1080p".to_string())
        );
        assert_eq!(
            AppService::provider_name_override("", "Show.S01E01.1080p"),
            Some("Show.S01E01.1080p".to_string())
        );
        // A real name is never overwritten by a later provider report.
        assert_eq!(
            AppService::provider_name_override("Real.Name.1080p", "Other.Name.720p"),
            None
        );
        // Nothing to resolve against.
        assert_eq!(
            AppService::provider_name_override(AppService::PENDING_NAME, "  "),
            None
        );
    }
    fn transfer(season: Option<u32>, episode: Option<u32>) -> Transfer {
        Transfer {
            id: 1,
            provider: Provider::Torbox,
            info_hash: "abc".into(),
            torrent_id: Some("1".into()),
            name: "Show.S02.1080p".into(),
            kind: "series".into(),
            season,
            episode,
            status: TransferStatus::Queued,
            bytes_total: 0,
            bytes_done: 0,
            error: None,
            dest_root: None,
            dest_folder: None,
            file_name: None,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }

    fn file(name: &str, size: u64) -> DownloadFile {
        DownloadFile {
            url: "https://dl.torbox.app/x".into(),
            file_name: name.into(),
            size,
            file_id: None,
        }
    }

    #[test]
    fn choose_file_prefers_the_requested_episode() {
        let downloads = vec![file("Show.S02E01.mkv", 900), file("Show.S02E02.mkv", 800)];
        let chosen = choose_file(&downloads, &transfer(Some(2), Some(2))).unwrap();
        assert_eq!(chosen.file_name, "Show.S02E02.mkv");
    }

    #[test]
    fn choose_file_handles_dotted_and_dashed_episode_names() {
        let downloads = vec![file("Show.S02.E03.mkv", 10), file("Show.S02E04.mkv", 20)];
        assert_eq!(
            choose_file(&downloads, &transfer(Some(2), Some(3)))
                .unwrap()
                .file_name,
            "Show.S02.E03.mkv"
        );
        let download_style = vec![file("Show.T2E5.mkv", 1)];
        assert_eq!(
            choose_file(&download_style, &transfer(Some(2), Some(5)))
                .unwrap()
                .file_name,
            "Show.T2E5.mkv"
        );
    }

    #[test]
    fn choose_file_falls_back_to_largest() {
        let downloads = vec![file("a.mkv", 10), file("b.mkv", 99)];
        assert_eq!(
            choose_file(&downloads, &transfer(None, None))
                .unwrap()
                .file_name,
            "b.mkv"
        );
        assert!(choose_file(&[], &transfer(None, None)).is_none());
    }

    #[test]
    fn sanitize_file_name_strips_directories() {
        assert_eq!(
            sanitize_file_name("Show/Season 2/Show.S02E01.mkv"),
            "Show.S02E01.mkv"
        );
        assert_eq!(sanitize_file_name("  "), "archivo");
    }

    #[test]
    fn disk_scan_finds_episodes_scoped_by_show_tokens() {
        let dir = tempfile::tempdir().unwrap();
        let show = dir
            .path()
            .join("La casa del dragón (2022)")
            .join("Season 03");
        std::fs::create_dir_all(&show).unwrap();
        std::fs::write(show.join("House.of.the.Dragon.S03E01.mkv"), b"x").unwrap();
        std::fs::write(show.join("House.of.the.Dragon.S03E05.mkv"), b"x").unwrap();
        std::fs::write(show.join("readme.txt"), b"x").unwrap();

        // Another show with the same episode numbers must not count.
        let other = dir.path().join("Lanterns (2026)").join("Season 01");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("Lanterns.S01E01.mkv"), b"x").unwrap();

        let tokens = layout::title_tokens("La casa del dragón");
        let episodes = scan_episodes_on_disk(dir.path(), &tokens, 3).unwrap();
        assert_eq!(episodes, vec![1, 5], "only this show's S03 files");

        let lanterns =
            scan_episodes_on_disk(dir.path(), &layout::title_tokens("Lanterns"), 1).unwrap();
        assert_eq!(lanterns, vec![1]);
    }

    #[test]
    fn disk_scan_of_missing_root_is_empty() {
        let episodes = scan_episodes_on_disk(Path::new(r"Z:\nope"), &["x".to_string()], 1).unwrap();
        assert!(episodes.is_empty());
    }
}
