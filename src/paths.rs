//! User data paths, shared by every front-end (egui binary, Tauri shell).
//!
//! The directory is deliberately **not** the Electron app's
//! (`tordownloader-pro`): the two builds must never open the same SQLite file.

use std::path::PathBuf;

/// Application data directory (`%APPDATA%\tordownloader-pro-rust` on Windows).
pub fn data_directory() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("tordownloader-pro-rust")
}

/// SQLite database path inside [`data_directory`].
pub fn database_path() -> PathBuf {
    data_directory().join("tordownloader.db")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn database_lives_inside_the_app_directory() {
        let dir = data_directory();
        let db = database_path();
        assert_eq!(db.parent(), Some(dir.as_path()));
        assert_eq!(db.file_name().unwrap(), "tordownloader.db");
        assert!(dir.to_string_lossy().contains("tordownloader-pro-rust"));
    }
}
