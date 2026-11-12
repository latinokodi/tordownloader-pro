//! Shared parsing helpers (sizes, hashes, magnets, labels, HTML entities).
//!
//! The torrent sources (Comet, Torrentio) and the release-name parser render
//! these values slightly differently; these functions are the small, well-tested
//! layer they share.

use once_cell::sync::Lazy;
use regex::Regex;

static HASH_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)(?:urn:btih:)?\b([a-f0-9]{40}|[a-z2-7]{32})\b").expect("hash regex")
});
static SIZE_RE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)(\d+(?:[.,]\d+)?)\s*(b|bytes|kb|kib|mb|mib|gb|gib|tb|tib)\b")
        .expect("size regex")
});
static TAG_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"<[^>]*>").expect("tag regex"));
static SPACE_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r"\s+").expect("space regex"));

/// Parse a human size (`1.4 GB`, `1,4 GiB`, `800 MB`) into bytes.
pub fn parse_size(text: &str) -> Option<u64> {
    let cleaned = text.replace('\u{a0}', " ").replace(',', ".");
    let captures = SIZE_RE.captures(&cleaned)?;
    let value: f64 = captures.get(1)?.as_str().parse().ok()?;
    let unit = captures.get(2)?.as_str().to_ascii_lowercase();
    let multiplier = match unit.as_str() {
        "b" | "bytes" => 1.0,
        "kb" | "kib" => 1024.0,
        "mb" | "mib" => 1024.0 * 1024.0,
        "gb" | "gib" => 1024.0 * 1024.0 * 1024.0,
        "tb" | "tib" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    let bytes = value * multiplier;
    if bytes <= 0.0 || bytes > u64::MAX as f64 {
        return None;
    }
    Some(bytes.round() as u64)
}

/// Extract an info hash from a magnet URI (or a bare hash / bare base32 hash).
///
/// Returns lowercase hex, converting 32-character base32 hashes (which several
/// sites still emit) into the canonical 40-character form.
pub fn extract_hash(text: &str) -> Option<String> {
    let captures = HASH_RE.captures(text)?;
    let raw = captures.get(1)?.as_str().to_ascii_lowercase();
    if raw.len() == 40 {
        return Some(raw);
    }
    base32_to_hex(&raw)
}

/// Build a `magnet:` URI from an info hash and a display name.
pub fn magnet_from_hash(hash: &str, name: &str) -> Option<String> {
    let hash = extract_hash(hash).or_else(|| {
        let trimmed = hash.trim().to_ascii_lowercase();
        (trimmed.len() == 40 || trimmed.len() == 32).then_some(trimmed)
    })?;
    let mut magnet = format!("magnet:?xt=urn:btih:{hash}");
    let name = name.trim();
    if !name.is_empty() {
        magnet.push_str("&dn=");
        magnet.push_str(&urlencoding::encode(name));
    }
    Some(magnet)
}

/// Decode RFC 4648 base32 (no padding) into a 40-character hex string.
fn base32_to_hex(base32: &str) -> Option<String> {
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz234567";
    let mut bits: u64 = 0;
    let mut bit_count: u32 = 0;
    let mut bytes: Vec<u8> = Vec::with_capacity(20);
    for character in base32.bytes() {
        let value = ALPHABET
            .iter()
            .position(|candidate| *candidate == character)? as u64;
        bits = (bits << 5) | value;
        bit_count += 5;
        if bit_count >= 8 {
            bit_count -= 8;
            bytes.push(((bits >> bit_count) & 0xff) as u8);
        }
    }
    if bytes.len() != 20 {
        return None;
    }
    Some(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Strip HTML tags, collapse whitespace and decode common entities.
pub fn clean_text(html: &str) -> String {
    let without_tags = TAG_RE.replace_all(html, " ");
    let decoded = decode_entities(&without_tags);
    SPACE_RE.replace_all(&decoded, " ").trim().to_string()
}

/// Decode the HTML entities the supported sites actually use.
pub fn decode_entities(text: &str) -> String {
    text.replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ")
        .replace("&#x2F;", "/")
        .replace("&#47;", "/")
}

/// Parse a seed/peer counter (`1,234` or `1 234`).
pub fn parse_count(text: &str) -> Option<u32> {
    let digits: String = text
        .chars()
        .filter(|character| character.is_ascii_digit())
        .collect();
    if digits.is_empty() {
        return None;
    }
    digits.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_size_formats_the_sites_use() {
        assert_eq!(parse_size("1.4 GB"), Some(1_503_238_554));
        assert_eq!(parse_size("1,4 GiB"), Some(1_503_238_554));
        assert_eq!(parse_size("800.5 MB"), Some(839_385_088));
        assert_eq!(parse_size("120 KB"), Some(122_880));
        assert_eq!(parse_size("N/A"), None);
        assert_eq!(parse_size(""), None);
    }

    #[test]
    fn extracts_hex_and_base32_hashes() {
        let hex = "7297b0044eff44f2d8b89da893536ad7beed8e02";
        assert_eq!(
            extract_hash(&format!("magnet:?xt=urn:btih:{hex}")).as_deref(),
            Some(hex)
        );
        assert_eq!(
            extract_hash(&format!("urn:btih:{}", hex.to_uppercase())).as_deref(),
            Some(hex)
        );
        // 32-character base32 of the same 20 bytes decodes to the same hex.
        let base32 = "okl3abco75cpfwfytwujgu3k267o3dqc";
        assert_eq!(extract_hash(base32).as_deref(), Some(hex));
        assert_eq!(extract_hash("no hash here"), None);
    }

    #[test]
    fn builds_magnets_with_an_encoded_name() {
        let hash = "7297b0044eff44f2d8b89da893536ad7beed8e02";
        let magnet = magnet_from_hash(hash, "Movie 2024 1080p").expect("magnet");
        assert!(magnet.starts_with("magnet:?xt=urn:btih:7297"));
        assert!(magnet.contains("&dn=Movie%202024%201080p"));
    }

    #[test]
    fn cleans_html_and_entities() {
        assert_eq!(
            clean_text("<b>Hello</b>&nbsp;&amp;  world"),
            "Hello & world"
        );
        assert_eq!(parse_count("1,234"), Some(1234));
    }
}
