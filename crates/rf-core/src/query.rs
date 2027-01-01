//! HyperSearch 2.0 deterministic query parser (HS-01).
//!
//! Pure, owned query model used by quick search, content search and Collections.
//! Keeps ordinary colons in drive paths and unknown `foo:bar` tokens as literal
//! words, resolves date expressions once per query, reports byte-range
//! diagnostics for recognized malformed operators, and intersects requested
//! roots with granted roots.

use std::ops::Range;
use std::path::{Path, PathBuf};

use chrono::{Datelike, Duration, NaiveDate, TimeZone, Utc};
use serde::{Deserialize, Serialize};

use crate::entry::fold_case;

const DAY_MS: i64 = 86_400_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QueryKind {
    Folder,
    File,
    Image,
    Video,
    Audio,
    Document,
    Archive,
    Program,
    Code,
}

impl QueryKind {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.to_ascii_lowercase().as_str() {
            "folder" | "dir" | "directory" => Some(Self::Folder),
            "file" => Some(Self::File),
            "image" | "img" | "photo" | "picture" => Some(Self::Image),
            "video" | "vid" | "movie" => Some(Self::Video),
            "audio" | "music" | "sound" => Some(Self::Audio),
            "doc" | "document" => Some(Self::Document),
            "archive" | "zip" => Some(Self::Archive),
            "program" | "app" | "exe" => Some(Self::Program),
            "code" | "src" | "source" => Some(Self::Code),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SizeOp {
    Gt,
    Ge,
    Lt,
    Le,
    Eq,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SizeFilter {
    pub op: SizeOp,
    pub bytes: u64,
}

impl SizeFilter {
    pub fn parse(raw: &str) -> Option<Self> {
        let s = raw.trim();
        let (op, rest) = if let Some(r) = s.strip_prefix(">=") {
            (SizeOp::Ge, r)
        } else if let Some(r) = s.strip_prefix("<=") {
            (SizeOp::Le, r)
        } else if let Some(r) = s.strip_prefix('>') {
            (SizeOp::Gt, r)
        } else if let Some(r) = s.strip_prefix('<') {
            (SizeOp::Lt, r)
        } else if let Some(r) = s.strip_prefix('=') {
            (SizeOp::Eq, r)
        } else {
            (SizeOp::Eq, s)
        };
        let rest = rest.trim();
        let num_end = rest.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(rest.len());
        if num_end == 0 {
            return None;
        }
        let value: f64 = rest[..num_end].parse().ok()?;
        if !value.is_finite() || value < 0.0 {
            return None;
        }
        let unit = rest[num_end..].trim().to_ascii_lowercase();
        let mult: f64 = match unit.as_str() {
            "" | "b" => 1.0,
            "k" | "kb" => 1_000.0,
            "kib" => 1_024.0,
            "m" | "mb" => 1_000_000.0,
            "mib" => 1_048_576.0,
            "g" | "gb" => 1_000_000_000.0,
            "gib" => 1_073_741_824.0,
            "t" | "tb" => 1_000_000_000_000.0,
            "tib" => 1_099_511_627_776.0,
            _ => return None,
        };
        Some(Self { op, bytes: (value * mult).round() as u64 })
    }

    pub fn matches(self, size: u64) -> bool {
        match self.op {
            SizeOp::Gt => size > self.bytes,
            SizeOp::Ge => size >= self.bytes,
            SizeOp::Lt => size < self.bytes,
            SizeOp::Le => size <= self.bytes,
            SizeOp::Eq => size == self.bytes,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DateField {
    Modified,
    Created,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DateFilter {
    pub field: DateField,
    /// Inclusive lower bound in Unix milliseconds.
    pub after_ms: Option<i64>,
    /// Exclusive upper bound in Unix milliseconds.
    pub before_ms: Option<i64>,
}

impl DateFilter {
    pub fn matches(self, ts_ms: i64) -> bool {
        if self.after_ms.is_some_and(|a| ts_ms < a) {
            return false;
        }
        if self.before_ms.is_some_and(|b| ts_ms >= b) {
            return false;
        }
        true
    }
}

/// Diagnostic produced for a recognized operator with a malformed value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueryDiagnostic {
    /// Byte range inside the original query string.
    pub range: Range<usize>,
    pub message: String,
    pub suggestion: Option<String>,
}

/// Parsed, owned search query.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Query {
    pub raw: String,
    pub words: Vec<String>,
    pub phrases: Vec<String>,
    pub extensions: Vec<String>,
    pub excluded_extensions: Vec<String>,
    pub kinds: Vec<QueryKind>,
    pub folders_only: bool,
    pub size_filters: Vec<SizeFilter>,
    pub date_filters: Vec<DateFilter>,
    pub roots: Vec<String>,
    pub content_terms: Vec<String>,
    pub ocr_terms: Vec<String>,
    pub diagnostics: Vec<QueryDiagnostic>,
}

struct Token {
    text: String,
    range: Range<usize>,
    quoted: bool,
    unclosed: bool,
}

fn tokenize(input: &str) -> Vec<Token> {
    let bytes = input.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        while i < bytes.len() && input[i..].chars().next().is_some_and(char::is_whitespace) {
            i += input[i..].chars().next().unwrap().len_utf8();
        }
        if i >= bytes.len() {
            break;
        }
        let start = i;
        if bytes[i] == b'"' {
            i += 1;
            let content_start = i;
            let mut closed = false;
            while i < bytes.len() {
                if bytes[i] == b'"' {
                    closed = true;
                    break;
                }
                i += input[i..].chars().next().unwrap().len_utf8();
            }
            let text = input[content_start..i].to_string();
            if closed {
                i += 1;
            }
            out.push(Token { text, range: start..i, quoted: true, unclosed: !closed });
            continue;
        }
        let mut text = String::new();
        let mut unclosed = false;
        while i < bytes.len() {
            let ch = input[i..].chars().next().unwrap();
            if ch.is_whitespace() {
                break;
            }
            if ch == '"' {
                // Quoted value attached to an operator, e.g. content:"mutual exclusion".
                i += 1;
                let mut closed = false;
                while i < bytes.len() {
                    if bytes[i] == b'"' {
                        closed = true;
                        i += 1;
                        break;
                    }
                    let inner = input[i..].chars().next().unwrap();
                    text.push(inner);
                    i += inner.len_utf8();
                }
                if !closed {
                    unclosed = true;
                }
                continue;
            }
            text.push(ch);
            i += ch.len_utf8();
        }
        out.push(Token { text, range: start..i, quoted: false, unclosed });
    }
    out
}

fn is_drive_path(token: &str) -> bool {
    let b = token.as_bytes();
    b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b.len() == 2 || b[2] == b'\\' || b[2] == b'/')
}

fn day_start_ms(date: NaiveDate) -> Option<i64> {
    date.and_hms_opt(0, 0, 0).map(|dt| Utc.from_utc_datetime(&dt).timestamp_millis())
}

fn parse_date_value(raw: &str, now_ms: i64) -> Option<(Option<i64>, Option<i64>)> {
    let today = chrono::DateTime::from_timestamp_millis(now_ms)?.date_naive();
    let lower = raw.trim().to_ascii_lowercase();
    match lower.as_str() {
        "today" => {
            let a = day_start_ms(today)?;
            return Some((Some(a), Some(a + DAY_MS)));
        }
        "yesterday" => {
            let d = today - Duration::days(1);
            let a = day_start_ms(d)?;
            return Some((Some(a), Some(a + DAY_MS)));
        }
        "thisweek" | "week" => {
            let offset = today.weekday().num_days_from_monday() as i64;
            let a = day_start_ms(today - Duration::days(offset))?;
            return Some((Some(a), Some(a + 7 * DAY_MS)));
        }
        "thismonth" | "month" => {
            let first = NaiveDate::from_ymd_opt(today.year(), today.month(), 1)?;
            let next = if today.month() == 12 {
                NaiveDate::from_ymd_opt(today.year() + 1, 1, 1)?
            } else {
                NaiveDate::from_ymd_opt(today.year(), today.month() + 1, 1)?
            };
            return Some((Some(day_start_ms(first)?), Some(day_start_ms(next)?)));
        }
        "thisyear" | "year" => {
            let first = NaiveDate::from_ymd_opt(today.year(), 1, 1)?;
            let next = NaiveDate::from_ymd_opt(today.year() + 1, 1, 1)?;
            return Some((Some(day_start_ms(first)?), Some(day_start_ms(next)?)));
        }
        _ => {}
    }
    if let Some((start, end)) = raw.split_once("..") {
        let a = if start.trim().is_empty() { None } else { Some(day_start_ms(NaiveDate::parse_from_str(start.trim(), "%Y-%m-%d").ok()?)?) };
        let b = if end.trim().is_empty() {
            None
        } else {
            Some(day_start_ms(NaiveDate::parse_from_str(end.trim(), "%Y-%m-%d").ok()?)? + DAY_MS)
        };
        if a.is_none() && b.is_none() {
            return None;
        }
        return Some((a, b));
    }
    if let Some(rest) = raw.strip_prefix(">=") {
        return Some((Some(day_start_ms(NaiveDate::parse_from_str(rest.trim(), "%Y-%m-%d").ok()?)?), None));
    }
    if let Some(rest) = raw.strip_prefix('>') {
        return Some((Some(day_start_ms(NaiveDate::parse_from_str(rest.trim(), "%Y-%m-%d").ok()?)? + DAY_MS), None));
    }
    if let Some(rest) = raw.strip_prefix("<=") {
        return Some((None, Some(day_start_ms(NaiveDate::parse_from_str(rest.trim(), "%Y-%m-%d").ok()?)? + DAY_MS)));
    }
    if let Some(rest) = raw.strip_prefix('<') {
        return Some((None, Some(day_start_ms(NaiveDate::parse_from_str(rest.trim(), "%Y-%m-%d").ok()?)?)));
    }
    let d = NaiveDate::parse_from_str(raw.trim(), "%Y-%m-%d").ok()?;
    let a = day_start_ms(d)?;
    Some((Some(a), Some(a + DAY_MS)))
}

fn clean_ext_token(raw: &str) -> String {
    fold_case(raw.trim().trim_start_matches(['*', '.']))
}

impl Query {
    /// Parses `input` deterministically, resolving relative date expressions
    /// once against `now_ms`.
    pub fn parse(input: &str, now_ms: i64) -> Self {
        let mut q = Self { raw: input.to_string(), ..Self::default() };
        for tok in tokenize(input) {
            if tok.unclosed {
                q.diagnostics.push(QueryDiagnostic {
                    range: tok.range.clone(),
                    message: "Unclosed quote".into(),
                    suggestion: Some("Add a closing '\"'".into()),
                });
            }
            if tok.quoted {
                if !tok.text.is_empty() {
                    q.phrases.push(tok.text);
                }
                continue;
            }
            if is_drive_path(&tok.text) {
                q.words.push(tok.text);
                continue;
            }
            let (negated, body) = match tok.text.strip_prefix('-') {
                Some(rest) if rest.contains(':') => (true, rest),
                _ => (false, tok.text.as_str()),
            };
            let Some((op, val)) = body.split_once(':') else {
                q.words.push(tok.text);
                continue;
            };
            match op.to_ascii_lowercase().as_str() {
                "ext" => {
                    let clean_list: Vec<String> = val
                        .trim_start_matches('=')
                        .split([',', ';'])
                        .map(clean_ext_token)
                        .filter(|e| !e.is_empty() && e.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.'))
                        .collect();
                    if clean_list.is_empty() {
                        q.diagnostics.push(QueryDiagnostic {
                            range: tok.range,
                            message: "Missing or invalid file extension".into(),
                            suggestion: Some("ext:pdf".into()),
                        });
                    } else {
                        let target = if negated { &mut q.excluded_extensions } else { &mut q.extensions };
                        for ext in clean_list {
                            if !target.contains(&ext) {
                                target.push(ext);
                            }
                        }
                    }
                }
                "kind" => {
                    if let Some(kind) = QueryKind::parse(val) {
                        if kind == QueryKind::Folder {
                            q.folders_only = true;
                        }
                        if !q.kinds.contains(&kind) {
                            q.kinds.push(kind);
                        }
                    } else {
                        q.diagnostics.push(QueryDiagnostic {
                            range: tok.range,
                            message: format!("Unknown kind '{val}'"),
                            suggestion: Some("kind:pdf, kind:image, kind:folder".into()),
                        });
                    }
                }
                "size" => match SizeFilter::parse(val) {
                    Some(sf) => q.size_filters.push(sf),
                    None => q.diagnostics.push(QueryDiagnostic {
                        range: tok.range,
                        message: format!("Invalid size '{val}'"),
                        suggestion: Some("size:>1MB".into()),
                    }),
                },
                "date" | "modified" | "created" => {
                    let field = if op.eq_ignore_ascii_case("created") { DateField::Created } else { DateField::Modified };
                    match parse_date_value(val, now_ms) {
                        Some((after_ms, before_ms)) => q.date_filters.push(DateFilter { field, after_ms, before_ms }),
                        None => q.diagnostics.push(QueryDiagnostic {
                            range: tok.range,
                            message: format!("Invalid date '{val}'"),
                            suggestion: Some("date:today or date:2026-01-01..2026-12-31".into()),
                        }),
                    }
                }
                "root" | "in" => {
                    if val.trim().is_empty() {
                        q.diagnostics.push(QueryDiagnostic {
                            range: tok.range,
                            message: "Missing root folder".into(),
                            suggestion: Some("root:C:\\Docs".into()),
                        });
                    } else {
                        q.roots.push(val.to_string());
                    }
                }
                "content" => {
                    if val.trim().is_empty() {
                        q.diagnostics.push(QueryDiagnostic {
                            range: tok.range,
                            message: "Missing content text".into(),
                            suggestion: Some("content:\"search phrase\"".into()),
                        });
                    } else {
                        q.content_terms.push(val.to_string());
                    }
                }
                "ocr" | "text" => {
                    if val.trim().is_empty() {
                        q.diagnostics.push(QueryDiagnostic {
                            range: tok.range,
                            message: "Missing text to search".into(),
                            suggestion: Some("text:invoice".into()),
                        });
                    } else {
                        q.ocr_terms.push(val.to_string());
                    }
                }
                _ => {
                    // Unknown prefixes such as "time:10:30" stay literal words.
                    q.words.push(tok.text);
                }
            }
        }
        q
    }

    /// Compatible with the legacy quick-search `FileFilters::active` check.
    pub fn active_file_filters(&self) -> bool {
        self.folders_only || !self.extensions.is_empty()
    }

    /// Returns whether this query explicitly requires content or OCR evidence.
    /// Name-only matches must never satisfy a query where this returns `true`.
    pub fn requires_content_evidence(&self) -> bool {
        !self.content_terms.is_empty() || !self.ocr_terms.is_empty()
    }

    /// Joined non-operator words, matching legacy `FileFilters::words`.
    pub fn words_text(&self) -> String {
        self.words.join(" ")
    }

    /// Intersects requested `root:` values with the user's granted roots.
    /// If no root was requested, all granted roots apply.
    pub fn effective_roots(&self, granted: &[PathBuf]) -> Vec<PathBuf> {
        if self.roots.is_empty() {
            return granted.to_vec();
        }
        let norm = |p: &Path| fold_case(&p.to_string_lossy().replace('/', "\\")).trim_end_matches('\\').to_string();
        let requested: Vec<String> = self.roots.iter().map(|r| norm(Path::new(r))).collect();
        granted
            .iter()
            .filter(|g| {
                let gn = norm(g);
                requested.iter().any(|r| r == &gn || r.starts_with(&format!("{gn}\\")) || gn.starts_with(&format!("{r}\\")))
            })
            .cloned()
            .collect()
    }

    /// Matches a file name against `ext:` and `-ext:` filters.
    pub fn matches_name(&self, name: &str) -> bool {
        if self.extensions.is_empty() && self.excluded_extensions.is_empty() {
            return true;
        }
        let name_lower = fold_case(name);
        let matches_any = |list: &[String]| {
            list.iter().any(|wanted| {
                if wanted.contains('.') {
                    name_lower.strip_suffix(wanted.as_str()).and_then(|s| s.strip_suffix('.')).is_some_and(|s| !s.is_empty())
                } else {
                    match name.rsplit_once('.') {
                        Some((stem, ext)) if !stem.is_empty() => fold_case(ext) == *wanted,
                        _ => false,
                    }
                }
            })
        };
        if matches_any(&self.excluded_extensions) {
            return false;
        }
        self.extensions.is_empty() || matches_any(&self.extensions)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_767_225_600_000; // 2026-01-01 00:00:00 UTC

    #[test]
    fn parses_legacy_and_extended_operators_together() {
        let q = Query::parse(r#"ext:pdf semaphore content:"mutual exclusion" kind:image text:invoice size:>1MB date:2026-01-01"#, NOW);
        assert!(q.diagnostics.is_empty(), "{:?}", q.diagnostics);
        assert_eq!(q.extensions, ["pdf"]);
        assert_eq!(q.words, ["semaphore"]);
        assert_eq!(q.content_terms, ["mutual exclusion"]);
        assert_eq!(q.kinds, [QueryKind::Image]);
        assert_eq!(q.ocr_terms, ["invoice"]);
        assert_eq!(q.size_filters, [SizeFilter { op: SizeOp::Gt, bytes: 1_000_000 }]);
        assert_eq!(q.date_filters.len(), 1);
        assert!(q.requires_content_evidence());
        assert!(q.matches_name("notes.PDF"));
        assert!(!q.matches_name("notes.pdf.bak"));
    }

    #[test]
    fn preserves_drive_paths_and_unknown_prefixes_as_literals() {
        let q = Query::parse(r#"C:\Work\report.pdf time: 10:30 foo:bar"#, NOW);
        assert!(q.diagnostics.is_empty());
        assert!(!q.active_file_filters());
        assert_eq!(q.words, [r"C:\Work\report.pdf", "time:", "10:30", "foo:bar"]);
    }

    #[test]
    fn malformed_known_operators_produce_range_diagnostics() {
        let input = "ext: size:wat date:nope kind:alien";
        let q = Query::parse(input, NOW);
        assert_eq!(q.diagnostics.len(), 4, "{:?}", q.diagnostics);
        for d in &q.diagnostics {
            assert!(!input[d.range.clone()].is_empty());
            assert!(d.suggestion.is_some());
        }
    }

    #[test]
    fn requested_roots_are_intersected_with_granted_roots() {
        let q = Query::parse(r#"root:D:\Secrets root:C:\Docs\Uni"#, NOW);
        let granted = [PathBuf::from(r"C:\Docs"), PathBuf::from(r"E:\Photos")];
        assert_eq!(q.effective_roots(&granted), [PathBuf::from(r"C:\Docs")]);
    }

    #[test]
    fn date_boundaries_resolve_once_against_now_ms() {
        let q = Query::parse("date:2026-01-01..2026-01-02", NOW);
        let df = q.date_filters[0];
        assert!(!df.matches(NOW - 1));
        assert!(df.matches(NOW));
        assert!(df.matches(NOW + 2 * DAY_MS - 1));
        assert!(!df.matches(NOW + 2 * DAY_MS));
    }
}
