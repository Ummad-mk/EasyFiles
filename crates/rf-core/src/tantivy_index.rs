//! HyperSearch 3.1 Tantivy memory-mapped lexical index backend (`tantivy-index` feature).
//!
//! Improvements over HyperSearch 3.0:
//! - **Exact identifier coverage & zero-alloc fast path** (H31-05): skips identifier
//!   extraction completely when text contains no `_`, preserves literal outer underscores
//!   (`_foo_bar`, `foo_bar_`, `foo__bar`), uses a small-vec-to-HashSet strategy, and emits
//!   an overflow sentinel (`__ef_ident_overflow__`) when >128 distinct identifiers appear
//!   so queries seamlessly fall back to `PhraseQuery` without ever missing #129+.
//! - **Direct single-pass staging** (H31-06): `stage_new_docs` adds documents directly to
//!   the writer without building a duplicate `Vec<TantivyDocument>`.
//! - **Recoverable atomic `doc_id` HWM** (H31-07): `save_hwm()` calls `sync_all()` before
//!   atomic rename and propagates I/O errors instead of ignoring failures.
//! - **Fast-field generation check** (H31-08): `upsert_batch` reads `generation` directly
//!   from the segment `FAST` u64 column (zero docstore decompression) and avoids queueing
//!   a delete when adding the replacement fails.
//! - **Single-shot / filtered collection + no redundant doc loads** (H31-10/H31-11):
//!   unfiltered queries run one `TopDocs::with_limit`, filtered queries refill without
//!   re-processing already-visited offsets, and `search_rows` splits lightweight rows from
//!   lazy excerpt generation.
//! - **Opt-in stage counters** (H31-02): records nanosecond timings and operation counts
//!   without ever logging text, paths or private queries.

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use tantivy::collector::TopDocs;
use tantivy::directory::MmapDirectory;
use tantivy::query::{BooleanQuery, Occur, PhrasePrefixQuery, PhraseQuery, Query as TantivyQuery, TermQuery};
use tantivy::schema::{
    FAST, Field, IndexRecordOption, STORED, STRING, Schema, TextFieldIndexing, TextOptions, Value,
};
use tantivy::store::{Compressor, ZstdCompressor};
use tantivy::{Index, IndexReader, IndexSettings, IndexWriter, ReloadPolicy, TantivyDocument, Term};

use crate::entry::fold_case;
use crate::operation::Fingerprint;
use crate::textindex::{IndexStatus, LexicalIndex, SearchOutcome, TextHit, lazy_excerpt_unicode_safe};

/// Default bounded heap budget for Tantivy indexing (32 MiB).
pub const DEFAULT_WRITER_MEMORY_BYTES: usize = 32 * 1024 * 1024;
/// Default indexing worker threads (single polite background worker on desktop).
pub const DEFAULT_WRITER_THREADS: usize = 1;

const META_FILE: &str = "doc_meta.json";
const MAX_DIRECT_IDENTS: usize = 128;
const SMALL_IDENT_LIMIT: usize = 8;
const IDENT_OVERFLOW_SENTINEL: &str = "\u{1f}ef_ident_overflow";

/// Opt-in privacy-safe per-stage counters (H31-02). Never stores text, paths or queries.
#[derive(Debug, Clone, Default)]
pub struct StageCounters {
    pub bytes_indexed: u64,
    pub ident_extract_us: u64,
    pub doc_build_us: u64,
    pub gen_lookup_us: u64,
    pub add_doc_us: u64,
    pub commit_us: u64,
    pub hwm_save_us: u64,
    pub reload_us: u64,
    pub merge_us: u64,
    pub hwm_load_us: u64,
    pub commits: u64,
    pub reloads: u64,
    pub merges: u64,
    pub gen_lookups: u64,
    pub stale_rejected: u64,
    pub coalesced_dups: u64,
    pub overflow_docs: u64,
}

#[derive(Debug, Clone, Default)]
pub struct QueryCounters {
    pub collect_us: u64,
    pub doc_fetch_us: u64,
    pub excerpt_us: u64,
    pub docs_fetched: u64,
    pub docs_rejected: u64,
    pub pages: u64,
}

#[derive(Clone, Copy)]
struct Fields {
    doc_key: Field,
    doc_id: Field,
    root_id: Field,
    path: Field,
    generation: Field,
    text: Field,
    /// Optional unstored exact-identifier field (H31-05/H3-09).
    ident: Option<Field>,
}

/// Lock-free clonable reader snapshot of a [`TantivyIndex`] (H3-03).
#[derive(Clone)]
pub struct TantivySnapshot {
    reader: IndexReader,
    fields: Fields,
    permission_rev: Arc<AtomicU64>,
}

impl TantivySnapshot {
    pub fn permission_rev(&self) -> u64 {
        self.permission_rev.load(Ordering::Acquire)
    }

    pub fn doc_count(&self) -> usize {
        self.reader.searcher().num_docs() as usize
    }

    /// Returns whether any committed segment holds the identifier-overflow sentinel.
    fn has_ident_overflow(&self) -> bool {
        let Some(ident_field) = self.fields.ident else {
            return false;
        };
        let term = Term::from_field_text(ident_field, IDENT_OVERFLOW_SENTINEL);
        self.reader.searcher().doc_freq(&term).unwrap_or(0) > 0
    }

    fn build_query(&self, raw: &str, granted_roots: &[String]) -> Option<Box<dyn TantivyQuery>> {
        let mut raw_tokens: Vec<(bool, String)> = Vec::new();
        let mut chars = raw.chars().peekable();
        while let Some(&c) = chars.peek() {
            if c.is_whitespace() {
                chars.next();
                continue;
            }
            if c == '"' {
                chars.next();
                let mut phrase = String::new();
                while let Some(inner) = chars.next() {
                    if inner == '"' {
                        break;
                    }
                    phrase.push(inner);
                }
                if !phrase.trim().is_empty() {
                    raw_tokens.push((true, phrase));
                }
                continue;
            }
            let mut buf = String::new();
            while let Some(&inner) = chars.peek() {
                if inner == '"' || inner.is_whitespace() {
                    break;
                }
                buf.push(inner);
                chars.next();
            }
            if !buf.is_empty() {
                raw_tokens.push((false, buf));
            }
        }
        if raw_tokens.is_empty() {
            return None;
        }

        let overflow_present = if raw_tokens.iter().any(|(p, t)| !p && t.contains('_')) {
            self.has_ident_overflow()
        } else {
            false
        };

        let last_idx = raw_tokens.len() - 1;
        let mut must_clauses: Vec<(Occur, Box<dyn TantivyQuery>)> = Vec::new();
        for (idx, (is_phrase, tok_raw)) in raw_tokens.into_iter().enumerate() {
            if is_phrase {
                let terms: Vec<Term> = TantivyIndex::tokenize_simple(&tok_raw)
                    .into_iter()
                    .map(|t| Term::from_field_text(self.fields.text, &t))
                    .collect();
                if terms.len() == 1 {
                    must_clauses.push((
                        Occur::Must,
                        Box::new(TermQuery::new(terms[0].clone(), IndexRecordOption::WithFreqs)),
                    ));
                } else if terms.len() > 1 {
                    must_clauses.push((Occur::Must, Box::new(PhraseQuery::new(terms))));
                }
                continue;
            }

            let has_underscore = tok_raw.contains('_');
            let parts = TantivyIndex::tokenize_simple(&tok_raw);
            if has_underscore && !parts.is_empty() {
                if let Some(ident_field) = self.fields.ident {
                    let ident_key = TantivyIndex::normalize_ident(&tok_raw);
                    if !ident_key.is_empty() {
                        let exact_q: Box<dyn TantivyQuery> = Box::new(TermQuery::new(
                            Term::from_field_text(ident_field, &ident_key),
                            IndexRecordOption::Basic,
                        ));
                        if overflow_present && parts.len() > 1 {
                            // H31-05: guarantee #129+ identifiers in overflow docs are still found.
                            let phrase_terms: Vec<Term> = parts
                                .into_iter()
                                .map(|t| Term::from_field_text(self.fields.text, &t))
                                .collect();
                            let fallback: Box<dyn TantivyQuery> = Box::new(BooleanQuery::new(vec![
                                (
                                    Occur::Must,
                                    Box::new(TermQuery::new(
                                        Term::from_field_text(ident_field, IDENT_OVERFLOW_SENTINEL),
                                        IndexRecordOption::Basic,
                                    )),
                                ),
                                (Occur::Must, Box::new(PhraseQuery::new(phrase_terms))),
                            ]));
                            must_clauses.push((
                                Occur::Must,
                                Box::new(BooleanQuery::new(vec![
                                    (Occur::Should, exact_q),
                                    (Occur::Should, fallback),
                                ])),
                            ));
                        } else {
                            must_clauses.push((Occur::Must, exact_q));
                        }
                        continue;
                    }
                }
                if parts.len() > 1 {
                    let terms: Vec<Term> = parts
                        .into_iter()
                        .map(|t| Term::from_field_text(self.fields.text, &t))
                        .collect();
                    must_clauses.push((Occur::Must, Box::new(PhraseQuery::new(terms))));
                } else {
                    let term = Term::from_field_text(self.fields.text, &parts[0]);
                    must_clauses.push((
                        Occur::Must,
                        Box::new(TermQuery::new(term, IndexRecordOption::WithFreqs)),
                    ));
                }
            } else if parts.len() > 1 {
                let terms: Vec<Term> = parts
                    .into_iter()
                    .map(|t| Term::from_field_text(self.fields.text, &t))
                    .collect();
                must_clauses.push((Occur::Must, Box::new(PhraseQuery::new(terms))));
            } else if let Some(tok) = parts.into_iter().next() {
                let term = Term::from_field_text(self.fields.text, &tok);
                // H3-09/H31-12: exact TermQuery for completed non-final words;
                // PhrasePrefixQuery only on the trailing live-typing token.
                if idx == last_idx && tok.chars().count() >= 3 {
                    must_clauses.push((Occur::Must, Box::new(PhrasePrefixQuery::new(vec![term]))));
                } else {
                    must_clauses.push((
                        Occur::Must,
                        Box::new(TermQuery::new(term, IndexRecordOption::WithFreqs)),
                    ));
                }
            }
        }
        if must_clauses.is_empty() {
            return None;
        }

        if granted_roots.len() == 1 {
            must_clauses.push((
                Occur::Must,
                Box::new(TermQuery::new(
                    Term::from_field_text(self.fields.root_id, &granted_roots[0]),
                    IndexRecordOption::Basic,
                )),
            ));
        } else {
            let root_clauses: Vec<(Occur, Box<dyn TantivyQuery>)> = granted_roots
                .iter()
                .map(|r| {
                    (
                        Occur::Should,
                        Box::new(TermQuery::new(
                            Term::from_field_text(self.fields.root_id, r),
                            IndexRecordOption::Basic,
                        )) as Box<dyn TantivyQuery>,
                    )
                })
                .collect();
            must_clauses.push((Occur::Must, Box::new(BooleanQuery::new(root_clauses))));
        }
        Some(Box::new(BooleanQuery::new(must_clauses)))
    }

    /// Searches with optional filtering and lazy excerpt split (H31-10/H31-11).
    /// Set `with_excerpts = false` for fast first-paint lightweight rows.
    #[allow(clippy::too_many_arguments)]
    pub fn search_with_options(
        &self,
        query: &str,
        granted_roots: &[String],
        limit: usize,
        expected_perm_rev: u64,
        with_excerpts: bool,
        accept_path: &dyn Fn(&Path) -> bool,
        cancelled: &dyn Fn() -> bool,
        counters: Option<&mut QueryCounters>,
    ) -> SearchOutcome {
        if granted_roots.is_empty() || limit == 0 {
            return SearchOutcome::Hits(Vec::new());
        }
        let is_aborted = || cancelled() || self.permission_rev.load(Ordering::Acquire) != expected_perm_rev;
        if is_aborted() {
            return SearchOutcome::Cancelled;
        }
        let Some(q) = self.build_query(query, granted_roots) else {
            return SearchOutcome::Hits(Vec::new());
        };
        let searcher = self.reader.searcher();
        let needle_folded = if with_excerpts {
            query
                .split(|c: char| !c.is_alphanumeric() && c != '_')
                .find(|t| !t.is_empty())
                .map(fold_case)
                .unwrap_or_default()
        } else {
            String::new()
        };

        let mut local_c = QueryCounters::default();
        let track = counters.is_some();
        let page_size = limit.clamp(20, 128);
        let mut offset = 0usize;
        let mut out = Vec::with_capacity(limit);

        loop {
            if is_aborted() {
                if let Some(c) = counters {
                    *c = local_c;
                }
                return SearchOutcome::Cancelled;
            }
            let t_col = if track { Some(Instant::now()) } else { None };
            let collector = TopDocs::with_limit(page_size).and_offset(offset).order_by_score();
            let Ok(page) = searcher.search(q.as_ref(), &collector) else {
                return SearchOutcome::Unavailable;
            };
            if let Some(t) = t_col {
                local_c.collect_us += t.elapsed().as_micros() as u64;
                local_c.pages += 1;
            }
            if page.is_empty() {
                break;
            }
            let fetched = page.len();
            for (score, addr) in page {
                if is_aborted() {
                    if let Some(c) = counters {
                        *c = local_c;
                    }
                    return SearchOutcome::Cancelled;
                }
                let t_doc = if track { Some(Instant::now()) } else { None };
                let Ok(doc) = searcher.doc::<TantivyDocument>(addr) else {
                    continue;
                };
                if let Some(t) = t_doc {
                    local_c.doc_fetch_us += t.elapsed().as_micros() as u64;
                    local_c.docs_fetched += 1;
                }
                let path_str = doc.get_first(self.fields.path).and_then(|v| v.as_str()).unwrap_or("");
                let path = PathBuf::from(path_str);
                if !accept_path(&path) {
                    local_c.docs_rejected += 1;
                    continue;
                }
                let doc_id = doc.get_first(self.fields.doc_id).and_then(|v| v.as_u64()).unwrap_or(0);
                let root_id = doc
                    .get_first(self.fields.root_id)
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let excerpt = if with_excerpts {
                    let t_ex = if track { Some(Instant::now()) } else { None };
                    let text = doc.get_first(self.fields.text).and_then(|v| v.as_str()).unwrap_or("");
                    let ex = lazy_excerpt_unicode_safe(text, &needle_folded, 120);
                    if let Some(t) = t_ex {
                        local_c.excerpt_us += t.elapsed().as_micros() as u64;
                    }
                    ex
                } else {
                    String::new()
                };
                out.push(TextHit {
                    doc_id,
                    root_id,
                    path,
                    score_milli: (score.max(0.0) * 1000.0).round() as u32,
                    excerpt,
                });
                if out.len() >= limit {
                    if let Some(c) = counters {
                        *c = local_c;
                    }
                    return SearchOutcome::Hits(out);
                }
            }
            if fetched < page_size {
                break;
            }
            offset = offset.saturating_add(fetched);
        }
        if let Some(c) = counters {
            *c = local_c;
        }
        if is_aborted() {
            return SearchOutcome::Cancelled;
        }
        SearchOutcome::Hits(out)
    }

    pub fn search_filtered(
        &self,
        query: &str,
        granted_roots: &[String],
        limit: usize,
        expected_perm_rev: u64,
        accept_path: &dyn Fn(&Path) -> bool,
        cancelled: &dyn Fn() -> bool,
    ) -> SearchOutcome {
        self.search_with_options(
            query,
            granted_roots,
            limit,
            expected_perm_rev,
            true,
            accept_path,
            cancelled,
            None,
        )
    }

    /// Lightweight first-paint row search without excerpt scanning (H31-11).
    pub fn search_rows(
        &self,
        query: &str,
        granted_roots: &[String],
        limit: usize,
        expected_perm_rev: u64,
        accept_path: &dyn Fn(&Path) -> bool,
        cancelled: &dyn Fn() -> bool,
    ) -> SearchOutcome {
        self.search_with_options(
            query,
            granted_roots,
            limit,
            expected_perm_rev,
            false,
            accept_path,
            cancelled,
            None,
        )
    }

    pub fn search_cancelable(
        &self,
        query: &str,
        granted_roots: &[String],
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Vec<TextHit> {
        let rev = self.permission_rev();
        self.search_filtered(query, granted_roots, limit, rev, &|_| true, cancelled)
            .into_hits()
    }
}

/// Pure-Rust Tantivy memory-mapped lexical index implementing [`LexicalIndex`].
pub struct TantivyIndex {
    dir: PathBuf,
    index: Index,
    reader: IndexReader,
    writer: Option<IndexWriter>,
    writer_memory_bytes: usize,
    writer_threads: usize,
    fields: Fields,
    next_doc_id: u64,
    permission_rev: Arc<AtomicU64>,
    pending_reload: bool,
    pub counters: StageCounters,
    track_counters: bool,
}

impl TantivyIndex {
    pub fn open(dir: &Path, writer_memory_bytes: usize, writer_threads: usize) -> tantivy::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let (schema, default_fields) = Self::build_schema();
        let settings = IndexSettings {
            docstore_compression: Compressor::Zstd(ZstdCompressor::default()),
            ..IndexSettings::default()
        };
        let mmap_dir = MmapDirectory::open(dir)?;
        let index = if Index::exists(&mmap_dir)? {
            Index::open(mmap_dir)?
        } else {
            Index::builder()
                .schema(schema)
                .settings(settings)
                .open_or_create(mmap_dir)?
        };
        let s = index.schema();
        let fields = Fields {
            doc_key: s.get_field("doc_key").unwrap_or(default_fields.doc_key),
            doc_id: s.get_field("doc_id").unwrap_or(default_fields.doc_id),
            root_id: s.get_field("root_id").unwrap_or(default_fields.root_id),
            path: s.get_field("path").unwrap_or(default_fields.path),
            generation: s.get_field("generation").unwrap_or(default_fields.generation),
            text: s.get_field("text").unwrap_or(default_fields.text),
            ident: s.get_field("ident").ok(),
        };
        let reader = index
            .reader_builder()
            .reload_policy(ReloadPolicy::Manual)
            .try_into()?;
        let t_hwm = Instant::now();
        let next_doc_id = Self::load_hwm(dir, &reader, fields.doc_id);
        let mut counters = StageCounters::default();
        counters.hwm_load_us = t_hwm.elapsed().as_micros() as u64;
        Ok(Self {
            dir: dir.to_path_buf(),
            index,
            reader,
            writer: None,
            writer_memory_bytes: writer_memory_bytes.max(15_000_000),
            writer_threads: writer_threads.max(1),
            fields,
            next_doc_id,
            permission_rev: Arc::new(AtomicU64::new(1)),
            pending_reload: false,
            counters,
            track_counters: false,
        })
    }

    pub fn set_track_counters(&mut self, enabled: bool) {
        self.track_counters = enabled;
    }

    fn load_hwm(dir: &Path, reader: &IndexReader, doc_id_field: Field) -> u64 {
        let mut hwm = std::fs::read_to_string(dir.join(META_FILE))
            .ok()
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
            .and_then(|v| v.get("doc_id_hwm").and_then(|x| x.as_u64()))
            .unwrap_or(0);
        // Validate against live fast-field max in case META_FILE was lost or stale (H31-07).
        let searcher = reader.searcher();
        for seg in searcher.segment_readers() {
            if let Ok(col) = seg.fast_fields().u64(seg.schema().get_field_name(doc_id_field)) {
                let max_doc = seg.max_doc();
                for d in 0..max_doc {
                    if !seg.is_deleted(d)
                        && let Some(id) = col.first(d)
                    {
                        hwm = hwm.max(id);
                    }
                }
            }
        }
        hwm.saturating_add(1)
    }

    /// Atomically persists monotonic `doc_id_hwm` with `sync_all()` (H31-07).
    fn save_hwm(&mut self) -> std::io::Result<()> {
        let t0 = if self.track_counters { Some(Instant::now()) } else { None };
        let meta_path = self.dir.join(META_FILE);
        let tmp_path = self.dir.join(format!("{META_FILE}.tmp"));
        let payload = serde_json::json!({
            "doc_id_hwm": self.next_doc_id.saturating_sub(1),
        });
        let mut f = std::fs::File::create(&tmp_path)?;
        f.write_all(payload.to_string().as_bytes())?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp_path, &meta_path)?;
        if let Some(t) = t0 {
            self.counters.hwm_save_us += t.elapsed().as_micros() as u64;
        }
        Ok(())
    }

    fn build_schema() -> (Schema, Fields) {
        let mut sb = Schema::builder();
        let doc_key = sb.add_text_field("doc_key", STRING);
        let doc_id = sb.add_u64_field("doc_id", FAST | STORED);
        let root_id = sb.add_text_field("root_id", STRING | FAST | STORED);
        let path = sb.add_text_field("path", STRING | STORED);
        let generation = sb.add_u64_field("generation", FAST | STORED);
        let text_indexing = TextFieldIndexing::default()
            .set_tokenizer("default")
            .set_index_option(IndexRecordOption::WithFreqsAndPositions);
        let text_opts = TextOptions::default()
            .set_indexing_options(text_indexing)
            .set_stored();
        let text = sb.add_text_field("text", text_opts);
        // Unstored exact identifier index (H31-05/H3-09).
        let ident = sb.add_text_field("ident", STRING);
        let fields = Fields {
            doc_key,
            doc_id,
            root_id,
            path,
            generation,
            text,
            ident: Some(ident),
        };
        (sb.build(), fields)
    }

    /// Shared literal identifier normalization preserving outer & repeated underscores (H31-05).
    fn normalize_ident(raw: &str) -> String {
        fold_case(raw.trim_matches(|c: char| !c.is_alphanumeric() && c != '_'))
    }

    /// Extracts distinct underscore-containing identifiers using a zero-alloc fast path
    /// when text has no `_`, small-vec-to-HashSet dedup, and an explicit overflow flag (H31-05).
    fn extract_identifiers(text: &str) -> (Vec<String>, bool) {
        if !text.contains('_') {
            return (Vec::new(), false);
        }
        let mut out: Vec<String> = Vec::new();
        let mut set: Option<HashSet<String>> = None;
        let mut overflow = false;
        for tok in text.split(|c: char| !c.is_alphanumeric() && c != '_') {
            if !tok.contains('_') || tok.len() < 2 {
                continue;
            }
            let norm = Self::normalize_ident(tok);
            if !norm.contains('_') || norm.chars().all(|c| c == '_') {
                continue;
            }
            let is_dup = if let Some(s) = set.as_ref() {
                s.contains(&norm)
            } else {
                out.contains(&norm)
            };
            if is_dup {
                continue;
            }
            if out.len() >= MAX_DIRECT_IDENTS {
                overflow = true;
                break;
            }
            if out.len() == SMALL_IDENT_LIMIT && set.is_none() {
                set = Some(out.iter().cloned().collect());
            }
            if let Some(s) = set.as_mut() {
                s.insert(norm.clone());
            }
            out.push(norm);
        }
        (out, overflow)
    }

    fn doc_key(root_id: &str, path_str: &str) -> String {
        format!("{root_id}\0{path_str}")
    }

    pub fn snapshot(&self) -> TantivySnapshot {
        TantivySnapshot {
            reader: self.reader.clone(),
            fields: self.fields,
            permission_rev: self.permission_rev.clone(),
        }
    }

    pub fn bump_permission_rev(&self) -> u64 {
        self.permission_rev.fetch_add(1, Ordering::AcqRel) + 1
    }

    fn ensure_writer(&mut self) -> tantivy::Result<&mut IndexWriter> {
        if self.writer.is_none() {
            let w = self
                .index
                .writer_with_num_threads(self.writer_threads, self.writer_memory_bytes)?;
            self.writer = Some(w);
        }
        Ok(self.writer.as_mut().expect("writer initialized above"))
    }

    pub fn release_writer(&mut self) {
        self.writer = None;
    }

    pub fn has_writer(&self) -> bool {
        self.writer.is_some()
    }

    pub fn segment_count(&self) -> usize {
        self.index.searchable_segment_ids().map_or(0, |v| v.len())
    }

    pub fn deleted_ratio(&self) -> f32 {
        let searcher = self.reader.searcher();
        let mut total = 0u64;
        let mut deleted = 0u64;
        for seg in searcher.segment_readers() {
            total += seg.max_doc() as u64;
            deleted += seg.num_deleted_docs() as u64;
        }
        if total == 0 { 0.0 } else { deleted as f32 / total as f32 }
    }

    pub fn should_compact(&self, max_segments: usize, max_deleted_ratio: f32) -> bool {
        self.segment_count() > max_segments || self.deleted_ratio() >= max_deleted_ratio
    }

    pub fn publish_reader(&mut self, attempts: usize) -> bool {
        let t0 = if self.track_counters { Some(Instant::now()) } else { None };
        for _ in 0..attempts.max(1) {
            if self.reader.reload().is_ok() {
                self.pending_reload = false;
                if let Some(t) = t0 {
                    self.counters.reload_us += t.elapsed().as_micros() as u64;
                    self.counters.reloads += 1;
                }
                return true;
            }
        }
        self.pending_reload = true;
        false
    }

    fn build_doc_tracked(
        fields: Fields,
        root_id: &str,
        path_str: &str,
        id: u64,
        generation: u64,
        text: &str,
        counters: Option<&mut StageCounters>,
    ) -> TantivyDocument {
        let t_doc = counters.is_some().then(Instant::now);
        let key = Self::doc_key(root_id, path_str);
        let mut doc = TantivyDocument::default();
        doc.add_text(fields.doc_key, &key);
        doc.add_u64(fields.doc_id, id);
        doc.add_text(fields.root_id, root_id);
        doc.add_text(fields.path, path_str);
        doc.add_u64(fields.generation, generation);
        doc.add_text(fields.text, text);
        let mut ident_us = 0u64;
        let mut overflowed = false;
        if let Some(ident_field) = fields.ident {
            let t_id = counters.is_some().then(Instant::now);
            let (idents, overflow) = Self::extract_identifiers(text);
            overflowed = overflow;
            for ident in idents {
                doc.add_text(ident_field, &ident);
            }
            if overflow {
                doc.add_text(ident_field, IDENT_OVERFLOW_SENTINEL);
            }
            if let Some(t) = t_id {
                ident_us = t.elapsed().as_micros() as u64;
            }
        }
        if let Some(c) = counters {
            c.bytes_indexed += text.len() as u64;
            c.ident_extract_us += ident_us;
            if overflowed {
                c.overflow_docs += 1;
            }
            if let Some(t) = t_doc {
                c.doc_build_us += t.elapsed().as_micros() as u64;
            }
        }
        doc
    }

    /// Reads an existing document's generation from the segment `FAST` u64 column
    /// without decompressing the stored `TantivyDocument` (H31-08).
    fn lookup_existing_generation(
        searcher: &tantivy::Searcher,
        key_term: Term,
        gen_field: Field,
    ) -> Option<u64> {
        let (_score, addr) = searcher
            .search(
                &TermQuery::new(key_term, IndexRecordOption::Basic),
                &TopDocs::with_limit(1).order_by_score(),
            )
            .ok()?
            .into_iter()
            .next()?;
        let seg = searcher.segment_reader(addr.segment_ord);
        let field_name = seg.schema().get_field_name(gen_field);
        seg.fast_fields().u64(field_name).ok()?.first(addr.doc_id)
    }

    /// Coalesces duplicate `(root_id, path)` entries, checks existing generations via
    /// the `FAST` u64 column (zero docstore read), commits once, persists HWM and reloads.
    pub fn upsert_batch(&mut self, root_id: &str, items: &[(PathBuf, Fingerprint, String, u64)]) -> usize {
        if items.is_empty() {
            return 0;
        }
        let mut coalesced: HashMap<String, usize> = HashMap::with_capacity(items.len());
        let mut dup_count = 0u64;
        for (idx, (path, _fp, _text, generation)) in items.iter().enumerate() {
            let key = path.to_string_lossy().into_owned();
            match coalesced.get(&key) {
                Some(&prev_idx) if items[prev_idx].3 > *generation => {
                    dup_count += 1;
                }
                Some(_) => {
                    dup_count += 1;
                    coalesced.insert(key, idx);
                }
                None => {
                    coalesced.insert(key, idx);
                }
            }
        }
        if self.track_counters {
            self.counters.coalesced_dups += dup_count;
        }
        let mut indices: Vec<usize> = coalesced.into_values().collect();
        indices.sort_unstable();

        let fields = self.fields;
        let track = self.track_counters;
        let searcher = self.reader.searcher();
        let mut next_doc_id = self.next_doc_id;
        let mut written = 0usize;
        let mut prepared: Vec<(Term, TantivyDocument)> = Vec::with_capacity(indices.len());
        for idx in indices {
            let (path, _fp, text, generation) = &items[idx];
            let path_str = path.to_string_lossy();
            let key = Self::doc_key(root_id, path_str.as_ref());
            let key_term = Term::from_field_text(fields.doc_key, &key);
            if searcher.num_docs() > 0 {
                let t_g = track.then(Instant::now);
                let old_gen = Self::lookup_existing_generation(&searcher, key_term.clone(), fields.generation);
                if let Some(t) = t_g {
                    self.counters.gen_lookup_us += t.elapsed().as_micros() as u64;
                    self.counters.gen_lookups += 1;
                }
                if let Some(old) = old_gen
                    && old > *generation
                {
                    if track {
                        self.counters.stale_rejected += 1;
                    }
                    continue;
                }
            }
            let doc = Self::build_doc_tracked(
                fields,
                root_id,
                path_str.as_ref(),
                next_doc_id,
                *generation,
                text,
                track.then_some(&mut self.counters),
            );
            next_doc_id += 1;
            prepared.push((key_term, doc));
        }

        if prepared.is_empty() {
            return 0;
        }
        let Ok(writer) = self.ensure_writer() else {
            return 0;
        };
        let t_add = track.then(Instant::now);
        let mut add_failed = false;
        for (key_term, doc) in prepared {
            // In Tantivy, delete_term must precede add_document so the new version
            // isn't deleted; rollback below prevents committing a dangling delete on error.
            writer.delete_term(key_term);
            if writer.add_document(doc).is_err() {
                add_failed = true;
                break;
            }
            written += 1;
        }
        let add_us = t_add.map_or(0, |t| t.elapsed().as_micros() as u64);
        if add_failed || written == 0 {
            let _ = writer.rollback();
            if track {
                self.counters.add_doc_us += add_us;
            }
            return 0;
        }
        let t_com = track.then(Instant::now);
        if writer.commit().is_err() {
            if track {
                self.counters.add_doc_us += add_us;
            }
            return 0;
        }
        let commit_us = t_com.map_or(0, |t| t.elapsed().as_micros() as u64);
        if track {
            self.counters.add_doc_us += add_us;
            self.counters.commit_us += commit_us;
            self.counters.commits += 1;
        }
        self.next_doc_id = next_doc_id;
        if self.save_hwm().is_err() {
            log::warn!("failed to persist Tantivy doc_id high-water mark");
        }
        if !self.publish_reader(3) {
            return 0;
        }
        written
    }

    /// Streams brand-new documents directly into the writer with no intermediate
    /// `Vec<TantivyDocument>` allocation (H31-06).
    pub fn stage_new_docs(&mut self, root_id: &str, items: &[(PathBuf, Fingerprint, String, u64)]) -> usize {
        if items.is_empty() {
            return 0;
        }
        let fields = self.fields;
        let track = self.track_counters;
        let mut next_doc_id = self.next_doc_id;
        let mut local_c = StageCounters::default();
        let Ok(writer) = self.ensure_writer() else {
            return 0;
        };
        let mut count = 0usize;
        for (path, _fp, text, generation) in items {
            let path_str = path.to_string_lossy();
            let doc = Self::build_doc_tracked(
                fields,
                root_id,
                path_str.as_ref(),
                next_doc_id,
                *generation,
                text,
                track.then_some(&mut local_c),
            );
            let t_add = track.then(Instant::now);
            if writer.add_document(doc).is_ok() {
                next_doc_id += 1;
                count += 1;
            }
            if let Some(t) = t_add {
                local_c.add_doc_us += t.elapsed().as_micros() as u64;
            }
        }
        self.next_doc_id = next_doc_id;
        if track {
            self.counters.bytes_indexed += local_c.bytes_indexed;
            self.counters.ident_extract_us += local_c.ident_extract_us;
            self.counters.doc_build_us += local_c.doc_build_us;
            self.counters.add_doc_us += local_c.add_doc_us;
            self.counters.overflow_docs += local_c.overflow_docs;
        }
        count
    }

    pub fn commit_and_publish(&mut self) -> bool {
        let track = self.track_counters;
        let Some(writer) = self.writer.as_mut() else {
            return !self.pending_reload || self.publish_reader(3);
        };
        let t_com = track.then(Instant::now);
        if writer.commit().is_err() {
            return false;
        }
        if let Some(t) = t_com {
            self.counters.commit_us += t.elapsed().as_micros() as u64;
            self.counters.commits += 1;
        }
        if self.save_hwm().is_err() {
            log::warn!("failed to persist Tantivy doc_id high-water mark");
            return false;
        }
        self.publish_reader(3)
    }

    pub fn bulk_insert_new(&mut self, root_id: &str, items: &[(PathBuf, Fingerprint, String, u64)]) -> usize {
        let count = self.stage_new_docs(root_id, items);
        if count > 0 && self.commit_and_publish() { count } else { 0 }
    }

    pub fn optimize(&mut self) -> tantivy::Result<()> {
        let t0 = self.track_counters.then(Instant::now);
        let segment_ids = self.index.searchable_segment_ids()?;
        if segment_ids.len() > 1 {
            let writer = self.ensure_writer()?;
            if let Err(err) = writer.merge(&segment_ids).wait() {
                match err {
                    tantivy::TantivyError::InvalidArgument(ref msg)
                        if msg.contains("could not be found in the SegmentManager") => {}
                    other => return Err(other),
                }
            }
        }
        if let Some(writer) = self.writer.as_mut() {
            let _ = writer.garbage_collect_files().wait();
        }
        if let Some(t) = t0 {
            self.counters.merge_us += t.elapsed().as_micros() as u64;
            self.counters.merges += 1;
        }
        self.publish_reader(3);
        Ok(())
    }

    pub(crate) fn tokenize_simple(s: &str) -> Vec<String> {
        s.to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|t| !t.is_empty())
            .map(str::to_string)
            .collect()
    }

    pub fn search_cancelable(
        &self,
        query: &str,
        granted_roots: &[String],
        limit: usize,
        cancelled: &dyn Fn() -> bool,
    ) -> Vec<TextHit> {
        self.snapshot().search_cancelable(query, granted_roots, limit, cancelled)
    }
}

impl LexicalIndex for TantivyIndex {
    fn upsert_text(
        &mut self,
        root_id: &str,
        path: PathBuf,
        fingerprint: Fingerprint,
        text: &str,
        generation: u64,
    ) -> IndexStatus {
        let count = self.upsert_batch(root_id, &[(path, fingerprint, text.to_string(), generation)]);
        if count == 1 { IndexStatus::Indexed } else { IndexStatus::Changed }
    }

    fn remove_root(&mut self, root_id: &str) {
        self.bump_permission_rev();
        let root_field = self.fields.root_id;
        if let Ok(writer) = self.ensure_writer() {
            writer.delete_term(Term::from_field_text(root_field, root_id));
            let _ = writer.commit();
            let _ = self.publish_reader(3);
        }
    }

    fn search(&self, query: &str, granted_roots: &[String], limit: usize) -> Vec<TextHit> {
        self.snapshot().search_cancelable(query, granted_roots, limit, &|| false)
    }

    fn doc_count(&self) -> usize {
        self.reader.searcher().num_docs() as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation::TimePrecision;

    #[test]
    fn tantivy_supports_phrases_root_revocation_and_generation_fencing() {
        let dir = std::env::temp_dir().join(format!("rf-tantivy-unit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut idx = TantivyIndex::open(&dir, DEFAULT_WRITER_MEMORY_BYTES, 1).unwrap();
        assert!(!idx.has_writer(), "writer must be lazy on open");
        let fp = Fingerprint::from_meta(64, 1, TimePrecision::Second);
        let batch = vec![
            (PathBuf::from(r"C:\Uni\os.md"), fp.clone(), "mutual exclusion and semaphore notes".into(), 2),
            (PathBuf::from(r"C:\Uni\rev.md"), fp.clone(), "exclusion mutual reversed".into(), 2),
        ];
        assert_eq!(idx.upsert_batch("uni", &batch), 2);
        assert!(idx.has_writer());
        idx.release_writer();
        assert!(!idx.has_writer(), "release_writer must free the writer arena");
        assert!(idx.search_cancelable("mutual", &["uni".into()], 10, &|| true).is_empty());

        // Stale update ignored; in-batch duplicate coalesced to highest generation.
        assert_eq!(
            idx.upsert_text("uni", PathBuf::from(r"C:\Uni\os.md"), fp.clone(), "stale overwrite", 1),
            IndexStatus::Changed
        );
        let dup_batch = vec![
            (PathBuf::from(r"C:\Uni\dup.md"), fp.clone(), "old_dup_token".into(), 1),
            (PathBuf::from(r"C:\Uni\dup.md"), fp.clone(), "newest_dup_token".into(), 5),
            (PathBuf::from(r"C:\Uni\dup.md"), fp.clone(), "stale_dup_token".into(), 2),
        ];
        assert_eq!(idx.upsert_batch("uni", &dup_batch), 1);
        assert_eq!(idx.search("newest_dup_token", &["uni".into()], 10).len(), 1);
        assert!(idx.search("old_dup_token", &["uni".into()], 10).is_empty());
        assert!(idx.search("stale_dup_token", &["uni".into()], 10).is_empty());

        assert_eq!(
            idx.upsert_batch(
                "priv",
                &[(PathBuf::from(r"D:\Priv\secret.txt"), fp.clone(), "mutual exclusion secret".into(), 1)]
            ),
            1
        );

        let phrase = idx.search("\"mutual exclusion\"", &["uni".into()], 10);
        assert_eq!(phrase.len(), 1);
        assert!(phrase[0].path.ends_with("os.md"));
        assert!(phrase[0].excerpt.to_lowercase().contains("mutual"));

        assert_eq!(
            idx.upsert_text(
                "uni",
                PathBuf::from(r"C:\Uni\code.rs"),
                fp,
                "fn search_content_index() { /* Türkçe: dosya arama hızı */ }",
                1
            ),
            IndexStatus::Indexed
        );
        assert_eq!(idx.search("search_content_index", &["uni".into()], 10).len(), 1);
        assert_eq!(idx.search("dosya arama", &["uni".into()], 10).len(), 1);

        let snap = idx.snapshot();
        let rev_before = snap.permission_rev();
        idx.bump_permission_rev();
        assert_eq!(
            snap.search_filtered("mutual", &["uni".into()], 10, rev_before, &|_| true, &|| false),
            SearchOutcome::Cancelled
        );

        idx.remove_root("priv");
        assert_eq!(idx.doc_count(), 4);
        assert!(idx.search("secret", &["priv".into()], 10).is_empty());
        drop(idx);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn h31_ident_overflow_and_outer_underscores_and_lightweight_rows_pass() {
        let dir = std::env::temp_dir().join(format!("rf-tantivy-h31-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let fp = Fingerprint::from_meta(64, 1, TimePrecision::Second);
        let mut idx = TantivyIndex::open(&dir, DEFAULT_WRITER_MEMORY_BYTES, 1).unwrap();

        // Build a doc with 140 distinct underscore identifiers plus outer/repeated underscores.
        let mut text = String::from("_leading_id trailing_id_ double__under ");
        for i in 0..140 {
            text.push_str(&format!("sym_part_{i} "));
        }
        assert_eq!(
            idx.bulk_insert_new("r", &[(PathBuf::from(r"C:\R\many.rs"), fp, text, 1)]),
            1
        );
        assert_eq!(idx.search("_leading_id", &["r".into()], 5).len(), 1);
        assert_eq!(idx.search("trailing_id_", &["r".into()], 5).len(), 1);
        assert_eq!(idx.search("double__under", &["r".into()], 5).len(), 1);
        // Identifiers past the 128 direct cap must still be found via overflow PhraseQuery fallback!
        assert_eq!(idx.search("sym_part_127", &["r".into()], 5).len(), 1);
        assert_eq!(idx.search("sym_part_135", &["r".into()], 5).len(), 1);

        // Lightweight rows skip excerpt generation (empty excerpt).
        let snap = idx.snapshot();
        let rev = snap.permission_rev();
        let rows = snap.search_rows("sym_part_135", &["r".into()], 5, rev, &|_| true, &|| false).into_hits();
        assert_eq!(rows.len(), 1);
        assert!(rows[0].excerpt.is_empty());

        drop(idx);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn h3_doc_id_never_reused_after_delete_reopen_and_filter_refills_past_320() {
        let dir = std::env::temp_dir().join(format!("rf-tantivy-h3-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let fp = Fingerprint::from_meta(64, 1, TimePrecision::Second);

        let first_id;
        {
            let mut idx = TantivyIndex::open(&dir, DEFAULT_WRITER_MEMORY_BYTES, 1).unwrap();
            let docs: Vec<_> = (0..5)
                .map(|i| (PathBuf::from(format!(r"C:\R\f_{i}.txt")), fp.clone(), "needle_hwm".into(), 1))
                .collect();
            assert_eq!(idx.bulk_insert_new("r", &docs), 5);
            first_id = idx.search("needle_hwm", &["r".into()], 10).iter().map(|h| h.doc_id).max().unwrap();
            idx.remove_root("r");
        }
        {
            let mut idx = TantivyIndex::open(&dir, DEFAULT_WRITER_MEMORY_BYTES, 1).unwrap();
            idx.bulk_insert_new("r", &[(PathBuf::from(r"C:\R\after.txt"), fp.clone(), "needle_hwm".into(), 1)]);
            let new_id = idx.search("needle_hwm", &["r".into()], 10)[0].doc_id;
            assert!(new_id > first_id, "doc_id {new_id} must exceed previous max {first_id}");
            idx.remove_root("r");
        }

        let mut idx = TantivyIndex::open(&dir, DEFAULT_WRITER_MEMORY_BYTES, 1).unwrap();
        let mut docs = Vec::with_capacity(420);
        for i in 0..400 {
            docs.push((
                PathBuf::from(format!(r"C:\R\excluded\e_{i}.txt")),
                fp.clone(),
                "common_token common_token common_token".into(),
                1,
            ));
        }
        for i in 0..20 {
            docs.push((
                PathBuf::from(format!(r"C:\R\allowed\a_{i}.txt")),
                fp.clone(),
                "common_token".into(),
                1,
            ));
        }
        assert_eq!(idx.bulk_insert_new("r", &docs), 420);
        let snap = idx.snapshot();
        let rev = snap.permission_rev();
        let outcome = snap.search_filtered(
            "common_token",
            &["r".into()],
            5,
            rev,
            &|p| p.to_string_lossy().contains("allowed"),
            &|| false,
        );
        let hits = outcome.into_hits();
        assert_eq!(hits.len(), 5, "must refill past 400 excluded docs");
        assert!(hits.iter().all(|h| h.path.to_string_lossy().contains("allowed")));
        drop(idx);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
