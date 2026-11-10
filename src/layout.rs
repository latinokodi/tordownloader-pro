//! Jellyfin-first media layout.
//!
//! Faithful port of `electron/media-layout.ts` (quoted regexes preserved), with
//! the Windows-specific hardening the original lacked:
//! * reserved device names (`CON`, `PRN`, `AUX`, `NUL`, `COM1..9`, `LPT1..9`)
//!   are neutralised — a release literally named `CON` would otherwise create
//!   an un-openable path;
//! * path segments are length-capped (255 UTF-16 code units on NTFS) and never
//!   end in a space/dot.
//!
//! Target structure (radarr/sonarr style, files keep their original names):
//! ```text
//! movie  -> <movies_root>/<Title (Year)>/
//! series -> <series_root>/<Title (Year)>/Season NN/
//! ```

use once_cell::sync::Lazy;
use regex::Regex;

use crate::error::{AppError, Destination, Result};

/// Release "noise" tags stripped from titles. Ported verbatim from the
/// TypeScript list; each entry is regex-escaped (`ddp5.1`, `2.0`, `5.1`, `7.1`
/// contain dots that must stay literal).
const TAG_LIST: &[&str] = &[
    "1080p", "720p", "2160p", "4k", "480p", "576p", "hdtv", "webrip", "web-dl", "webdl", "web",
    "bluray", "blu-ray", "brrip", "h264", "h265", "x264", "x265", "hevc", "avc", "aac", "ac3",
    "dts", "ddp5", "ddp5.1", "dd5", "dd5.1", "atmos", "truehd", "amzn", "atvp", "nf", "hbo",
    "amazon", "itunes", "vff", "vostfr", "multi", "dual", "lat", "latino", "spanish", "english",
    "dl", "extreme", "weeds", "cakes", "megusta", "ethel", "grace", "ntb", "tgx", "rarbg", "eztv",
    "rartv", "ion10", "glhf", "rmteam", "playweb", "ditr", "skst", "dkv", "dirt", "msd", "xvid",
    "proper", "repack", "remux", "internal", "imax", "muxed", "opus", "flac", "aac2", "2.0", "5.1",
    "7.1",
];

static TAG_RE: Lazy<Regex> = Lazy::new(|| {
    let alternation = TAG_LIST
        .iter()
        .map(|t| regex::escape(t))
        .collect::<Vec<_>>()
        .join("|");
    Regex::new(&format!("(?i)(?:{alternation})")).expect("static tag regex")
});

/// `\bS(\d{1,2})[Ee](\d{1,3})\b` — standard `S02E05`.
static SEASON_EP_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\bS(\d{1,2})[Ee](\d{1,3})\b").expect("static SxxExx regex"));

/// `\bT(\d{1,2})[Ee](\d{1,3})\b` — latino style `T2E1`.
static TEMP_EP_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)\bT(\d{1,2})[Ee](\d{1,3})\b").expect("static TxxExx regex"));

/// `\b(19\d{2}|20\d{2})\b`
static YEAR_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\b(19\d{2}|20\d{2})\b").expect("static year regex"));

/// `[\[\(]\s*(19\d{2}|20\d{2})\s*[\]\)]` — only years actually bracketed.
static PAREN_YEAR_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"[\[\(]\s*(19\d{2}|20\d{2})\s*[\]\)]").expect("static paren year regex")
});

/// `^[A-Z][A-Z0-9]{3,7}$` — trailing ALL-CAPS release group.
static GROUP_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^[A-Z][A-Z0-9]{3,7}$").expect("static group regex"));

/// `\bS(\d{1,2})\b` — bare season marker (`S01`), used as a last resort.
static BARE_SEASON_RE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\bS(\d{1,2})\b").expect("static bare season regex"));

/// Video extensions accepted when scanning a file list / folder.
pub const VIDEO_EXTS: &[&str] = &[
    ".mkv", ".mp4", ".avi", ".m4v", ".mov", ".wmv", ".webm", ".ts", ".mpg", ".mpeg",
];

/// Subtitle extensions moved alongside their video.
pub const SUBTITLE_EXTS: &[&str] = &[".srt", ".vtt", ".ass", ".ssa", ".sub"];

/// Windows reserved device names (case-insensitive, also reserved with an
/// extension: `CON.mkv` is still unusable).
const WINDOWS_RESERVED: &[&str] = &[
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// NTFS-friendly maximum for a single path segment (conservative).
const MAX_SEGMENT_CHARS: usize = 120;

/// Result of parsing a release name.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ParsedRelease {
    pub title: String,
    pub year: Option<u32>,
    pub season: Option<u32>,
    pub episode: Option<u32>,
}

impl ParsedRelease {
    /// `SxxExx` label used for renaming (`None` for movies).
    pub fn episode_label(&self) -> Option<String> {
        match (self.season, self.episode) {
            (Some(s), Some(e)) => Some(format!("S{s:02}E{e:02}")),
            _ => None,
        }
    }
}

fn clean_token(token: &str) -> String {
    let replaced: String = token
        .chars()
        .map(|c| match c {
            '.' | '_' | '-' | '[' | ']' | '(' | ')' | '{' | '}' => ' ',
            other => other,
        })
        .collect();
    collapse_whitespace(&replaced)
}

fn collapse_whitespace(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Parse a release name into title / year / season / episode.
pub fn parse_release_name(name: &str) -> ParsedRelease {
    let raw = name.trim();

    let se_match = SEASON_EP_RE
        .captures(raw)
        .or_else(|| TEMP_EP_RE.captures(raw));
    let (season, episode, marker_start, marker_end) = match &se_match {
        Some(caps) => {
            let whole = caps.get(0).expect("group 0");
            (
                caps.get(1).and_then(|m| m.as_str().parse::<u32>().ok()),
                caps.get(2).and_then(|m| m.as_str().parse::<u32>().ok()),
                Some(whole.start()),
                Some(whole.end()),
            )
        }
        None => (None, None, None, None),
    };

    // Years: the release year is the one *after* the SxxExx marker
    // ("1923.S02e01.2025.1080p" -> 2025) or the last one overall; a leading
    // 4-digit token ("1923", "1883") is the title, not the year.
    let year_positions: Vec<(usize, u32)> = YEAR_RE
        .find_iter(raw)
        .filter_map(|m| m.as_str().parse::<u32>().ok().map(|y| (m.start(), y)))
        .collect();

    let year = if year_positions.is_empty() {
        None
    } else {
        let after_marker: Vec<&(usize, u32)> = match marker_end {
            Some(end) => year_positions
                .iter()
                .filter(|(pos, _)| *pos > end)
                .collect(),
            None => year_positions.iter().collect(),
        };
        let pool = if after_marker.is_empty() {
            year_positions.iter().collect::<Vec<_>>()
        } else {
            after_marker
        };
        pool.last().map(|(_, y)| *y)
    };

    // Title = everything before the first episode marker, else before the first
    // year that is not the leading title token.
    let cut = match marker_start {
        Some(start) => Some(start),
        None => year_positions
            .iter()
            .find(|(pos, _)| *pos > 0)
            .map(|(pos, _)| *pos),
    };

    let title_part = match cut {
        Some(idx) => &raw[..idx],
        None => raw,
    };

    // Drop bracketed years ("Movie (2021)") from the title part.
    let title_part = PAREN_YEAR_RE.replace_all(title_part, " ");

    let tokens: Vec<String> = title_part
        .split(|c: char| {
            matches!(
                c,
                '.' | '_' | '-' | '[' | ']' | '(' | ')' | '{' | '}' | ' ' | '\t'
            )
        })
        .map(clean_token)
        .filter(|t| !t.is_empty())
        .collect();

    let starts_with_numeric_title = raw
        .chars()
        .next()
        .map(|c| c.is_ascii_digit())
        .unwrap_or(false);

    let mut title_tokens: Vec<String> = Vec::new();
    for (i, token) in tokens.iter().enumerate() {
        // Drop release tags and numeric/single-char noise, but keep short title
        // words ("La", "de", "of", "the") — dropping them broke Spanish titles.
        if TAG_RE.is_match(token) {
            continue;
        }
        // A leading 4-digit token is the show's name ("1923"), not noise.
        if i == 0
            && starts_with_numeric_title
            && token.len() == 4
            && token.chars().all(|c| c.is_ascii_digit())
        {
            title_tokens.push(token.clone());
            continue;
        }
        let stripped = token.trim_end_matches(|c: char| c.is_ascii_digit());
        if stripped.chars().count() <= 1 {
            continue;
        }
        title_tokens.push(token.clone());
    }

    // Drop trailing release-group tokens ("...WEB-DL.x264-GROUP" -> "GROUP").
    while title_tokens.len() > 1
        && GROUP_RE.is_match(title_tokens.last().map(String::as_str).unwrap_or(""))
    {
        title_tokens.pop();
    }

    let title = if !title_tokens.is_empty() {
        title_tokens.join(" ")
    } else {
        let fallback: String = clean_token(raw).chars().take(60).collect();
        if fallback.trim().is_empty() {
            "Unknown".to_string()
        } else {
            fallback
        }
    };

    ParsedRelease {
        title: collapse_whitespace(&title),
        year,
        season,
        episode,
    }
}

/// Normalise a human title into comparison tokens, used to recognise the same
/// show across differently-named releases/folders (re-run detection).
///
/// Accents are folded, stopwords dropped, tokens shorter than 4 chars dropped.
pub fn title_tokens(value: &str) -> Vec<String> {
    const STOPWORDS: &[&str] = &[
        "the",
        "and",
        "for",
        "with",
        "los",
        "las",
        "del",
        "que",
        "por",
        "una",
        "uno",
        "con",
        "para",
        "serie",
        "temporada",
        "season",
        "capitulo",
        "capítulo",
        "episodio",
    ];
    let folded = fold_accents(value).to_lowercase();
    let mut tokens: Vec<String> = folded
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .filter(|t| t.chars().count() >= 4)
        .filter(|t| !STOPWORDS.contains(&t.to_string().as_str()))
        .map(str::to_string)
        .collect();
    tokens.sort();
    tokens.dedup();
    tokens
}

/// Accent folding for Spanish/Portuguese titles (`á` → `a`, `ñ` → `n`, ...).
pub fn fold_accents(value: &str) -> String {
    value
        .chars()
        .map(|c| match c {
            'á' | 'à' | 'ä' | 'â' | 'ã' | 'å' | 'Á' | 'À' | 'Ä' | 'Â' | 'Ã' | 'Å' => {
                'a'
            }
            'é' | 'è' | 'ë' | 'ê' | 'É' | 'È' | 'Ë' | 'Ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' | 'Í' | 'Ì' | 'Ï' | 'Î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' | 'õ' | 'Ó' | 'Ò' | 'Ö' | 'Ô' | 'Õ' => 'o',
            'ú' | 'ù' | 'ü' | 'û' | 'Ú' | 'Ù' | 'Ü' | 'Û' => 'u',
            'ñ' | 'Ñ' => 'n',
            'ç' | 'Ç' => 'c',
            other => other,
        })
        .collect()
}

/// Sanitize a single path segment for NTFS use.
///
/// Ported from `safeSegment()` plus reserved-name and length hardening.
pub fn safe_segment(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        let rejected =
            matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || (c as u32) < 0x20;
        out.push(if rejected { '_' } else { c });
    }

    let mut trimmed = out.trim().to_string();

    // Never start or end a Windows segment with dots.
    while trimmed.starts_with('.') {
        trimmed.remove(0);
    }
    while trimmed.ends_with('.') || trimmed.ends_with(' ') {
        trimmed.pop();
    }

    if trimmed.is_empty() {
        return "Unknown".to_string();
    }

    // Reserved device names are unusable even with an extension.
    let stem = trimmed
        .split('.')
        .next()
        .unwrap_or("")
        .trim()
        .to_lowercase();
    if WINDOWS_RESERVED.contains(&stem.as_str()) {
        trimmed = format!("_{trimmed}");
    }

    if trimmed.chars().count() > MAX_SEGMENT_CHARS {
        trimmed = trimmed.chars().take(MAX_SEGMENT_CHARS).collect();
        while trimmed.ends_with('.') || trimmed.ends_with(' ') {
            trimmed.pop();
        }
    }

    if trimmed.is_empty() {
        "Unknown".to_string()
    } else {
        trimmed
    }
}

/// True when the file name has a video extension (case-insensitive).
pub fn is_video_file(path: &str) -> bool {
    let lower = path.to_lowercase();
    VIDEO_EXTS.iter().any(|ext| lower.ends_with(ext))
}

/// True when the file name has a subtitle extension (case-insensitive).
pub fn is_subtitle_file(path: &str) -> bool {
    let lower = path.to_lowercase();
    SUBTITLE_EXTS.iter().any(|ext| lower.ends_with(ext))
}

/// Everything needed to compute a destination, decoupled from TMDB/DB so the
/// rule itself is pure and unit-testable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Movie,
    Series,
}

impl MediaKind {
    /// `"series"` is the only series marker; anything else is a movie (ported
    /// from the TypeScript `type === 'series' ? ... : 'movie'`).
    pub fn from_type_str(value: &str) -> Self {
        if value.eq_ignore_ascii_case("series") {
            MediaKind::Series
        } else {
            MediaKind::Movie
        }
    }
}

/// Canonical metadata for a release, from TMDB when available.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanonicalMeta {
    pub title: String,
    pub year: Option<u32>,
}

/// Which roots the user configured.
#[derive(Debug, Clone, Default)]
pub struct LibraryRoots {
    pub destination_folder: String,
    pub movies_folder: String,
    pub series_folder: String,
}

/// Compute root + relative folder for a release.
///
/// `season_override` (the season stored in the DB when the transfer was added)
/// wins over the season parsed from the torrent name so every episode of a
/// season lands in the same `Season NN` folder even when release names vary.
pub fn compute_destination(
    roots: &LibraryRoots,
    torrent_name: &str,
    kind: MediaKind,
    season_override: Option<u32>,
) -> Result<Destination> {
    compute_destination_with_meta(roots, torrent_name, kind, season_override, None)
}

/// Same as [`compute_destination`] but with an already-resolved canonical title.
pub fn compute_destination_with_meta(
    roots: &LibraryRoots,
    torrent_name: &str,
    kind: MediaKind,
    season_override: Option<u32>,
    meta: Option<&CanonicalMeta>,
) -> Result<Destination> {
    let parsed = parse_release_name(torrent_name);

    let title = meta
        .map(|m| m.title.clone())
        .unwrap_or_else(|| parsed.title.clone());
    let year = meta.and_then(|m| m.year).or(parsed.year);
    let title_folder = match year {
        Some(y) => format!("{} ({})", safe_segment(&title), y),
        None => safe_segment(&title),
    };

    let configured_root = match kind {
        MediaKind::Series => first_non_empty(&[&roots.series_folder, &roots.destination_folder]),
        MediaKind::Movie => first_non_empty(&[&roots.movies_folder, &roots.destination_folder]),
    };
    let root = configured_root.ok_or(AppError::NoDestination)?;

    match kind {
        MediaKind::Movie => Ok(Destination {
            root: root.into(),
            folder: title_folder,
            season: None,
        }),
        MediaKind::Series => {
            let bare = BARE_SEASON_RE
                .captures(torrent_name)
                .and_then(|c| c.get(1))
                .and_then(|m| m.as_str().parse::<u32>().ok());
            // DB record > SxxEyy marker > bare "S01" marker > default 1.
            let season = season_override.or(parsed.season).or(bare).unwrap_or(1);
            Ok(Destination {
                root: root.into(),
                folder: format!("{title_folder}/Season {season:02}"),
                season: Some(season),
            })
        }
    }
}

fn first_non_empty(values: &[&String]) -> Option<String> {
    values
        .iter()
        .map(|v| v.trim())
        .find(|v| !v.is_empty())
        .map(str::to_string)
}

/// Format the canonical Jellyfin file name for an episode/movie:
/// `Title.SxxEyy.ext` for episodes, `Title (Year).ext` for movies.
///
/// The original worker renamed with `SxxExx`; keeping the original episode
/// extension is mandatory (mkv stays mkv).
pub fn rename_template(
    torrent_name: &str,
    kind: MediaKind,
    meta: Option<&CanonicalMeta>,
    original_ext: &str,
) -> (String, Option<String>) {
    let parsed = parse_release_name(torrent_name);
    let title = meta
        .map(|m| m.title.clone())
        .unwrap_or_else(|| parsed.title.clone());
    let year = meta.and_then(|m| m.year).or(parsed.year);
    let ext = original_ext.trim_start_matches('.');
    match (kind, parsed.episode_label()) {
        (MediaKind::Series, Some(label)) => (
            format!("{}.{}.{}", safe_segment(&title), label, ext),
            Some(label),
        ),
        _ => {
            let base = match year {
                Some(y) => format!("{} ({})", safe_segment(&title), y),
                None => safe_segment(&title),
            };
            (format!("{base}.{ext}"), None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roots() -> LibraryRoots {
        LibraryRoots {
            destination_folder: String::new(),
            movies_folder: r"H:\Movies".into(),
            series_folder: r"H:\Series".into(),
        }
    }

    #[test]
    fn parses_standard_release() {
        let p = parse_release_name("The.Office.US.S03E12.720p.WEB-DL.x264-GROUP");
        assert_eq!(p.season, Some(3));
        assert_eq!(p.episode, Some(12));
        assert_eq!(p.title, "The Office US");
        assert_eq!(p.year, None);
    }

    #[test]
    fn numeric_title_1923_keeps_year_after_marker() {
        let p = parse_release_name("1923.S02e01.2025.1080p.WEB-DL.DDP5.1.x264-NTb");
        assert_eq!(p.title, "1923");
        assert_eq!(p.year, Some(2025));
        assert_eq!(p.season, Some(2));
        assert_eq!(p.episode, Some(1));
    }

    #[test]
    fn numeric_title_1883() {
        let p = parse_release_name("1883.S01E03.2021.1080p.WEB-DL");
        assert_eq!(p.title, "1883");
        assert_eq!(p.year, Some(2021));
    }

    #[test]
    fn latino_t_marker() {
        let p = parse_release_name("La.Casa.Del.Dragon.T2E1.1080p.Latino");
        assert_eq!(p.season, Some(2));
        assert_eq!(p.episode, Some(1));
    }

    #[test]
    fn movie_release_with_bracketed_year() {
        let p = parse_release_name("Movie (2021) 1080p BluRay x264-GROUP");
        assert_eq!(p.title, "Movie");
        assert_eq!(p.year, Some(2021));
        assert_eq!(p.season, None);
    }

    #[test]
    fn spanish_short_words_survive() {
        let p = parse_release_name("La.Casa.de.Papel.S01E01.WEB-DL");
        assert_eq!(p.title, "La Casa de Papel");
    }

    #[test]
    fn series_destination_uses_season_override() {
        let d =
            compute_destination(&roots(), "Show.S01E05.1080p", MediaKind::Series, Some(3)).unwrap();
        assert_eq!(d.folder, "Show/Season 03");
        assert_eq!(d.season, Some(3));
        assert_eq!(d.root.to_string_lossy(), r"H:\Series");
    }

    #[test]
    fn series_destination_falls_back_to_bare_season_marker() {
        let d = compute_destination(&roots(), "Show.S02.1080p.WEB-DL", MediaKind::Series, None)
            .unwrap();
        assert_eq!(d.folder, "Show/Season 02");
    }

    #[test]
    fn series_destination_defaults_to_season_one() {
        // Faithful to the original parser: "Complete" is not in TAG_RE, so it
        // remains part of the title (the TMDB lookup normally fixes the title).
        let d =
            compute_destination(&roots(), "Show.Complete.1080p", MediaKind::Series, None).unwrap();
        assert_eq!(d.folder, "Show Complete/Season 01");
    }

    #[test]
    fn movie_destination_uses_year_and_falls_back_to_destination_folder() {
        let roots = LibraryRoots {
            destination_folder: r"H:\".into(),
            movies_folder: String::new(),
            series_folder: String::new(),
        };
        let d = compute_destination(
            &roots,
            "Inception.2010.1080p.BluRay",
            MediaKind::Movie,
            None,
        )
        .unwrap();
        assert_eq!(d.folder, "Inception (2010)");
        assert_eq!(d.season, None);
    }

    #[test]
    fn missing_destination_is_an_error_not_a_panic() {
        let roots = LibraryRoots::default();
        let err = compute_destination(&roots, "Show.S01E01", MediaKind::Series, None).unwrap_err();
        assert!(matches!(err, AppError::NoDestination));
    }

    #[test]
    fn canonical_meta_wins_over_parsed_title() {
        let meta = CanonicalMeta {
            title: "La casa del dragón".into(),
            year: Some(2022),
        };
        let d = compute_destination_with_meta(
            &roots(),
            "House.of.the.Dragon.S03E01.1080p",
            MediaKind::Series,
            Some(3),
            Some(&meta),
        )
        .unwrap();
        assert_eq!(d.folder, "La casa del dragón (2022)/Season 03");
    }

    #[test]
    fn safe_segment_strips_illegal_and_reserved() {
        assert_eq!(safe_segment("Foo/Bar:Baz?"), "Foo_Bar_Baz_");
        assert_eq!(safe_segment("CON"), "_CON");
        assert_eq!(safe_segment("nul.mkv"), "_nul.mkv");
        assert_eq!(safe_segment("...hidden"), "hidden");
        assert_eq!(safe_segment("   "), "Unknown");
    }

    #[test]
    fn safe_segment_caps_length() {
        let long = "a".repeat(400);
        assert_eq!(safe_segment(&long).chars().count(), MAX_SEGMENT_CHARS);
    }

    #[test]
    fn rename_template_for_episode_and_movie() {
        let (ep, label) =
            rename_template("Dark.S02E03.1080p.WEB-DL", MediaKind::Series, None, "mkv");
        assert_eq!(ep, "Dark.S02E03.mkv");
        assert_eq!(label.as_deref(), Some("S02E03"));

        let meta = CanonicalMeta {
            title: "Dark Matter".into(),
            year: Some(2024),
        };
        let (movie, label) = rename_template(
            "Dark.Matter.2024.1080p",
            MediaKind::Movie,
            Some(&meta),
            "mp4",
        );
        assert_eq!(movie, "Dark Matter (2024).mp4");
        assert_eq!(label, None);
    }

    #[test]
    fn title_tokens_fold_accents_and_drop_stopwords() {
        let tokens = title_tokens("La Casa del Dragón (2022) Season 03");
        assert!(tokens.contains(&"casa".to_string()));
        assert!(tokens.contains(&"dragon".to_string()));
        assert!(!tokens.contains(&"del".to_string()));
    }

    #[test]
    fn video_and_subtitle_detection() {
        assert!(is_video_file("Movie.MKV"));
        assert!(!is_video_file("readme.txt"));
        assert!(is_subtitle_file("x.SRT"));
        assert!(!is_subtitle_file("x.mkv"));
    }
}
