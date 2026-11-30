//! SQLite persistence (rusqlite, bundled SQLite — no system dependency).
//!
//! Standards applied (database-design, database-migration, data-api-observability):
//! * WAL + `busy_timeout` + `foreign_keys` on every connection;
//! * forward-only migrations driven by `PRAGMA user_version`, applied atomically;
//! * **secrets are NOT stored here** — see [`crate::secrets`];
//! * the connection is `!Sync`, so async callers go through [`DbHandle`], which
//!   runs every statement inside `spawn_blocking` (never blocking the runtime).

use std::path::Path;
use std::sync::{Arc, Mutex};

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::error::{AppError, Result};

/// Newest schema version understood by this build.
pub const SCHEMA_VERSION: i64 = 1;

/// Columns the Rust schema needs on `settings`, with the DDL used to add them to
/// a legacy database created by the Electron build.
const SETTINGS_COLUMNS: &[(&str, &str)] = &[
    (
        "destination_folder",
        "destination_folder TEXT NOT NULL DEFAULT ''",
    ),
    ("movies_folder", "movies_folder TEXT NOT NULL DEFAULT ''"),
    ("series_folder", "series_folder TEXT NOT NULL DEFAULT ''"),
    (
        "auto_remove_completed",
        "auto_remove_completed INTEGER NOT NULL DEFAULT 0",
    ),
    (
        "max_concurrent_downloads",
        "max_concurrent_downloads INTEGER NOT NULL DEFAULT 3",
    ),
    (
        "subtitles_enabled",
        "subtitles_enabled INTEGER NOT NULL DEFAULT 1",
    ),
    (
        "subtitle_languages",
        "subtitle_languages TEXT NOT NULL DEFAULT 'es'",
    ),
    ("provider", "provider TEXT NOT NULL DEFAULT 'torbox'"),
    (
        "allow_any_file",
        "allow_any_file INTEGER NOT NULL DEFAULT 0",
    ),
    ("theme_dark", "theme_dark INTEGER NOT NULL DEFAULT 1"),
    ("updated_at", "updated_at TEXT NOT NULL DEFAULT ''"),
];

/// Columns added to `transfers` after the first release. Applied idempotently on
/// every open, exactly like [`SETTINGS_COLUMNS`], so an existing database gains
/// them without a `user_version` bump.
const TRANSFER_COLUMNS: &[(&str, &str)] = &[(
    "provider_state",
    // The provider's own wording ("stalled (no seeds)", "checking", …). Without
    // it the UI cannot explain why a transfer is not moving.
    "provider_state TEXT",
)];

/// True when `table` exists.
fn table_exists(conn: &Connection, table: &str) -> rusqlite::Result<bool> {
    let mut stmt =
        conn.prepare("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1")?;
    stmt.exists(params![table])
}

/// True when `table.column` exists (used to upgrade legacy databases).
fn column_exists(conn: &Connection, table: &str, column: &str) -> rusqlite::Result<bool> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let name: String = row.get(1)?;
        if name.eq_ignore_ascii_case(column) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Which debrid service a transfer belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    #[default]
    Torbox,
    Realdebrid,
}

impl Provider {
    pub fn as_str(self) -> &'static str {
        match self {
            Provider::Torbox => "torbox",
            Provider::Realdebrid => "realdebrid",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value.to_ascii_lowercase().as_str() {
            "realdebrid" | "real-debrid" | "rd" => Provider::Realdebrid,
            _ => Provider::Torbox,
        }
    }

    /// Human label for the UI.
    pub fn label(self) -> &'static str {
        match self {
            Provider::Torbox => "TorBox",
            Provider::Realdebrid => "Real-Debrid",
        }
    }
}

/// Local download lifecycle (the remote debrid state is tracked separately in
/// `remote_state` when needed).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum TransferStatus {
    /// Waiting for a free download slot.
    #[default]
    Queued,
    /// Actively downloading from the debrid CDN.
    Downloading,
    /// A previous attempt failed; a retry may resume from the partial file.
    Failed,
    /// Downloaded, verified and renamed into the library.
    Done,
    /// User cancelled.
    Cancelled,
    /// Added to the debrid service but no file could be selected yet.
    Pending,
}

impl TransferStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            TransferStatus::Queued => "queued",
            TransferStatus::Downloading => "downloading",
            TransferStatus::Failed => "failed",
            TransferStatus::Done => "done",
            TransferStatus::Cancelled => "cancelled",
            TransferStatus::Pending => "pending",
        }
    }

    pub fn parse(value: &str) -> Self {
        match value {
            "downloading" => TransferStatus::Downloading,
            "failed" => TransferStatus::Failed,
            "done" => TransferStatus::Done,
            "cancelled" => TransferStatus::Cancelled,
            "pending" => TransferStatus::Pending,
            _ => TransferStatus::Queued,
        }
    }

    /// States that occupy a download slot.
    pub fn is_active(self) -> bool {
        matches!(self, TransferStatus::Downloading)
    }

    /// States that a re-run must treat as "already handled".
    pub fn is_terminal_success(self) -> bool {
        matches!(self, TransferStatus::Done)
    }
}

/// One tracked transfer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transfer {
    pub id: i64,
    pub provider: Provider,
    pub info_hash: String,
    pub torrent_id: Option<String>,
    pub name: String,
    /// `movie` | `series` | `""`
    pub kind: String,
    pub season: Option<u32>,
    pub episode: Option<u32>,
    pub status: TransferStatus,
    pub bytes_total: u64,
    pub bytes_done: u64,
    pub error: Option<String>,
    pub dest_root: Option<String>,
    pub dest_folder: Option<String>,
    pub file_name: Option<String>,
    /// The provider's own state wording, e.g. `stalled (no seeds)`.
    pub provider_state: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

/// Fields required to insert a transfer.
#[derive(Debug, Clone)]
pub struct NewTransfer {
    pub provider: Provider,
    pub info_hash: String,
    pub torrent_id: Option<String>,
    pub name: String,
    pub kind: String,
    pub season: Option<u32>,
    pub episode: Option<u32>,
    pub status: TransferStatus,
    pub bytes_total: u64,
    pub dest_root: Option<String>,
    pub dest_folder: Option<String>,
    pub file_name: Option<String>,
}

/// Partial update; `None` means "leave unchanged".
#[derive(Debug, Default, Clone)]
pub struct TransferPatch {
    /// Provider-resolved display name (the placeholder is replaced once the
    /// provider reports the real torrent name).
    pub name: Option<String>,
    pub status: Option<TransferStatus>,
    pub bytes_total: Option<u64>,
    pub bytes_done: Option<u64>,
    pub error: Option<Option<String>>,
    pub dest_root: Option<String>,
    pub dest_folder: Option<String>,
    pub file_name: Option<String>,
    pub torrent_id: Option<String>,
    pub season: Option<u32>,
    pub episode: Option<u32>,
    /// Provider state wording; `Some(None)` clears it.
    pub provider_state: Option<Option<String>>,
}

/// Non-secret configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    pub destination_folder: String,
    pub movies_folder: String,
    pub series_folder: String,
    pub auto_remove_completed: bool,
    /// 1..=8; default 3 (the original app's three-slot rule).
    pub max_concurrent_downloads: u32,
    pub subtitles_enabled: bool,
    /// Comma-separated ISO 639-1 codes, first one preferred.
    pub subtitle_languages: String,
    pub provider: Provider,
    pub theme_dark: bool,
    /// Also download torrents that contain no video (Ubuntu ISOs, software,
    /// books). Off by default: this is a media downloader.
    pub allow_any_file: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            destination_folder: String::new(),
            movies_folder: String::new(),
            series_folder: String::new(),
            auto_remove_completed: false,
            max_concurrent_downloads: 3,
            subtitles_enabled: true,
            subtitle_languages: "es".to_string(),
            provider: Provider::Torbox,
            theme_dark: true,
            allow_any_file: false,
        }
    }
}

impl Settings {
    /// Roots for the layout engine.
    pub fn roots(&self) -> crate::layout::LibraryRoots {
        crate::layout::LibraryRoots {
            destination_folder: self.destination_folder.clone(),
            movies_folder: self.movies_folder.clone(),
            series_folder: self.series_folder.clone(),
        }
    }

    /// Clamp user input into a valid slot count.
    pub fn effective_slots(&self) -> usize {
        self.max_concurrent_downloads.clamp(1, 8) as usize
    }

    /// Library roots with a working default filled in.
    ///
    /// An unconfigured install must still download: a specific folder falls back
    /// to the generic one, and the generic one falls back to
    /// [`crate::paths::default_library_root`]. Without this, every transfer was
    /// created and then failed at "no destination configured".
    pub fn effective_roots(&self) -> crate::layout::LibraryRoots {
        let default = crate::paths::default_library_root()
            .to_string_lossy()
            .to_string();
        let pick = |specific: &str, generic: &str| -> String {
            for candidate in [specific, generic] {
                let value = candidate.trim();
                if !value.is_empty() {
                    return value.to_string();
                }
            }
            default.clone()
        };
        crate::layout::LibraryRoots {
            series_folder: pick(&self.series_folder, &self.destination_folder),
            movies_folder: pick(&self.movies_folder, &self.destination_folder),
            destination_folder: pick(&self.destination_folder, ""),
        }
    }
}

/// Owned SQLite handle.
pub struct Db {
    conn: Connection,
}

impl Db {
    /// Open (or create) the database and run migrations.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        Self::prepare(conn)
    }

    /// In-memory database for tests.
    pub fn open_in_memory() -> Result<Self> {
        Self::prepare(Connection::open_in_memory()?)
    }

    fn prepare(conn: Connection) -> Result<Self> {
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA busy_timeout = 5000;
             PRAGMA foreign_keys = ON;
             PRAGMA synchronous = NORMAL;",
        )?;
        let mut db = Self { conn };
        db.migrate()?;
        Ok(db)
    }

    /// Forward-only migrations. Each step bumps `user_version` in the same
    /// transaction, so a crash mid-migration leaves the DB at the old version.
    ///
    /// A database created by the Electron build has a `settings` table with the
    /// same name but fewer columns; those columns are added in place so the
    /// user's folders survive the upgrade.
    fn migrate(&mut self) -> Result<()> {
        let current: i64 = self
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))?;

        if current < 1 {
            // Unknown/legacy columns on an existing `settings` table are left in
            // place: this build never reads or writes them, and dropping one would
            // be a destructive migration. New databases create only the columns
            // listed in `SETTINGS_COLUMNS`.
            let tx = self.conn.transaction()?;
            tx.execute_batch(
                r#"
                CREATE TABLE IF NOT EXISTS settings (
                    id INTEGER PRIMARY KEY CHECK (id = 1),
                    destination_folder TEXT NOT NULL DEFAULT '',
                    movies_folder TEXT NOT NULL DEFAULT '',
                    series_folder TEXT NOT NULL DEFAULT '',
                    auto_remove_completed INTEGER NOT NULL DEFAULT 0,
                    max_concurrent_downloads INTEGER NOT NULL DEFAULT 3,
                    subtitles_enabled INTEGER NOT NULL DEFAULT 1,
                    subtitle_languages TEXT NOT NULL DEFAULT 'es',
                    provider TEXT NOT NULL DEFAULT 'torbox',
                    theme_dark INTEGER NOT NULL DEFAULT 1,
                    updated_at TEXT NOT NULL DEFAULT (datetime('now'))
                );

                INSERT OR IGNORE INTO settings (id) VALUES (1);

                CREATE TABLE IF NOT EXISTS transfers (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    provider TEXT NOT NULL DEFAULT 'torbox',
                    info_hash TEXT NOT NULL,
                    torrent_id TEXT,
                    name TEXT NOT NULL,
                    kind TEXT NOT NULL DEFAULT '',
                    season INTEGER,
                    episode INTEGER,
                    status TEXT NOT NULL DEFAULT 'queued',
                    bytes_total INTEGER NOT NULL DEFAULT 0,
                    bytes_done INTEGER NOT NULL DEFAULT 0,
                    error TEXT,
                    dest_root TEXT,
                    dest_folder TEXT,
                    file_name TEXT,
                    provider_state TEXT,
                    created_at TEXT NOT NULL DEFAULT (datetime('now')),
                    updated_at TEXT NOT NULL DEFAULT (datetime('now')),
                    UNIQUE (provider, info_hash)
                );

                CREATE INDEX IF NOT EXISTS idx_transfers_status ON transfers (status);
                CREATE INDEX IF NOT EXISTS idx_transfers_episode
                    ON transfers (name, season, episode);
                "#,
            )?;

            // Upgrade a legacy (Electron-era) settings table in place.
            for (column, ddl) in SETTINGS_COLUMNS {
                if !column_exists(&tx, "settings", column)? {
                    tx.execute_batch(&format!("ALTER TABLE settings ADD COLUMN {ddl}"))?;
                }
            }

            tx.pragma_update(None, "user_version", 1)?;
            tx.commit()?;
        }

        if current > SCHEMA_VERSION {
            return Err(AppError::Config(format!(
                "la base de datos es más nueva que esta versión de la app (schema {current} > {SCHEMA_VERSION}); actualiza la app"
            )));
        }

        // Columns added to `SETTINGS_COLUMNS` must also reach databases created
        // by an earlier build, otherwise every new setting breaks an existing
        // install ("no such column"). The loop is idempotent.
        let tx = self.conn.transaction()?;
        for (column, ddl) in SETTINGS_COLUMNS {
            if !column_exists(&tx, "settings", column)? {
                tx.execute_batch(&format!("ALTER TABLE settings ADD COLUMN {ddl}"))?;
            }
        }
        for (column, ddl) in TRANSFER_COLUMNS {
            // A database left at `user_version = 1` by an early build may not have
            // the table at all; `ALTER TABLE` would fail and lock the app out.
            if table_exists(&tx, "transfers")? && !column_exists(&tx, "transfers", column)? {
                tx.execute_batch(&format!("ALTER TABLE transfers ADD COLUMN {ddl}"))?;
            }
        }
        tx.commit()?;

        Ok(())
    }

    /// Current schema version (used by tests and the About dialog).
    pub fn schema_version(&self) -> Result<i64> {
        Ok(self
            .conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))?)
    }

    // ---- settings ---------------------------------------------------------

    pub fn load_settings(&self) -> Result<Settings> {
        let mut stmt = self.conn.prepare(
            "SELECT destination_folder, movies_folder, series_folder,
                    auto_remove_completed, max_concurrent_downloads, subtitles_enabled,
                    subtitle_languages, provider, theme_dark, allow_any_file
             FROM settings WHERE id = 1",
        )?;
        let settings = stmt
            .query_row([], |row| {
                Ok(Settings {
                    destination_folder: row.get(0)?,
                    movies_folder: row.get(1)?,
                    series_folder: row.get(2)?,
                    auto_remove_completed: row.get::<_, i64>(3)? != 0,
                    max_concurrent_downloads: row.get::<_, i64>(4)?.clamp(1, 8) as u32,
                    subtitles_enabled: row.get::<_, i64>(5)? != 0,
                    subtitle_languages: row.get(6)?,
                    provider: Provider::parse(&row.get::<_, String>(7)?),
                    theme_dark: row.get::<_, i64>(8)? != 0,
                    allow_any_file: row.get::<_, i64>(9)? != 0,
                })
            })
            .optional()?;
        Ok(settings.unwrap_or_default())
    }

    pub fn save_settings(&self, settings: &Settings) -> Result<()> {
        self.conn.execute(
            "INSERT INTO settings (
                id, destination_folder, movies_folder, series_folder,
                auto_remove_completed, max_concurrent_downloads, subtitles_enabled,
                subtitle_languages, provider, theme_dark, allow_any_file, updated_at
             ) VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, datetime('now'))
             ON CONFLICT(id) DO UPDATE SET
                destination_folder = excluded.destination_folder,
                movies_folder = excluded.movies_folder,
                series_folder = excluded.series_folder,
                auto_remove_completed = excluded.auto_remove_completed,
                max_concurrent_downloads = excluded.max_concurrent_downloads,
                subtitles_enabled = excluded.subtitles_enabled,
                subtitle_languages = excluded.subtitle_languages,
                provider = excluded.provider,
                theme_dark = excluded.theme_dark,
                allow_any_file = excluded.allow_any_file,
                updated_at = datetime('now')",
            params![
                settings.destination_folder,
                settings.movies_folder,
                settings.series_folder,
                i64::from(settings.auto_remove_completed),
                settings.max_concurrent_downloads as i64,
                i64::from(settings.subtitles_enabled),
                settings.subtitle_languages,
                settings.provider.as_str(),
                i64::from(settings.theme_dark),
                i64::from(settings.allow_any_file),
            ],
        )?;
        Ok(())
    }

    // ---- transfers --------------------------------------------------------

    /// Insert a transfer, returning the row id. Re-adding the same
    /// (provider, info_hash) updates the mutable fields instead of duplicating
    /// — this is what makes a re-run idempotent.
    ///
    /// A placeholder name (`Pendiente…`) or an empty `kind` never overwrites a
    /// value already resolved from the provider: re-adding a tracked torrent used
    /// to blank its real name back to the placeholder.
    pub fn upsert_transfer(&self, new: &NewTransfer) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO transfers (
                provider, info_hash, torrent_id, name, kind, season, episode,
                status, bytes_total, dest_root, dest_folder, file_name
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
             ON CONFLICT(provider, info_hash) DO UPDATE SET
                torrent_id = COALESCE(excluded.torrent_id, transfers.torrent_id),
                name = CASE
                    WHEN excluded.name IS NULL OR excluded.name = '' THEN transfers.name
                    WHEN excluded.name IN ('Pendiente…', 'Pendiente...')
                         AND transfers.name NOT IN ('', 'Pendiente…', 'Pendiente...')
                    THEN transfers.name
                    ELSE excluded.name END,
                kind = CASE WHEN excluded.kind = '' THEN transfers.kind ELSE excluded.kind END,
                -- An explicit re-add re-arms a row that failed or was cancelled;
                -- an active/queued/done row is never disturbed. Without this a
                -- cancelled transfer could be added back and stay cancelled.
                status = CASE
                    WHEN transfers.status IN ('failed', 'cancelled') THEN excluded.status
                    ELSE transfers.status END,
                error = CASE
                    WHEN transfers.status IN ('failed', 'cancelled') THEN NULL
                    ELSE transfers.error END,
                season = COALESCE(excluded.season, transfers.season),
                episode = COALESCE(excluded.episode, transfers.episode),
                bytes_total = CASE WHEN excluded.bytes_total > 0
                                   THEN excluded.bytes_total ELSE transfers.bytes_total END,
                dest_root = COALESCE(excluded.dest_root, transfers.dest_root),
                dest_folder = COALESCE(excluded.dest_folder, transfers.dest_folder),
                file_name = COALESCE(excluded.file_name, transfers.file_name),
                updated_at = datetime('now')",
            params![
                new.provider.as_str(),
                new.info_hash,
                new.torrent_id,
                new.name,
                new.kind,
                new.season,
                new.episode,
                new.status.as_str(),
                new.bytes_total as i64,
                new.dest_root,
                new.dest_folder,
                new.file_name,
            ],
        )?;

        let id: i64 = self.conn.query_row(
            "SELECT id FROM transfers WHERE provider = ?1 AND info_hash = ?2",
            params![new.provider.as_str(), new.info_hash],
            |row| row.get(0),
        )?;
        Ok(id)
    }

    /// Insert-or-update and return the stored row, so callers never report a name
    /// the database did not actually keep.
    pub fn upsert_transfer_row(&self, new: &NewTransfer) -> Result<Transfer> {
        let id = self.upsert_transfer(new)?;
        self.get_transfer(id)?
            .ok_or_else(|| AppError::NotFound(format!("transferencia {id}")))
    }

    pub fn get_transfer(&self, id: i64) -> Result<Option<Transfer>> {
        let mut stmt = self
            .conn
            .prepare(&format!("{TRANSFER_SELECT} WHERE id = ?1"))?;
        let row = stmt.query_row(params![id], map_transfer).optional()?;
        row.transpose()
    }

    pub fn find_transfer_by_hash(
        &self,
        provider: Provider,
        info_hash: &str,
    ) -> Result<Option<Transfer>> {
        let mut stmt = self.conn.prepare(&format!(
            "{TRANSFER_SELECT} WHERE provider = ?1 AND info_hash = ?2"
        ))?;
        let row = stmt
            .query_row(params![provider.as_str(), info_hash], map_transfer)
            .optional()?;
        row.transpose()
    }

    /// Look a transfer up by the provider's own torrent id (Real-Debrid adds
    /// often return no info hash, so this is the only reliable key there).
    pub fn find_transfer_by_torrent_id(
        &self,
        provider: Provider,
        torrent_id: &str,
    ) -> Result<Option<Transfer>> {
        let mut stmt = self.conn.prepare(&format!(
            "{TRANSFER_SELECT} WHERE provider = ?1 AND torrent_id = ?2"
        ))?;
        let row = stmt
            .query_row(params![provider.as_str(), torrent_id], map_transfer)
            .optional()?;
        row.transpose()
    }

    /// All transfers for one provider, newest first.
    pub fn transfers_for_provider(&self, provider: Provider) -> Result<Vec<Transfer>> {
        let mut stmt = self
            .conn
            .prepare(&format!("{TRANSFER_SELECT} WHERE provider = ?1"))?;
        let rows = stmt.query_map(params![provider.as_str()], map_transfer)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }

    pub fn list_transfers(&self) -> Result<Vec<Transfer>> {
        let mut stmt = self.conn.prepare(&format!(
            "{TRANSFER_SELECT} ORDER BY created_at DESC, id DESC"
        ))?;
        let rows = stmt.query_map([], map_transfer)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }

    pub fn transfers_with_status(&self, status: TransferStatus) -> Result<Vec<Transfer>> {
        let mut stmt = self
            .conn
            .prepare(&format!("{TRANSFER_SELECT} WHERE status = ?1"))?;
        let rows = stmt.query_map(params![status.as_str()], map_transfer)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row??);
        }
        Ok(out)
    }

    /// Apply a partial update. Returns `true` when a row changed.
    pub fn update_transfer(&self, id: i64, patch: &TransferPatch) -> Result<bool> {
        let mut sets: Vec<&str> = Vec::new();
        let mut values: Vec<Box<dyn rusqlite::ToSql>> = Vec::new();

        macro_rules! set {
            ($field:expr, $col:expr, $val:expr) => {
                if $field.is_some() {
                    values.push(Box::new($val));
                    sets.push(concat!($col, " = ?"));
                }
            };
        }

        if let Some(status) = patch.status {
            values.push(Box::new(status.as_str().to_string()));
            sets.push("status = ?");
        }
        set!(patch.name, "name", patch.name.clone());
        set!(
            patch.bytes_total,
            "bytes_total",
            patch.bytes_total.map(|v| v as i64)
        );
        set!(
            patch.bytes_done,
            "bytes_done",
            patch.bytes_done.map(|v| v as i64)
        );
        if let Some(error) = &patch.error {
            values.push(Box::new(error.clone()));
            sets.push("error = ?");
        }
        set!(patch.dest_root, "dest_root", patch.dest_root.clone());
        set!(patch.dest_folder, "dest_folder", patch.dest_folder.clone());
        set!(patch.file_name, "file_name", patch.file_name.clone());
        set!(patch.torrent_id, "torrent_id", patch.torrent_id.clone());
        set!(patch.season, "season", patch.season.map(|v| v as i64));
        set!(patch.episode, "episode", patch.episode.map(|v| v as i64));
        if let Some(state) = &patch.provider_state {
            values.push(Box::new(state.clone()));
            sets.push("provider_state = ?");
        }

        if sets.is_empty() {
            return Ok(false);
        }
        sets.push("updated_at = datetime('now')");
        let sql = format!("UPDATE transfers SET {} WHERE id = ?", sets.join(", "));
        values.push(Box::new(id));

        let params: Vec<&dyn rusqlite::ToSql> = values.iter().map(|b| b.as_ref()).collect();
        let changed = self.conn.execute(&sql, params.as_slice())?;
        Ok(changed > 0)
    }

    pub fn delete_transfer(&self, id: i64) -> Result<bool> {
        Ok(self
            .conn
            .execute("DELETE FROM transfers WHERE id = ?1", params![id])?
            > 0)
    }

    /// Delete every terminal row (used by "limpiar completados").
    pub fn clear_completed(&self) -> Result<usize> {
        Ok(self.conn.execute(
            "DELETE FROM transfers WHERE status IN ('done', 'cancelled')",
            [],
        )?)
    }

    /// Count rows per status — cheap dashboard source.
    pub fn status_counts(&self) -> Result<Vec<(String, i64)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT status, COUNT(*) FROM transfers GROUP BY status")?;
        let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }
}

const TRANSFER_SELECT: &str = "SELECT id, provider, info_hash, torrent_id, name, kind, season,
     episode, status, bytes_total, bytes_done, error, dest_root, dest_folder, file_name,
     provider_state, created_at, updated_at FROM transfers";

/// Map one row; the extra `Result` layer carries the enum parse failure.
fn map_transfer(row: &rusqlite::Row<'_>) -> rusqlite::Result<Result<Transfer>> {
    let status: String = row.get(8)?;
    let provider: String = row.get(1)?;
    let transfer = Transfer {
        id: row.get(0)?,
        provider: Provider::parse(&provider),
        info_hash: row.get(2)?,
        torrent_id: row.get(3)?,
        name: row.get(4)?,
        kind: row.get(5)?,
        season: row.get::<_, Option<i64>>(6)?.map(|v| v as u32),
        episode: row.get::<_, Option<i64>>(7)?.map(|v| v as u32),
        status: TransferStatus::parse(&status),
        bytes_total: row.get::<_, i64>(9)? as u64,
        bytes_done: row.get::<_, i64>(10)? as u64,
        error: row.get(11)?,
        dest_root: row.get(12)?,
        dest_folder: row.get(13)?,
        file_name: row.get(14)?,
        provider_state: row.get(15)?,
        created_at: row.get(16)?,
        updated_at: row.get(17)?,
    };
    Ok(Ok(transfer))
}

/// Async-friendly handle: every call runs on the blocking pool.
#[derive(Clone)]
pub struct DbHandle {
    inner: Arc<Mutex<Db>>,
}

impl DbHandle {
    pub fn new(db: Db) -> Self {
        Self {
            inner: Arc::new(Mutex::new(db)),
        }
    }

    /// Run a blocking DB closure off the async runtime.
    ///
    /// The mutex is only ever held inside the blocking closure — never across
    /// an `.await` — which is what keeps the runtime responsive.
    pub async fn run<T, F>(&self, f: F) -> Result<T>
    where
        F: FnOnce(&Db) -> Result<T> + Send + 'static,
        T: Send + 'static,
    {
        let inner = self.inner.clone();
        tokio::task::spawn_blocking(move || {
            let guard = inner
                .lock()
                .map_err(|_| AppError::Config("base de datos bloqueada".into()))?;
            f(&guard)
        })
        .await
        .map_err(|e| AppError::Config(format!("tarea de base de datos abortada: {e}")))?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new_transfer(hash: &str, name: &str) -> NewTransfer {
        NewTransfer {
            provider: Provider::Torbox,
            info_hash: hash.to_string(),
            torrent_id: Some("42".into()),
            name: name.to_string(),
            kind: "series".into(),
            season: Some(2),
            episode: Some(3),
            status: TransferStatus::Queued,
            bytes_total: 1_000,
            dest_root: Some(r"H:\Series".into()),
            dest_folder: Some("Show/Season 02".into()),
            file_name: Some("Show.S02E03.mkv".into()),
        }
    }

    #[test]
    fn migrations_are_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        {
            let db = Db::open(&path).unwrap();
            assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
        }
        let db = Db::open(&path).unwrap();
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);
        assert_eq!(db.list_transfers().unwrap().len(), 0);
    }

    /// A database created by the Electron build (legacy `settings`/`downloads`
    /// schema) must open, keep the user's folders, and gain the new columns.
    #[test]
    fn legacy_electron_database_is_upgraded() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("legacy.db");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                r#"
                CREATE TABLE settings (
                    id INTEGER PRIMARY KEY,
                    torbox_token VARCHAR DEFAULT '',
                    realdebrid_token VARCHAR DEFAULT '',
                    destination_folder VARCHAR DEFAULT '',
                    auto_remove_completed BOOLEAN DEFAULT 0,
                    tmdb_api_key VARCHAR DEFAULT ''
                );
                INSERT INTO settings (id, destination_folder, auto_remove_completed)
                    VALUES (1, 'H:\', 1);
                CREATE TABLE downloads (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    torbox_id VARCHAR UNIQUE,
                    name VARCHAR DEFAULT 'Pending...',
                    status VARCHAR DEFAULT 'downloading'
                );
                "#,
            )
            .unwrap();
        }

        let db = Db::open(&path).expect("legacy database must open");
        assert_eq!(db.schema_version().unwrap(), SCHEMA_VERSION);

        let settings = db.load_settings().unwrap();
        assert_eq!(
            settings.destination_folder, r"H:\",
            "legacy folder preserved"
        );
        assert!(settings.auto_remove_completed, "legacy flag preserved");
        assert_eq!(settings.max_concurrent_downloads, 3, "new column defaults");
        assert_eq!(settings.subtitle_languages, "es");

        // The new transfer table exists and is usable.
        let id = db
            .upsert_transfer(&new_transfer("legacy", "Show.S01E01"))
            .unwrap();
        assert!(db.get_transfer(id).unwrap().is_some());
    }

    /// A legacy database may carry extra/unknown `settings` columns: it must open,
    /// read and write normally, and those values must be preserved untouched.
    #[test]
    fn unknown_legacy_columns_are_ignored_but_preserved() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("legacy-extra.db");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                r#"
                CREATE TABLE settings (
                    id INTEGER PRIMARY KEY,
                    destination_folder VARCHAR DEFAULT '',
                    legacy_extra VARCHAR DEFAULT ''
                );
                INSERT INTO settings (id, destination_folder, legacy_extra)
                    VALUES (1, 'H:\', 'old-value');
                "#,
            )
            .unwrap();
        }

        let db = Db::open(&path).expect("legacy database must open");
        let settings = db.load_settings().unwrap();
        assert_eq!(settings.destination_folder, r"H:\");

        let mut changed = settings;
        changed.movies_folder = r"H:\Movies".into();
        db.save_settings(&changed).unwrap();
        assert_eq!(db.load_settings().unwrap(), changed);

        // The unknown column keeps its old value: nothing reads or overwrites it.
        let conn = Connection::open(&path).unwrap();
        let raw: String = conn
            .query_row(
                "SELECT legacy_extra FROM settings WHERE id = 1",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(raw, "old-value");
    }

    #[test]
    fn settings_defaults_and_roundtrip() {
        let db = Db::open_in_memory().unwrap();
        let defaults = db.load_settings().unwrap();
        assert_eq!(defaults.max_concurrent_downloads, 3);
        assert!(defaults.subtitles_enabled);
        assert_eq!(defaults.provider, Provider::Torbox);
        assert!(
            !defaults.allow_any_file,
            "media-only by default; the toggle opts into ISOs/software"
        );

        let mut changed = defaults.clone();
        changed.movies_folder = r"H:\Movies".into();
        changed.max_concurrent_downloads = 5;
        changed.provider = Provider::Realdebrid;
        changed.allow_any_file = true;
        db.save_settings(&changed).unwrap();
        assert_eq!(db.load_settings().unwrap(), changed);
    }

    #[test]
    fn new_settings_columns_reach_an_existing_database() {
        // A database created by an earlier build has user_version = 1 and the old
        // column set; opening it must add the new columns instead of failing with
        // "no such column: allow_any_file".
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("legacy.db");
        {
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE settings (
                    id INTEGER PRIMARY KEY CHECK (id = 1),
                    destination_folder TEXT NOT NULL DEFAULT '',
                    auto_remove_completed INTEGER NOT NULL DEFAULT 0,
                    max_concurrent_downloads INTEGER NOT NULL DEFAULT 3,
                    updated_at TEXT NOT NULL DEFAULT ''
                 );
                 INSERT INTO settings (id, destination_folder) VALUES (1, 'H:\\Old');
                 PRAGMA user_version = 1;",
            )
            .unwrap();
        }

        let db = Db::open(&path).unwrap();
        let settings = db.load_settings().unwrap();
        assert_eq!(
            settings.destination_folder, r"H:\Old",
            "existing values survive"
        );
        assert!(!settings.allow_any_file, "the new toggle defaults to off");
    }
    #[test]
    fn slots_are_clamped() {
        let mut s = Settings {
            max_concurrent_downloads: 99,
            ..Settings::default()
        };
        assert_eq!(s.effective_slots(), 8);
        s.max_concurrent_downloads = 0;
        assert_eq!(s.effective_slots(), 1);
    }

    #[test]
    fn effective_roots_fill_in_a_usable_default() {
        let default = crate::paths::default_library_root()
            .to_string_lossy()
            .to_string();

        // Fresh install: nothing configured, yet downloads must land somewhere.
        let empty = Settings::default();
        let roots = empty.effective_roots();
        assert_eq!(roots.series_folder, default);
        assert_eq!(roots.movies_folder, default);
        assert_eq!(roots.destination_folder, default);

        // A generic folder covers both kinds.
        let generic = Settings {
            destination_folder: r"H:\Media".into(),
            ..Settings::default()
        };
        let roots = generic.effective_roots();
        assert_eq!(roots.destination_folder, r"H:\Media");
        assert_eq!(roots.series_folder, r"H:\Media");
        assert_eq!(roots.movies_folder, r"H:\Media");

        // Specific folders win over the generic one.
        let specific = Settings {
            destination_folder: r"H:\Media".into(),
            series_folder: r"H:\Series".into(),
            movies_folder: r"H:\Movies".into(),
            ..Settings::default()
        };
        let roots = specific.effective_roots();
        assert_eq!(roots.series_folder, r"H:\Series");
        assert_eq!(roots.movies_folder, r"H:\Movies");
    }

    #[test]
    fn upsert_is_idempotent_on_hash() {
        let db = Db::open_in_memory().unwrap();
        let a = db
            .upsert_transfer(&new_transfer("abc", "Show.S02E03"))
            .unwrap();
        let mut second = new_transfer("abc", "Show.S02E03.1080p");
        second.bytes_total = 2_000;
        let b = db.upsert_transfer(&second).unwrap();
        assert_eq!(a, b, "same (provider, hash) must reuse the row");
        let rows = db.list_transfers().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].bytes_total, 2_000);
        assert_eq!(rows[0].name, "Show.S02E03.1080p");
    }

    /// Re-adding re-arms only a failed/cancelled row; an active one is untouched.
    #[test]
    fn re_adding_rearms_terminal_rows_only() {
        let db = Db::open_in_memory().unwrap();

        // Cancelled -> re-add puts it back in play and clears the error.
        let cancelled = db.upsert_transfer(&new_transfer("c1", "Show.C1")).unwrap();
        db.update_transfer(
            cancelled,
            &TransferPatch {
                status: Some(TransferStatus::Cancelled),
                error: Some(Some("cancelada por el usuario".into())),
                ..Default::default()
            },
        )
        .unwrap();
        db.upsert_transfer(&new_transfer("c1", "Show.C1")).unwrap();
        let row = db.get_transfer(cancelled).unwrap().unwrap();
        assert_eq!(
            row.status,
            new_transfer("c1", "Show.C1").status,
            "re-add re-arms it"
        );
        assert_eq!(row.error, None, "the stale error is cleared");

        // Failed -> re-add also re-arms.
        let failed = db.upsert_transfer(&new_transfer("f1", "Show.F1")).unwrap();
        db.update_transfer(
            failed,
            &TransferPatch {
                status: Some(TransferStatus::Failed),
                error: Some(Some("boom".into())),
                ..Default::default()
            },
        )
        .unwrap();
        db.upsert_transfer(&new_transfer("f1", "Show.F1")).unwrap();
        assert_eq!(
            db.get_transfer(failed).unwrap().unwrap().status,
            new_transfer("f1", "Show.F1").status
        );

        // Done -> re-add must NOT restart a completed download.
        let done = db.upsert_transfer(&new_transfer("d1", "Show.D1")).unwrap();
        db.update_transfer(
            done,
            &TransferPatch {
                status: Some(TransferStatus::Done),
                ..Default::default()
            },
        )
        .unwrap();
        db.upsert_transfer(&new_transfer("d1", "Show.D1")).unwrap();
        assert_eq!(
            db.get_transfer(done).unwrap().unwrap().status,
            TransferStatus::Done,
            "a finished download is never restarted"
        );

        // Downloading -> re-add must NOT disturb the active row.
        let active = db.upsert_transfer(&new_transfer("a1", "Show.A1")).unwrap();
        db.update_transfer(
            active,
            &TransferPatch {
                status: Some(TransferStatus::Downloading),
                ..Default::default()
            },
        )
        .unwrap();
        db.upsert_transfer(&new_transfer("a1", "Show.A1")).unwrap();
        assert_eq!(
            db.get_transfer(active).unwrap().unwrap().status,
            TransferStatus::Downloading
        );
    }

    /// Re-adding a tracked torrent passes the placeholder name; it must not blank
    /// a name the provider already resolved.
    #[test]
    fn a_placeholder_never_overwrites_a_resolved_name() {
        let db = Db::open_in_memory().unwrap();
        let id = db
            .upsert_transfer(&new_transfer("abc", "Example.Release.2026.1080p"))
            .unwrap();

        db.upsert_transfer(&new_transfer("abc", "Pendiente…"))
            .unwrap();
        assert_eq!(
            db.get_transfer(id).unwrap().unwrap().name,
            "Example.Release.2026.1080p",
            "the placeholder must not win"
        );

        // A real provider name still updates the row.
        db.upsert_transfer(&new_transfer("abc", "Example.Release.2026.1080p"))
            .unwrap();
        assert_eq!(
            db.get_transfer(id).unwrap().unwrap().name,
            "Example.Release.2026.1080p"
        );

        // An empty kind (a bare magnet add) must not erase the stored one.
        let mut queued = new_transfer("abc", "Example.Release.2026.1080p");
        queued.kind = String::new();
        db.upsert_transfer(&queued).unwrap();
        assert_eq!(db.get_transfer(id).unwrap().unwrap().kind, "series");
    }

    #[test]
    fn update_applies_only_requested_fields() {
        let db = Db::open_in_memory().unwrap();
        let id = db
            .upsert_transfer(&new_transfer("h1", "Show.S01E01"))
            .unwrap();

        db.update_transfer(
            id,
            &TransferPatch {
                status: Some(TransferStatus::Downloading),
                bytes_done: Some(500),
                ..Default::default()
            },
        )
        .unwrap();

        let t = db.get_transfer(id).unwrap().unwrap();
        assert_eq!(t.status, TransferStatus::Downloading);
        assert_eq!(t.bytes_done, 500);
        assert_eq!(t.bytes_total, 1_000);
        assert_eq!(t.name, "Show.S01E01");

        // Clearing an error is distinct from leaving it alone.
        db.update_transfer(
            id,
            &TransferPatch {
                error: Some(Some("boom".into())),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(
            db.get_transfer(id).unwrap().unwrap().error.as_deref(),
            Some("boom")
        );
        db.update_transfer(
            id,
            &TransferPatch {
                error: Some(None),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(db.get_transfer(id).unwrap().unwrap().error, None);
    }

    #[test]
    fn terminal_cleanup_and_counts() {
        let db = Db::open_in_memory().unwrap();
        let a = db.upsert_transfer(&new_transfer("a", "A")).unwrap();
        let b = db.upsert_transfer(&new_transfer("b", "B")).unwrap();
        db.update_transfer(
            a,
            &TransferPatch {
                status: Some(TransferStatus::Done),
                ..Default::default()
            },
        )
        .unwrap();
        let counts = db.status_counts().unwrap();
        assert!(counts.iter().any(|(s, n)| s == "done" && *n == 1));

        assert_eq!(db.clear_completed().unwrap(), 1);
        assert!(db.get_transfer(a).unwrap().is_none());
        assert!(db.get_transfer(b).unwrap().is_some());
    }

    #[test]
    fn find_by_hash_scopes_to_provider() {
        let db = Db::open_in_memory().unwrap();
        db.upsert_transfer(&new_transfer("same", "Torbox.Show"))
            .unwrap();
        let found = db.find_transfer_by_hash(Provider::Torbox, "same").unwrap();
        assert!(found.is_some());
        assert!(
            db.find_transfer_by_hash(Provider::Realdebrid, "same")
                .unwrap()
                .is_none()
        );
    }
}
