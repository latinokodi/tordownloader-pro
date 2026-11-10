//! Subtitles: fetch + sidecar handling.
//!
//! **Deviation from the original, by design:** no `subtitles.py` child process.
//! The port calls the same public endpoint the Python helper used,
//! `https://opensubtitles-v3.strem.io/subtitles/...`, directly over HTTPS and
//! performs the same validations (non-empty, not HTML, ≤10 MiB) and the same
//! atomic write (`.part` then rename).
//!
//! Sidecar renaming is pure filesystem logic and fully unit-tested.

use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::error::{AppError, Result};

/// Maximum accepted subtitle size (10 MiB, as the original helper enforced).
pub const MAX_SUBTITLE_BYTES: u64 = 10 * 1024 * 1024;

/// Map a language preference to the API language candidates, best first.
///
/// Ported: `spa` → (`spl`, `spa`) so latino wins over castellano;
/// `en` → (`eng`, `en`).
pub fn api_languages(preference: &str) -> Vec<&'static str> {
    match preference.trim().to_ascii_lowercase().as_str() {
        "es" | "spa" | "esp" | "spanish" | "es-es" | "es-419" => vec!["spl", "spa"],
        "en" | "eng" | "english" => vec!["eng", "en"],
        _ => vec!["spl", "spa"],
    }
}

/// Language tag used in the sidecar file name (`.spa.srt`, `.en.srt`).
pub fn sidecar_tag(preference: &str) -> String {
    match preference.trim().to_ascii_lowercase().as_str() {
        "en" | "eng" | "english" => "en".to_string(),
        _ => "spa".to_string(),
    }
}

/// One subtitle candidate as served by the API.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Candidate {
    pub url: String,
    #[serde(default)]
    pub lang: String,
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Envelope {
    #[serde(default)]
    subtitles: Vec<Candidate>,
}

/// Fetches subtitles for one video file.
pub struct SubtitleClient {
    client: reqwest::Client,
    base: String,
}

impl SubtitleClient {
    pub fn new(client: reqwest::Client, base: impl Into<String>) -> Self {
        Self {
            client,
            base: base.into(),
        }
    }

    pub fn production(client: reqwest::Client) -> Self {
        Self::new(client, "https://opensubtitles-v3.strem.io")
    }

    /// Build the API path for a movie or an episode.
    pub fn request_path(
        imdb_id: &str,
        is_series: bool,
        season: Option<u32>,
        episode: Option<u32>,
    ) -> String {
        if is_series {
            match (season, episode) {
                (Some(s), Some(e)) => format!("/subtitles/series/{imdb_id}:{s}:{e}.json"),
                _ => format!("/subtitles/series/{imdb_id}.json"),
            }
        } else {
            format!("/subtitles/movie/{imdb_id}.json")
        }
    }

    /// Fetch and store the best subtitle for `video`.
    ///
    /// Returns the path written, or `None` when the provider has no candidate in
    /// a preferred language. Existing sidecars are never overwritten.
    pub async fn fetch_for(
        &self,
        imdb_id: &str,
        is_series: bool,
        season: Option<u32>,
        episode: Option<u32>,
        video: &Path,
        language_preference: &str,
    ) -> Result<Option<PathBuf>> {
        let url = format!(
            "{}{}",
            self.base.trim_end_matches('/'),
            Self::request_path(imdb_id, is_series, season, episode)
        );
        let response = self.client.get(&url).send().await?;
        if !response.status().is_success() {
            return Ok(None);
        }
        let body = response.text().await.unwrap_or_default();
        let envelope: Envelope = serde_json::from_str(&body).unwrap_or(Envelope {
            subtitles: Vec::new(),
        });

        let wanted = api_languages(language_preference);
        let mut chosen: Option<&Candidate> = None;
        for lang in &wanted {
            if let Some(candidate) = envelope
                .subtitles
                .iter()
                .find(|c| c.lang.eq_ignore_ascii_case(lang) && c.url.starts_with("http"))
            {
                chosen = Some(candidate);
                break;
            }
        }
        let Some(candidate) = chosen else {
            return Ok(None);
        };

        let tag = sidecar_tag(language_preference);
        let Some(base_name) = video.file_stem().map(|n| n.to_string_lossy().to_string()) else {
            return Err(AppError::Validation(
                "el archivo de vídeo no tiene nombre utilizable".to_string(),
            ));
        };
        let extension = extension_from_url(&candidate.url);
        let target = video.with_file_name(format!("{base_name}.{tag}.{extension}"));
        if tokio::fs::try_exists(&target).await.unwrap_or(false) {
            return Ok(Some(target));
        }

        let bytes = self
            .client
            .get(&candidate.url)
            .send()
            .await?
            .bytes()
            .await?;
        if bytes.is_empty() {
            return Ok(None);
        }
        if bytes.len() as u64 > MAX_SUBTITLE_BYTES {
            return Err(AppError::Validation(format!(
                "el subtítulo supera el máximo de {} MiB",
                MAX_SUBTITLE_BYTES / (1024 * 1024)
            )));
        }
        if looks_like_html(&bytes) {
            return Err(AppError::Validation(
                "el subtítulo descargado es una página HTML, no un subtítulo".to_string(),
            ));
        }

        write_atomic(&target, &bytes).await?;
        Ok(Some(target))
    }
}

fn extension_from_url(url: &str) -> &'static str {
    let lower = url.to_ascii_lowercase();
    for ext in ["srt", "vtt", "ass", "ssa", "sub"] {
        if lower.contains(&format!(".{ext}")) {
            return match ext {
                "srt" => "srt",
                "vtt" => "vtt",
                "ass" => "ass",
                "ssa" => "ssa",
                _ => "sub",
            };
        }
    }
    "srt"
}

/// HTML sniffing (first 512 bytes, as the original did): a subtitle service
/// returning an HTML error page must not be saved as `.srt`.
pub fn looks_like_html(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(512)];
    let text = String::from_utf8_lossy(head)
        .trim_start()
        .to_ascii_lowercase();
    text.starts_with("<!doctype html")
        || text.starts_with("<html")
        || text.starts_with("<head")
        || text.starts_with("<body")
}

/// Write `bytes` to `<target>.part` then rename (never a half-written subtitle).
pub async fn write_atomic(target: &Path, bytes: &[u8]) -> Result<()> {
    let mut tmp = target.to_path_buf().into_os_string();
    tmp.push(".part");
    let tmp = PathBuf::from(tmp);
    if let Some(parent) = target.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    tokio::fs::write(&tmp, bytes).await?;
    if tokio::fs::try_exists(target).await.unwrap_or(false) {
        tokio::fs::remove_file(target).await?;
    }
    tokio::fs::rename(&tmp, target).await?;
    Ok(())
}

/// Move subtitle sidecars of `from_video` next to `to_video`, keeping the
/// language suffix (`Show.S01E01.spa.srt` → `Title.S01E01.spa.srt`).
///
/// Matching rule ported from `worker.ts`: the file name starts with the video
/// base plus `.` or `_`.
pub fn move_sidecars(from_video: &Path, to_video: &Path) -> Result<Vec<PathBuf>> {
    let Some(from_base) = from_video
        .file_stem()
        .map(|n| n.to_string_lossy().to_string())
    else {
        return Ok(Vec::new());
    };
    let Some(to_base) = to_video
        .file_stem()
        .map(|n| n.to_string_lossy().to_string())
    else {
        return Ok(Vec::new());
    };
    let Some(dir) = from_video.parent() else {
        return Ok(Vec::new());
    };
    let Some(target_dir) = to_video.parent() else {
        return Ok(Vec::new());
    };

    let mut moved = Vec::new();
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return Ok(Vec::new()),
    };

    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().map(|n| n.to_string_lossy().to_string()) else {
            continue;
        };
        if !crate::layout::is_subtitle_file(&name) {
            continue;
        }
        let matches = name.starts_with(&format!("{from_base}."))
            || name.starts_with(&format!("{from_base}_"));
        if !matches {
            continue;
        }
        let suffix = &name[from_base.len()..];
        let target = target_dir.join(format!("{to_base}{suffix}"));

        if target.try_exists().unwrap_or(false) {
            // Destination already has this sidecar: drop the stale source.
            let _ = std::fs::remove_file(&path);
            continue;
        }
        if std::fs::rename(&path, &target).is_ok() {
            moved.push(target);
        }
    }
    Ok(moved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_preferences_match_the_original() {
        assert_eq!(api_languages("es"), vec!["spl", "spa"]);
        assert_eq!(api_languages("spa"), vec!["spl", "spa"]);
        assert_eq!(api_languages("en"), vec!["eng", "en"]);
        assert_eq!(api_languages("fr"), vec!["spl", "spa"]);
        assert_eq!(sidecar_tag("es"), "spa");
        assert_eq!(sidecar_tag("eng"), "en");
    }

    #[test]
    fn request_paths_are_built_like_the_python_helper() {
        assert_eq!(
            SubtitleClient::request_path("tt1234567", false, None, None),
            "/subtitles/movie/tt1234567.json"
        );
        assert_eq!(
            SubtitleClient::request_path("tt1234567", true, Some(2), Some(5)),
            "/subtitles/series/tt1234567:2:5.json"
        );
    }

    #[test]
    fn html_pages_are_rejected() {
        assert!(looks_like_html(b"<!DOCTYPE html><html>error</html>"));
        assert!(looks_like_html(b"  <html><body>"));
        assert!(!looks_like_html(
            b"1\n00:00:01,000 --> 00:00:02,000\nHola\n"
        ));
    }

    #[test]
    fn extension_is_taken_from_url() {
        assert_eq!(extension_from_url("https://x/sub.vtt?token=1"), "vtt");
        assert_eq!(extension_from_url("https://x/sub.srt"), "srt");
        assert_eq!(extension_from_url("https://x/download"), "srt");
    }

    #[test]
    fn sidecars_move_with_the_renamed_video() {
        let dir = tempfile::tempdir().unwrap();
        let src_video = dir.path().join("Show.S01E01.mkv");
        std::fs::write(&src_video, b"video").unwrap();
        std::fs::write(dir.path().join("Show.S01E01.spa.srt"), b"subs").unwrap();
        std::fs::write(dir.path().join("Show.S01E01.en.srt"), b"subs2").unwrap();
        std::fs::write(dir.path().join("Other.spa.srt"), b"unrelated").unwrap();

        let dst_video = dir.path().join("Title.S01E01.mkv");
        let moved = move_sidecars(&src_video, &dst_video).unwrap();
        assert_eq!(moved.len(), 2, "both language variants move");
        assert!(dir.path().join("Title.S01E01.spa.srt").exists());
        assert!(dir.path().join("Title.S01E01.en.srt").exists());
        assert!(
            dir.path().join("Other.spa.srt").exists(),
            "sidecars of other episodes are untouched"
        );
    }

    #[tokio::test]
    async fn atomic_write_replaces_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("a.srt");
        std::fs::write(&target, b"old").unwrap();
        write_atomic(&target, b"new").await.unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "new");
        assert!(!dir.path().join("a.srt.part").exists());
    }
}
