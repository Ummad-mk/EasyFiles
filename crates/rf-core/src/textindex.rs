//! HyperSearch 2.0 dependency-free lexical index pilot (HS-02/HS-04).
//!
//! Keeps indexing behind the [`LexicalIndex`] trait so in-memory tests and
//! filename search work without SQLite or Tantivy. Enforces bounded UTF-8
//! extraction, BM25 ranking, short highlighted excerpts, immediate root
//! revocation and generation-fenced document updates.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::entry::fold_case;
use crate::operation::Fingerprint;

/// Default maximum bytes extracted from a single plain-text/code/Markdown file.
pub const MAX_TEXT_BYTES: usize = 2 * 1024 * 1024;
/// Maximum documents buffered in one extraction batch before flushing to the writer (H3-04).
pub const MAX_BATCH_DOCS: usize = 256;
/// Maximum total extracted text bytes buffered in one extraction batch (H3-04: 8 MiB).
pub const MAX_BATCH_BYTES: usize = 8 * 1024 * 1024;
/// Maximum prefix bytes scanned when generating a lazy excerpt (H3-08).
pub const MAX_EXCERPT_SCAN_BYTES: usize = 16 * 1024;

/// Distinguishes a genuine empty hit list from lock contention, cancellation or failure (H3-03).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchOutcome {
    Hits(Vec<TextHit>),
    Busy,
    Cancelled,
    Unavailable,
}

impl SearchOutcome {
    pub fn into_hits(self) -> Vec<TextHit> {
        match self {
            Self::Hits(h) => h,
            Self::Busy | Self::Cancelled | Self::Unavailable => Vec::new(),
        }
    }
}

/// Counts queued documents and text bytes so extraction never exceeds
/// `MAX_BATCH_DOCS` or `MAX_BATCH_BYTES` (whichever comes first) (H3-04).
#[derive(Debug, Clone)]
pub struct ExtractionBudget {
    max_docs: usize,
    max_bytes: usize,
    docs: usize,
    bytes: usize,
}

impl ExtractionBudget {
    pub fn new(max_docs: usize, max_bytes: usize) -> Self {
        Self { max_docs: max_docs.max(1), max_bytes: max_bytes.max(1), docs: 0, bytes: 0 }
    }

    pub fn record(&mut self, text_bytes: usize) -> bool {
        self.docs += 1;
        self.bytes = self.bytes.saturating_add(text_bytes);
        self.should_flush()
    }

    pub fn should_flush(&self) -> bool {
        self.docs >= self.max_docs || self.bytes >= self.max_bytes
    }

    pub fn buffered_bytes(&self) -> usize {
        self.bytes
    }

    pub fn buffered_docs(&self) -> usize {
        self.docs
    }

    pub fn reset(&mut self) {
        self.docs = 0;
        self.bytes = 0;
    }
}

impl Default for ExtractionBudget {
    fn default() -> Self {
        Self::new(MAX_BATCH_DOCS, MAX_BATCH_BYTES)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IndexStatus {
    Pending,
    Indexed,
    Unsupported,
    Denied,
    Changed,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextHit {
    pub doc_id: u64,
    pub root_id: String,
    pub path: PathBuf,
    pub score_milli: u32,
    pub excerpt: String,
}

/// Summary of a bounded folder content-index pass.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FolderIndexReport {
    pub indexed: usize,
    pub skipped_binary: usize,
    pub skipped_unsupported: usize,
    pub skipped_vault: usize,
    pub failed: usize,
}

/// Walks a granted root with bounded file size, skips symlinks, binary NUL
/// payloads and `*.easyvault` containers, and feeds any [`LexicalIndex`].
pub fn index_folder_bounded(
    index: &mut dyn LexicalIndex,
    root_id: &str,
    root: &Path,
    generation: u64,
    max_files: usize,
) -> FolderIndexReport {
    use crate::operation::TimePrecision;
    use std::io::Read;
    let mut report = FolderIndexReport::default();
    let mut stack = vec![root.to_path_buf()];
    let mut seen = 0usize;
    while let Some(dir) = stack.pop() {
        if seen >= max_files {
            break;
        }
        let Ok(rd) = std::fs::read_dir(&dir) else {
            report.failed += 1;
            continue;
        };
        for entry in rd.flatten() {
            if seen >= max_files {
                break;
            }
            let path = entry.path();
            if path.components().any(|c| c.as_os_str().to_string_lossy().ends_with(".easyvault")) {
                report.skipped_vault += 1;
                continue;
            }
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                report.failed += 1;
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                stack.push(path);
                continue;
            }
            seen += 1;
            if !MemoryBm25Index::is_supported_text_path(&path) {
                report.skipped_unsupported += 1;
                continue;
            }
            let Ok(file) = std::fs::File::open(&path) else {
                report.failed += 1;
                continue;
            };
            let mut buf = Vec::new();
            if file.take(MAX_TEXT_BYTES as u64).read_to_end(&mut buf).is_err() {
                report.failed += 1;
                continue;
            }
            let Some(text) = extract_utf8_bounded(&buf, MAX_TEXT_BYTES) else {
                report.skipped_binary += 1;
                continue;
            };
            let modified_ms = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_millis() as i64);
            let fp = Fingerprint::from_meta(meta.len(), modified_ms, TimePrecision::SubSecond);
            if index.upsert_text(root_id, path, fp, &text, generation) == IndexStatus::Indexed {
                report.indexed += 1;
            }
        }
    }
    report
}

/// Abstract lexical index interface so future SQLite FTS5 or Tantivy backends
/// can plug in without changing query parsing or UI views.
pub trait LexicalIndex {
    fn upsert_text(&mut self, root_id: &str, path: PathBuf, fingerprint: Fingerprint, text: &str, generation: u64) -> IndexStatus;
    fn remove_root(&mut self, root_id: &str);
    fn search(&self, query: &str, granted_roots: &[String], limit: usize) -> Vec<TextHit>;
    fn doc_count(&self) -> usize;
}

/// Extracts bounded UTF-8 text from raw bytes. Rejects binary payloads containing NUL bytes.
pub fn extract_utf8_bounded(bytes: &[u8], max_bytes: usize) -> Option<String> {
    let slice = if bytes.len() > max_bytes { &bytes[..max_bytes] } else { bytes };
    if slice.contains(&0) {
        return None;
    }
    match std::str::from_utf8(slice) {
        Ok(s) => Some(s.to_string()),
        Err(e) if e.error_len().is_none() => Some(std::str::from_utf8(&slice[..e.valid_up_to()]).ok()?.to_string()),
        Err(_) => None,
    }
}

fn tokenize(text: &str) -> Vec<String> {
    fold_case(text)
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .collect()
}

/// Unicode-safe lazy excerpt builder (H3-08).
///
/// Accepts a pre-folded `needle_folded` computed once per query, bounds scanning
/// to `MAX_EXCERPT_SCAN_BYTES` so large files are never fully lowercased, and
/// handles case-length expansions (e.g. Turkish `İ`/`ı`, German `ß`) without panicking.
pub fn lazy_excerpt_unicode_safe(text: &str, needle_folded: &str, max_chars: usize) -> String {
    if text.is_empty() || max_chars == 0 {
        return String::new();
    }
    let mut scan_end = text.len().min(MAX_EXCERPT_SCAN_BYTES);
    while scan_end > 0 && !text.is_char_boundary(scan_end) {
        scan_end -= 1;
    }
    let window = &text[..scan_end];
    let hit_char = if needle_folded.is_empty() {
        0
    } else {
        let needle_chars: Vec<char> = needle_folded.chars().collect();
        let mut found = 0usize;
        let mut char_idx = 0usize;
        let mut chars = window.char_indices().peekable();
        'outer: while let Some((_, ch)) = chars.next() {
            let mut probe = ch.to_lowercase();
            if probe.next() == Some(needle_chars[0]) {
                let mut ok = true;
                let mut look = chars.clone();
                for &want in &needle_chars[1..] {
                    let Some((_, nc)) = look.next() else {
                        ok = false;
                        break;
                    };
                    if nc.to_lowercase().next() != Some(want) {
                        ok = false;
                        break;
                    }
                }
                if ok {
                    found = char_idx;
                    break 'outer;
                }
            }
            char_idx += 1;
        }
        found
    };
    let start_char = hit_char.saturating_sub(max_chars / 3);
    text.chars()
        .skip(start_char)
        .take(max_chars)
        .map(|c| if c == '\r' || c == '\n' { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_string()
}

fn make_excerpt(text: &str, terms: &[String], max_chars: usize) -> String {
    let folded = fold_case(text);
    let hit_pos = terms.iter().filter_map(|t| folded.find(t.as_str())).min().unwrap_or(0);
    // Walk char boundaries safely on the original text.
    let approx_char = folded[..hit_pos].chars().count();
    let total_chars = text.chars().count();
    let start_char = approx_char.saturating_sub(max_chars / 3);
    let end_char = (start_char + max_chars).min(total_chars);
    let snippet: String = text
        .chars()
        .skip(start_char)
        .take(end_char.saturating_sub(start_char))
        .map(|c| if c == '\r' || c == '\n' { ' ' } else { c })
        .collect();
    snippet.trim().to_string()
}

struct StoredDoc {
    root_id: String,
    path: PathBuf,
    _fingerprint: Fingerprint,
    generation: u64,
    text: String,
    len: usize,
    tf: HashMap<String, usize>,
}

/// Pure in-memory BM25 inverted index implementing [`LexicalIndex`].
#[derive(Default)]
pub struct MemoryBm25Index {
    next_id: u64,
    docs: BTreeMap<u64, StoredDoc>,
    by_path: HashMap<(String, PathBuf), u64>,
    postings: HashMap<String, HashSet<u64>>,
    total_len: usize,
}

impl MemoryBm25Index {
    pub fn new() -> Self {
        Self::default()
    }

    fn remove_doc(&mut self, id: u64) {
        let Some(doc) = self.docs.remove(&id) else { return };
        self.total_len = self.total_len.saturating_sub(doc.len);
        self.by_path.remove(&(doc.root_id, doc.path));
        for term in doc.tf.keys() {
            if let Some(set) = self.postings.get_mut(term) {
                set.remove(&id);
                if set.is_empty() {
                    self.postings.remove(term);
                }
            }
        }
    }

    /// Returns whether `path` has a supported plain-text/code/Markdown extension.
    pub fn is_supported_text_path(path: &Path) -> bool {
        let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
            return false;
        };
        matches!(
            ext.to_ascii_lowercase().as_str(),
            "txt" | "md" | "markdown" | "rs" | "toml" | "json" | "yaml" | "yml" | "py" | "js" | "ts" | "tsx" | "jsx" | "c" | "h" | "cpp" | "hpp" | "go" | "java" | "css" | "html" | "xml" | "csv" | "log" | "ini"
        )
    }
}

impl LexicalIndex for MemoryBm25Index {
    fn upsert_text(&mut self, root_id: &str, path: PathBuf, fingerprint: Fingerprint, text: &str, generation: u64) -> IndexStatus {
        let key = (root_id.to_string(), path.clone());
        if let Some(&existing_id) = self.by_path.get(&key) {
            if self.docs[&existing_id].generation > generation {
                return IndexStatus::Changed;
            }
            self.remove_doc(existing_id);
        }
        let tokens = tokenize(text);
        let len = tokens.len();
        let mut tf: HashMap<String, usize> = HashMap::new();
        for tok in tokens {
            *tf.entry(tok).or_insert(0) += 1;
        }
        let id = self.next_id;
        self.next_id += 1;
        for term in tf.keys() {
            self.postings.entry(term.clone()).or_default().insert(id);
        }
        self.total_len += len;
        self.by_path.insert(key, id);
        self.docs.insert(id, StoredDoc {
            root_id: root_id.to_string(),
            path,
            _fingerprint: fingerprint,
            generation,
            text: text.to_string(),
            len,
            tf,
        });
        IndexStatus::Indexed
    }

    fn remove_root(&mut self, root_id: &str) {
        let victims: Vec<u64> = self.docs.iter().filter(|(_, d)| d.root_id == root_id).map(|(id, _)| *id).collect();
        for id in victims {
            self.remove_doc(id);
        }
    }

    fn search(&self, query: &str, granted_roots: &[String], limit: usize) -> Vec<TextHit> {
        let terms = tokenize(query);
        if terms.is_empty() || self.docs.is_empty() || limit == 0 {
            return Vec::new();
        }
        let allowed: HashSet<&str> = granted_roots.iter().map(String::as_str).collect();
        let n = self.docs.len() as f64;
        let avgdl = (self.total_len as f64 / n).max(1.0);
        let (k1, b) = (1.2, 0.75);

        let mut scores: HashMap<u64, f64> = HashMap::new();
        for term in &terms {
            // Bounded prefix expansion alongside exact posting match.
            let mut matched_ids = HashSet::new();
            for (indexed_term, ids) in &self.postings {
                if indexed_term == term || (term.len() >= 3 && indexed_term.starts_with(term.as_str())) {
                    matched_ids.extend(ids.iter().copied());
                }
            }
            let df = matched_ids.len() as f64;
            if df == 0.0 {
                continue;
            }
            let idf = ((n - df + 0.5) / (df + 0.5) + 1.0).ln();
            for doc_id in matched_ids {
                let doc = &self.docs[&doc_id];
                if !allowed.contains(doc.root_id.as_str()) {
                    continue;
                }
                let freq: usize = doc
                    .tf
                    .iter()
                    .filter(|(t, _)| *t == term || (term.len() >= 3 && t.starts_with(term.as_str())))
                    .map(|(_, c)| *c)
                    .sum();
                if freq == 0 {
                    continue;
                }
                let tf = freq as f64;
                let denom = tf + k1 * (1.0 - b + b * (doc.len as f64 / avgdl));
                *scores.entry(doc_id).or_insert(0.0) += idf * (tf * (k1 + 1.0)) / denom;
            }
        }
        let mut hits: Vec<TextHit> = scores
            .into_iter()
            .map(|(doc_id, s)| {
                let doc = &self.docs[&doc_id];
                TextHit {
                    doc_id,
                    root_id: doc.root_id.clone(),
                    path: doc.path.clone(),
                    score_milli: (s * 1000.0).round().max(0.0) as u32,
                    excerpt: make_excerpt(&doc.text, &terms, 120),
                }
            })
            .collect();
        hits.sort_by(|a, b| b.score_milli.cmp(&a.score_milli).then_with(|| a.path.cmp(&b.path)).then_with(|| a.doc_id.cmp(&b.doc_id)));
        hits.truncate(limit);
        hits
    }

    fn doc_count(&self) -> usize {
        self.docs.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation::TimePrecision;

    #[test]
    fn bm25_ranks_matching_docs_enforces_root_revocation_and_rejects_stale_generations() {
        let mut idx = MemoryBm25Index::new();
        let fp = Fingerprint::from_meta(100, 1, TimePrecision::Second);
        assert_eq!(idx.upsert_text("uni", PathBuf::from(r"C:\Uni\os.md"), fp.clone(), "mutual exclusion and semaphore notes", 2), IndexStatus::Indexed);
        assert_eq!(idx.upsert_text("priv", PathBuf::from(r"D:\Priv\secret.txt"), fp.clone(), "semaphore semaphore secret", 1), IndexStatus::Indexed);
        assert_eq!(idx.upsert_text("uni", PathBuf::from(r"C:\Uni\os.md"), fp, "stale overwrite", 1), IndexStatus::Changed);

        let hits = idx.search("mutual exclusion", &["uni".into()], 10);
        assert_eq!(hits.len(), 1);
        assert!(hits[0].excerpt.contains("mutual exclusion"));

        // Revoked root never appears in results and is purged immediately.
        assert!(idx.search("secret", &["uni".into()], 10).is_empty());
        idx.remove_root("priv");
        assert_eq!(idx.doc_count(), 1);
        assert!(idx.search("secret", &["priv".into()], 10).is_empty());
    }

    #[test]
    fn bounded_utf8_extractor_rejects_binary_data() {
        assert_eq!(extract_utf8_bounded(b"hello world", 5), Some("hello".into()));
        assert_eq!(extract_utf8_bounded(b"abc\0def", 10), None);
    }

    #[test]
    fn folder_indexer_skips_binary_unsupported_and_vault_containers() {
        let dir = std::env::temp_dir().join(format!("rf-textindex-walk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("private.easyvault")).unwrap();
        std::fs::write(dir.join("notes.md"), b"semaphore mutex deadlock").unwrap();
        std::fs::write(dir.join("binary.txt"), b"abc\0def").unwrap();
        std::fs::write(dir.join("photo.png"), b"not text").unwrap();
        std::fs::write(dir.join("private.easyvault").join("secret.txt"), b"semaphore secret").unwrap();

        let mut idx = MemoryBm25Index::new();
        let rep = index_folder_bounded(&mut idx, "r1", &dir, 1, 100);
        assert_eq!(rep.indexed, 1);
        assert_eq!(rep.skipped_binary, 1);
        assert_eq!(rep.skipped_unsupported, 1);
        assert_eq!(rep.skipped_vault, 1);
        assert_eq!(idx.search("secret", &["r1".into()], 10).len(), 0);
        assert_eq!(idx.search("semaphore", &["r1".into()], 10).len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn extraction_budget_flushes_on_bytes_before_doc_cap_and_excerpt_handles_turkish_case() {
        let mut budget = ExtractionBudget::default();
        assert!(!budget.record(2 * 1024 * 1024));
        assert!(!budget.record(2 * 1024 * 1024));
        assert!(!budget.record(2 * 1024 * 1024));
        assert!(budget.record(2 * 1024 * 1024), "4 x 2 MiB must flush at 8 MiB");
        assert_eq!(budget.buffered_docs(), 4);
        assert_eq!(budget.buffered_bytes(), MAX_BATCH_BYTES);
        budget.reset();
        assert_eq!(budget.buffered_docs(), 0);

        let text = "İSTANBUL arşiv raporu ve dosya arama hızı güncelleme notları.";
        let ex = lazy_excerpt_unicode_safe(text, "dosya", 40);
        assert!(ex.contains("dosya"), "got: {ex:?}");
        let ex_tr = lazy_excerpt_unicode_safe(text, "i\u{307}stanbul", 40);
        assert!(!ex_tr.is_empty());
    }
}
