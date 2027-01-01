//! EasyHealth: integrity evidence model and bounded SHA-256 manifest parser
//! (EH-01..EH-04). Keeps "archive decoded" strictly distinct from matching a
//! trusted digest manifest.

use std::collections::BTreeMap;
use std::path::{Component, Path};

use serde::{Deserialize, Serialize};

pub const MAX_MANIFEST_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HealthState {
    Verified,
    Mismatch,
    Unreadable,
    Missing,
    Incomplete,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VerifyMethod {
    Sha256Manifest,
    ArchiveDecodeOnly,
    ShortcutTarget,
    MetadataOnly,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthResult {
    pub rel_path: String,
    pub expected: Option<String>,
    pub observed: Option<String>,
    pub method: VerifyMethod,
    pub timestamp_ms: i64,
    pub state: HealthState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManifestError {
    TooLarge,
    InvalidLine(usize),
    InvalidDigest(usize),
    UnsafePath(usize),
    ConflictingDuplicate(String),
}

fn is_valid_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn sanitize_rel_path(raw: &str) -> Option<String> {
    let raw = raw.trim().trim_start_matches('*');
    if raw.is_empty() || raw.starts_with(['/', '\\']) {
        return None;
    }
    let mut parts = Vec::new();
    for c in Path::new(raw).components() {
        match c {
            Component::Normal(n) => parts.push(n.to_string_lossy().into_owned()),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// Parses a bounded `sha256sum`-style manifest (`<64-hex>  <relative-path>`).
/// Rejects absolute paths, parent traversal (`..`), and conflicting duplicates.
pub fn parse_sha256_manifest(text: &str) -> Result<BTreeMap<String, String>, ManifestError> {
    if text.len() > MAX_MANIFEST_BYTES {
        return Err(ManifestError::TooLarge);
    }
    let mut out = BTreeMap::new();
    for (idx, line) in text.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.splitn(2, |c: char| c.is_ascii_whitespace());
        let Some(hash) = parts.next() else {
            return Err(ManifestError::InvalidLine(idx + 1));
        };
        let Some(raw_path) = parts.next() else {
            return Err(ManifestError::InvalidLine(idx + 1));
        };
        if !is_valid_sha256_hex(hash) {
            return Err(ManifestError::InvalidDigest(idx + 1));
        }
        let Some(rel) = sanitize_rel_path(raw_path) else {
            return Err(ManifestError::UnsafePath(idx + 1));
        };
        let lower = hash.to_ascii_lowercase();
        if let Some(prev) = out.insert(rel.clone(), lower.clone())
            && prev != lower
        {
            return Err(ManifestError::ConflictingDuplicate(rel));
        }
    }
    Ok(out)
}

/// Evaluates an observed SHA-256 digest against a trusted manifest expectation.
pub fn compare_digest(rel_path: impl Into<String>, expected: Option<&str>, observed: Option<&str>, timestamp_ms: i64) -> HealthResult {
    let state = match (expected, observed) {
        (Some(e), Some(o)) if e.eq_ignore_ascii_case(o) => HealthState::Verified,
        (Some(_), Some(_)) => HealthState::Mismatch,
        (Some(_), None) => HealthState::Missing,
        (None, _) => HealthState::Unknown,
    };
    HealthResult {
        rel_path: rel_path.into(),
        expected: expected.map(str::to_ascii_lowercase),
        observed: observed.map(str::to_ascii_lowercase),
        method: VerifyMethod::Sha256Manifest,
        timestamp_ms,
        state,
    }
}

/// Labels an archive decode check separately from a trusted manifest match.
pub fn archive_decode_result(rel_path: impl Into<String>, decoded_ok: bool, timestamp_ms: i64) -> HealthResult {
    HealthResult {
        rel_path: rel_path.into(),
        expected: None,
        observed: None,
        method: VerifyMethod::ArchiveDecodeOnly,
        timestamp_ms,
        // Without a trusted manifest digest, a successful decode cannot prove content authenticity.
        state: if decoded_ok { HealthState::Unknown } else { HealthState::Mismatch },
    }
}

/// Evaluates whether a shortcut target exists without executing it (EH-03).
pub fn shortcut_check_result(rel_path: impl Into<String>, target_exists: bool, timestamp_ms: i64) -> HealthResult {
    HealthResult {
        rel_path: rel_path.into(),
        expected: None,
        observed: None,
        method: VerifyMethod::ShortcutTarget,
        timestamp_ms,
        state: if target_exists { HealthState::Verified } else { HealthState::Missing },
    }
}

/// Privacy-safe aggregate summary for redacted integrity exports (EH-04).
/// Contains only counts — never file paths or digests.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RedactedHealthSummary {
    pub total: usize,
    pub verified: usize,
    pub mismatch: usize,
    pub unreadable: usize,
    pub missing: usize,
    pub incomplete: usize,
    pub unknown: usize,
    pub by_method: BTreeMap<String, usize>,
}

pub fn summarize_redacted(results: &[HealthResult]) -> RedactedHealthSummary {
    let mut s = RedactedHealthSummary { total: results.len(), ..Default::default() };
    for r in results {
        match r.state {
            HealthState::Verified => s.verified += 1,
            HealthState::Mismatch => s.mismatch += 1,
            HealthState::Unreadable => s.unreadable += 1,
            HealthState::Missing => s.missing += 1,
            HealthState::Incomplete => s.incomplete += 1,
            HealthState::Unknown => s.unknown += 1,
        }
        let key = serde_json::to_value(r.method).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default();
        *s.by_method.entry(key).or_insert(0) += 1;
    }
    s
}

pub fn export_redacted_json(results: &[HealthResult]) -> std::io::Result<String> {
    serde_json::to_string_pretty(&summarize_redacted(results)).map_err(std::io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;

    const H1: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const H2: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    #[test]
    fn manifest_parser_accepts_valid_entries_and_rejects_traversal_and_conflicts() {
        let ok = parse_sha256_manifest(&format!("{H1}  docs/report.pdf\n{H2} *notes.txt\n")).unwrap();
        assert_eq!(ok.len(), 2);
        assert_eq!(ok.get("docs/report.pdf").map(String::as_str), Some(H1));

        assert_eq!(parse_sha256_manifest(&format!("{H1}  ../evil.txt\n")), Err(ManifestError::UnsafePath(1)));
        assert_eq!(parse_sha256_manifest(&format!("{H1}  /etc/passwd\n")), Err(ManifestError::UnsafePath(1)));
        assert_eq!(parse_sha256_manifest(&format!("{H1}  a.txt\n{H2}  a.txt\n")), Err(ManifestError::ConflictingDuplicate("a.txt".into())));
    }

    #[test]
    fn digest_comparison_and_archive_decode_keep_trust_states_distinct() {
        assert_eq!(compare_digest("a.txt", Some(H1), Some(H1), 1).state, HealthState::Verified);
        assert_eq!(compare_digest("a.txt", Some(H1), Some(H2), 1).state, HealthState::Mismatch);
        assert_eq!(compare_digest("a.txt", Some(H1), None, 1).state, HealthState::Missing);
        assert_eq!(compare_digest("a.txt", None, Some(H1), 1).state, HealthState::Unknown);
        assert_eq!(archive_decode_result("pkg.zip", true, 1).state, HealthState::Unknown);
        assert_eq!(archive_decode_result("pkg.zip", true, 1).method, VerifyMethod::ArchiveDecodeOnly);
        assert_eq!(shortcut_check_result("app.lnk", false, 1).state, HealthState::Missing);
        assert_eq!(shortcut_check_result("app.lnk", true, 1).state, HealthState::Verified);
    }

    #[test]
    fn redacted_health_export_contains_counts_only_without_paths_or_digests() {
        let results = [
            compare_digest("private/report.pdf", Some(H1), Some(H1), 1),
            compare_digest("private/key.bin", Some(H1), Some(H2), 2),
            archive_decode_result("bundle.zip", true, 3),
        ];
        let json = export_redacted_json(&results).unwrap();
        assert!(!json.contains("report.pdf"));
        assert!(!json.contains("key.bin"));
        assert!(!json.contains(H1));
        assert!(!json.contains(H2));
        let s = summarize_redacted(&results);
        assert_eq!((s.total, s.verified, s.mismatch, s.unknown), (3, 1, 1, 1));
    }
}
