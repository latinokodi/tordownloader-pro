//! User data paths, shared by the Tauri shell.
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

/// Library root used when the user has not configured one.
///
/// A fresh install must be able to download without first filling in three
/// folder fields; the Jellyfin layout is then created under `Videos\TorDownloader`.
pub fn default_library_root() -> PathBuf {
    dirs::video_dir()
        .or_else(dirs::data_dir)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("TorDownloader")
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

    #[test]
    fn default_library_root_is_a_real_folder_path() {
        let root = default_library_root();
        assert!(
            root.is_absolute(),
            "a relative default root would scatter files"
        );
        assert_eq!(root.file_name().unwrap(), "TorDownloader");
    }
}
