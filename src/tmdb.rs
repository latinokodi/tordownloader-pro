//! TMDB metadata client.
//!
//! Ports `media-layout.ts` / `tmdb-provider.py` behaviour (see
//! `docs/port-spec.md` §1.3): Spanish (`es-ES`) titles, the first search result
//! becomes the canonical title/year, and lookups are memoised for 15 minutes so
//! every episode of a season resolves to the same folder.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::error::{AppError, Result};
use crate::layout::{CanonicalMeta, MediaKind};
use crate::secrets::redact;

const CACHE_TTL: Duration = Duration::from_secs(15 * 60);
const CACHE_MAX: usize = 500;
const LANGUAGE: &str = "es-ES";

/// Minimal search hit.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SearchHit {
    pub id: u64,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub release_date: Option<String>,
    #[serde(default)]
    pub first_air_date: Option<String>,
    #[serde(default)]
    pub poster_path: Option<String>,
    #[serde(default)]
    pub overview: Option<String>,
    #[serde(default)]
    pub vote_average: Option<f64>,
}

impl SearchHit {
    pub fn display_title(&self) -> String {
        self.title
            .clone()
            .or_else(|| self.name.clone())
            .unwrap_or_default()
    }

    pub fn year(&self) -> Option<u32> {
        self.release_date
            .clone()
            .or_else(|| self.first_air_date.clone())
            .and_then(|d| d.get(..4).and_then(|y| y.parse::<u32>().ok()))
    }

    pub fn canonical(&self) -> CanonicalMeta {
        CanonicalMeta {
            title: self.display_title(),
            year: self.year(),
        }
    }
}

#[derive(Debug, Deserialize)]
struct SearchResponse {
    #[serde(default)]
    results: Vec<SearchHit>,
}

/// One episode of a season.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct EpisodeRef {
    pub episode_number: u32,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub air_date: Option<String>,
}

#[derive(Debug, Deserialize)]
struct SeasonResponse {
    #[serde(default)]
    episodes: Vec<EpisodeRef>,
}

struct CacheEntry {
    at: Instant,
    value: Option<CanonicalMeta>,
}

/// TMDB client with a bounded, TTL memo cache.
pub struct TmdbClient {
    client: reqwest::Client,
    base: String,
    api_key: Option<String>,
    cache: Mutex<HashMap<String, CacheEntry>>,
}

impl TmdbClient {
    pub fn new(client: reqwest::Client, base: impl Into<String>, api_key: Option<String>) -> Self {
        Self {
            client,
            base: base.into(),
            api_key: api_key.filter(|k| !k.trim().is_empty()),
            cache: Mutex::new(HashMap::new()),
        }
    }

    pub fn has_key(&self) -> bool {
        self.api_key.is_some()
    }

    fn url(&self, path: &str) -> String {
        let key = self.api_key.as_deref().unwrap_or_default();
        format!(
            "{}{}?api_key={}&language={LANGUAGE}",
            self.base.trim_end_matches('/'),
            path,
            urlencoding::encode(key)
        )
    }

    /// Search movies or series. Empty key → `false`-style `Ok(vec![])` so the
    /// layout engine can fall back to the parsed release title.
    pub async fn search(&self, query: &str, kind: MediaKind) -> Result<Vec<SearchHit>> {
        let Some(_) = self.api_key else {
            return Ok(Vec::new());
        };
        let path = match kind {
            MediaKind::Movie => "/search/movie",
            MediaKind::Series => "/search/tv",
        };
        let url = format!(
            "{}&query={}&include_adult=false",
            self.url(path),
            urlencoding::encode(query)
        );
        let response = self.client.get(url).send().await?;
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        if !status.is_success() {
            // TMDB reports an invalid key as status_code 7 with HTTP 401.
            let message = serde_json::from_str::<serde_json::Value>(&body)
                .ok()
                .map(|v| {
                    let code = v.get("status_code").and_then(|c| c.as_i64());
                    let msg = v
                        .get("status_message")
                        .and_then(|m| m.as_str())
                        .unwrap_or_default()
                        .to_string();
                    if code == Some(7) {
                        "clave de API de TMDB inválida".to_string()
                    } else {
                        msg
                    }
                })
                .filter(|m| !m.is_empty())
                .unwrap_or_else(|| format!("TMDB respondió {}", status.as_u16()));
            return Err(AppError::Api {
                provider: "tmdb",
                status: status.as_u16(),
                message,
            });
        }
        let parsed: SearchResponse = serde_json::from_str(&body).map_err(|e| AppError::Api {
            provider: "tmdb",
            status: status.as_u16(),
            message: format!("respuesta ilegible: {e}"),
        })?;
        Ok(parsed.results)
    }

    /// Canonical title/year for a parsed release title (memoised).
    pub async fn resolve(&self, title: &str, kind: MediaKind) -> Result<Option<CanonicalMeta>> {
        let Some(_) = self.api_key else {
            return Ok(None);
        };
        let key = format!(
            "{}|{}",
            match kind {
                MediaKind::Movie => "movie",
                MediaKind::Series => "series",
            },
            title.to_lowercase()
        );

        if let Ok(cache) = self.cache.lock() {
            if let Some(entry) = cache.get(&key)
                && entry.at.elapsed() < CACHE_TTL
            {
                return Ok(entry.value.clone());
            }
        }

        let hits = self.search(title, kind).await?;
        let value = hits.first().map(SearchHit::canonical);

        if let Ok(mut cache) = self.cache.lock() {
            if cache.len() > CACHE_MAX {
                let now = Instant::now();
                cache.retain(|_, entry| now.duration_since(entry.at) < CACHE_TTL);
            }
            cache.insert(
                key,
                CacheEntry {
                    at: Instant::now(),
                    value: value.clone(),
                },
            );
        }
        Ok(value)
    }

    /// Validate the configured key (`GET /configuration`).
    pub async fn validate(&self) -> Result<()> {
        if !self.has_key() {
            return Err(AppError::Config(
                "no hay clave de API de TMDB configurada".to_string(),
            ));
        }
        let url = self.url("/configuration");
        let response = self.client.get(url).send().await?;
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        if status.is_success() && body.contains("images") {
            return Ok(());
        }
        let code = serde_json::from_str::<serde_json::Value>(&body)
            .ok()
            .and_then(|v| v.get("status_code").and_then(|c| c.as_i64()));
        if code == Some(7) {
            return Err(AppError::Config(
                "clave de API de TMDB inválida".to_string(),
            ));
        }
        Err(AppError::Config(format!(
            "no se pudo validar la clave de TMDB (HTTP {}): {}",
            status.as_u16(),
            redact(&body.chars().take(120).collect::<String>())
        )))
    }

    /// Episodes of one season (`GET /tv/{id}/season/{n}`).
    pub async fn season_episodes(&self, tv_id: u64, season: u32) -> Result<Vec<EpisodeRef>> {
        if !self.has_key() {
            return Err(AppError::Config(
                "no hay clave de API de TMDB configurada".to_string(),
            ));
        }
        let url = self.url(&format!("/tv/{tv_id}/season/{season}"));
        let response = self.client.get(url).send().await?;
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(AppError::Api {
                provider: "tmdb",
                status: status.as_u16(),
                message: "no se pudo obtener la temporada".to_string(),
            });
        }
        let parsed: SeasonResponse = serde_json::from_str(&body)?;
        Ok(parsed.episodes)
    }

    /// Resolve an IMDb id (`tt…`) for a title, used by the subtitle provider.
    ///
    /// Two calls: `/search/{movie|tv}` then `/{movie|tv}/{id}/external_ids`.
    pub async fn imdb_id(&self, title: &str, kind: MediaKind) -> Result<Option<String>> {
        if !self.has_key() {
            return Ok(None);
        }
        let hits = self.search(title, kind).await?;
        let Some(hit) = hits.first() else {
            return Ok(None);
        };
        let path = match kind {
            MediaKind::Movie => format!("/movie/{}/external_ids", hit.id),
            MediaKind::Series => format!("/tv/{}/external_ids", hit.id),
        };
        let response = self.client.get(self.url(&path)).send().await?;
        if !response.status().is_success() {
            return Ok(None);
        }
        let body = response.text().await.unwrap_or_default();
        let value: serde_json::Value =
            serde_json::from_str(&body).unwrap_or(serde_json::Value::Null);
        Ok(value
            .get("imdb_id")
            .and_then(|v| v.as_str())
            .filter(|id| id.starts_with("tt"))
            .map(str::to_string))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_hit_canonical_uses_title_then_name() {
        let movie = SearchHit {
            id: 1,
            title: Some("La casa del dragón".into()),
            name: None,
            release_date: None,
            first_air_date: Some("2022-08-21".into()),
            poster_path: None,
            overview: None,
            vote_average: None,
        };
        assert_eq!(movie.display_title(), "La casa del dragón");
        assert_eq!(movie.year(), Some(2022));
        let canonical = movie.canonical();
        assert_eq!(canonical.year, Some(2022));

        let series = SearchHit {
            id: 2,
            title: None,
            name: Some("Dark".into()),
            release_date: None,
            first_air_date: Some("2017-12-01".into()),
            poster_path: None,
            overview: None,
            vote_average: None,
        };
        assert_eq!(series.display_title(), "Dark");
        assert_eq!(series.year(), Some(2017));
    }

    #[test]
    fn year_parsing_is_defensive() {
        let hit = SearchHit {
            id: 3,
            title: Some("X".into()),
            name: None,
            release_date: Some("not-a-date".into()),
            first_air_date: None,
            poster_path: None,
            overview: None,
            vote_average: None,
        };
        assert_eq!(hit.year(), None);
    }
}
