//! ATON v2 durable multi-segment engine implementing [`LexicalIndex`].
//!
//! Improvements over v1:
//! - **Memory-mapped segments** (`mapped.rs`): zero 317 MB `std::fs::read` on open.
//! - **Instant manifest-backed open**: persists `live_docs` & `total_doc_len` so open
//!   never scans `DocMeta` pages (~1-3 ms even at 1M docs!).
//! - **Parallel `rayon` segment building**: large batches (>= 16,384 docs) split across
//!   immutable 64K-doc segments written in parallel using `rf-core`'s existing `rayon`.
//! - **Parallel multi-segment search**: uses `rayon` when searching > 1 large segment.
//! - **O(delta) incremental updates** & **zero-reload `remove_root`**.

use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use parking_lot::RwLock;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::entry::fold_case;
use crate::operation::Fingerprint;
use crate::textindex::{IndexStatus, LexicalIndex, SearchOutcome, TextHit, lazy_excerpt_unicode_safe};

use super::analyzer::parse_query_clauses;
use super::codec::HUFF_LUT_SIZE;
use super::format::AtonError;
use super::segment::{
    InputDoc, InputDocRef, SegmentHitRef, SegmentReader, merge_segments_direct,
    try_lookup_paths_sidecar, try_visit_paths_sidecar, write_segment, write_segment_ref,
};

const LIVE_MAP_SHARDS: usize = 16;

#[inline]
fn key_hash64(root_idx: u32, path_bytes: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64 ^ (root_idx as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    for &b in path_bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    // SplitMix64 finalizer for strong avalanche across similar numeric paths.
    h ^= h >> 30;
    h = h.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    h ^= h >> 27;
    h = h.wrapping_mul(0x94d0_49bb_1331_11eb);
    h ^ (h >> 31)
}

#[inline]
fn pack_loc(seg_idx: usize, local_doc: u32) -> u64 {
    ((seg_idx as u64) << 32) | (local_doc as u64)
}

#[inline]
fn unpack_loc(packed: u64) -> (usize, u32) {
    ((packed >> 32) as usize, packed as u32)
}

/// Sharded compact writer key map (~35 MB for 1M docs vs ~410 MB for `HashMap<(u32, String), ...>`).
/// Stores 64-bit key hashes -> packed `(seg_idx, local_doc)` and ALWAYS verifies the full
/// `(root_idx, path)` and authoritative `generation` on hash match. Any true 64-bit hash
/// collision is stored losslessly in `overflow`.
struct CompactLiveMap {
    shards: Vec<HashMap<u64, u64>>,
    overflow: HashMap<(u32, String), (usize, u32, u64)>,
}

impl CompactLiveMap {
    fn new() -> Self {
        Self {
            shards: (0..LIVE_MAP_SHARDS).map(|_| HashMap::new()).collect(),
            overflow: HashMap::new(),
        }
    }

    #[inline]
    fn shard_idx(hash: u64) -> usize {
        (hash as usize) & (LIVE_MAP_SHARDS - 1)
    }

    /// Looks up `(root_idx, path)` and verifies exact equality against `segs` on any hash hit.
    fn get_verified(
        &self,
        root_idx: u32,
        path: &str,
        segs: &[LoadedSegment],
    ) -> Option<(usize, u32, u64)> {
        if !self.overflow.is_empty()
            && let Some(&entry) = self.overflow.get(&(root_idx, path.to_owned()))
        {
            return Some(entry);
        }
        let h = key_hash64(root_idx, path.as_bytes());
        let &packed = self.shards[Self::shard_idx(h)].get(&h)?;
        let (seg_idx, local_doc) = unpack_loc(packed);
        let seg = segs.get(seg_idx)?;
        if seg.deleted.get(local_doc as usize).copied().unwrap_or(false) {
            return None;
        }
        let (r_idx, generation, existing_path) = seg.reader.read_doc_key(local_doc)?;
        if r_idx == root_idx && existing_path == path {
            Some((seg_idx, local_doc, generation))
        } else {
            None
        }
    }

    /// Inserts `(root_idx, path) -> (seg_idx, local_doc, generation)` after caller has checked
    /// `get_verified`. Stores any true 64-bit hash collision losslessly in `overflow`.
    fn insert_after_lookup(
        &mut self,
        root_idx: u32,
        path: &str,
        seg_idx: usize,
        local_doc: u32,
        generation: u64,
        segs: &[LoadedSegment],
    ) {
        if !self.overflow.is_empty()
            && let Some(slot) = self.overflow.get_mut(&(root_idx, path.to_owned()))
        {
            *slot = (seg_idx, local_doc, generation);
            return;
        }
        let h = key_hash64(root_idx, path.as_bytes());
        let shard = &mut self.shards[Self::shard_idx(h)];
        if let Some(&existing_packed) = shard.get(&h) {
            let (old_seg, old_local) = unpack_loc(existing_packed);
            let same_key = segs
                .get(old_seg)
                .filter(|s| !s.deleted.get(old_local as usize).copied().unwrap_or(false))
                .and_then(|s| s.reader.read_doc_key(old_local))
                .is_some_and(|(r, _, p)| r == root_idx && p == path);
            if same_key || (old_seg == seg_idx && old_local == local_doc) {
                shard.insert(h, pack_loc(seg_idx, local_doc));
            } else {
                // Distinct key collided on 64-bit hash — store exact key in overflow!
                self.overflow
                    .insert((root_idx, path.to_owned()), (seg_idx, local_doc, generation));
            }
        } else {
            shard.insert(h, pack_loc(seg_idx, local_doc));
        }
    }

    /// Fast bulk insert when rebuilding from disk where `segs` holds authoritative keys.
    fn insert_unchecked_or_overflow(
        &mut self,
        root_idx: u32,
        path: String,
        seg_idx: usize,
        local_doc: u32,
        generation: u64,
        segs: &[LoadedSegment],
    ) {
        let h = key_hash64(root_idx, path.as_bytes());
        let shard = &mut self.shards[Self::shard_idx(h)];
        if let Some(&existing_packed) = shard.get(&h) {
            let (old_seg, old_local) = unpack_loc(existing_packed);
            if let Some((old_r, old_g, old_p)) = segs
                .get(old_seg)
                .and_then(|s| s.reader.read_doc_key(old_local))
            {
                if old_r == root_idx && old_p == path {
                    if generation >= old_g {
                        shard.insert(h, pack_loc(seg_idx, local_doc));
                    }
                } else {
                    self.overflow
                        .insert((root_idx, path), (seg_idx, local_doc, generation));
                }
            } else {
                shard.insert(h, pack_loc(seg_idx, local_doc));
            }
        } else {
            shard.insert(h, pack_loc(seg_idx, local_doc));
        }
    }

    /// Remaps every entry in place after a direct merge without cloning Strings or reading disk.
    fn remap_after_merge(
        &mut self,
        old_to_new: &[Option<usize>],
        merged_remap: &[Option<(usize, &[u32])>],
    ) {
        for shard in &mut self.shards {
            shard.retain(|_, packed| {
                let (old_seg, old_local) = unpack_loc(*packed);
                if let Some(new_seg) = old_to_new.get(old_seg).copied().flatten() {
                    *packed = pack_loc(new_seg, old_local);
                    true
                } else if let Some((new_seg, lmap)) = merged_remap.get(old_seg).copied().flatten() {
                    let new_local = lmap.get(old_local as usize).copied().unwrap_or(u32::MAX);
                    if new_local == u32::MAX {
                        false
                    } else {
                        *packed = pack_loc(new_seg, new_local);
                        true
                    }
                } else {
                    false
                }
            });
        }
        self.overflow.retain(|_, v| {
            let old_seg = v.0;
            let old_local = v.1;
            if let Some(new_seg) = old_to_new.get(old_seg).copied().flatten() {
                v.0 = new_seg;
                true
            } else if let Some((new_seg, lmap)) = merged_remap.get(old_seg).copied().flatten() {
                let new_local = lmap.get(old_local as usize).copied().unwrap_or(u32::MAX);
                if new_local == u32::MAX {
                    false
                } else {
                    v.0 = new_seg;
                    v.1 = new_local;
                    true
                }
            } else {
                false
            }
        });
    }
}

const MANIFEST_FILE: &str = "manifest.json";
const PARALLEL_CHUNK_DOCS: usize = 64_000;

/// Partitions `0..total` into at most `max_buckets` non-empty disjoint ranges,
/// visiting every index exactly once (fixes A33-02 `n_segs = 5` slice panic).
pub(crate) fn segment_ranges(total: usize, max_buckets: usize) -> Vec<std::ops::Range<usize>> {
    if total == 0 || max_buckets == 0 {
        return Vec::new();
    }
    let buckets = total.min(max_buckets);
    let base = total / buckets;
    let rem = total % buckets;
    let mut out = Vec::with_capacity(buckets);
    let mut start = 0usize;
    for b in 0..buckets {
        let len = base + usize::from(b < rem);
        if len > 0 {
            out.push(start..start + len);
            start += len;
        }
    }
    out
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SegmentEntry {
    file: String,
    doc_count: u32,
    deleted: Vec<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Manifest {
    version: u32,
    generation: u64,
    doc_id_hwm: u64,
    next_seg_id: u64,
    #[serde(default)]
    live_docs: usize,
    #[serde(default)]
    total_doc_len: u64,
    roots: BTreeMap<String, u32>,
    next_root_idx: u32,
    segments: Vec<SegmentEntry>,
}

impl Default for Manifest {
    fn default() -> Self {
        Self {
            version: 5,
            generation: 0,
            doc_id_hwm: 0,
            next_seg_id: 1,
            live_docs: 0,
            total_doc_len: 0,
            roots: BTreeMap::new(),
            next_root_idx: 1,
            segments: Vec::new(),
        }
    }
}

struct LoadedSegment {
    reader: Arc<SegmentReader>,
    deleted: Arc<Vec<bool>>,
}

struct SnapshotInner {
    segments: Vec<LoadedSegment>,
    roots: BTreeMap<String, u32>,
    root_names: HashMap<u32, String>,
    live_docs: usize,
    total_doc_len: u64,
    avg_doc_len: f32,
}

#[derive(Clone)]
pub struct AtonSnapshot {
    inner: Arc<SnapshotInner>,
    permission_rev: Arc<AtomicU64>,
}

impl AtonSnapshot {
    pub fn permission_rev(&self) -> u64 {
        self.permission_rev.load(Ordering::Acquire)
    }

    pub fn doc_count(&self) -> usize {
        self.inner.live_docs
    }

    pub fn search_filtered(
        &self,
        query: &str,
        granted_roots: &[String],
        limit: usize,
        expected_perm_rev: u64,
        with_excerpts: bool,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> SearchOutcome {
        self.search_with_filter(
            query,
            granted_roots,
            limit,
            expected_perm_rev,
            &|_| true,
            with_excerpts,
            cancelled,
        )
    }

    /// Late-materializing authorized search with iterative refill (A34-01):
    /// collects lightweight [`SegmentHitRef`]s globally, filters with `accept_path`
    /// without fixed-400 starvation, and decodes excerpts ONLY for the final winners.
    #[allow(clippy::too_many_arguments)]
    pub fn search_with_filter(
        &self,
        query: &str,
        granted_roots: &[String],
        limit: usize,
        expected_perm_rev: u64,
        accept_path: &(dyn Fn(&Path) -> bool + Sync),
        with_excerpts: bool,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> SearchOutcome {
        self.search_with_filter_budget(
            query,
            granted_roots,
            limit,
            expected_perm_rev,
            accept_path,
            with_excerpts,
            4,
            cancelled,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn search_with_filter_budget(
        &self,
        query: &str,
        granted_roots: &[String],
        limit: usize,
        expected_perm_rev: u64,
        accept_path: &(dyn Fn(&Path) -> bool + Sync),
        with_excerpts: bool,
        max_workers: usize,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> SearchOutcome {
        self.search_with_status(
            query,
            granted_roots,
            limit,
            expected_perm_rev,
            accept_path,
            with_excerpts,
            max_workers,
            cancelled,
        )
        .0
    }

    /// Same as [`Self::search_with_filter_budget`], also returning `prefix_truncated` (A36-01).
    #[allow(clippy::too_many_arguments)]
    pub fn search_with_status(
        &self,
        query: &str,
        granted_roots: &[String],
        limit: usize,
        expected_perm_rev: u64,
        accept_path: &(dyn Fn(&Path) -> bool + Sync),
        with_excerpts: bool,
        max_workers: usize,
        cancelled: &(dyn Fn() -> bool + Sync),
    ) -> (SearchOutcome, bool) {
        if granted_roots.is_empty() || limit == 0 {
            return (SearchOutcome::Hits(Vec::new()), false);
        }
        let aborted = || cancelled() || self.permission_rev.load(Ordering::Acquire) != expected_perm_rev;
        if aborted() {
            return (SearchOutcome::Cancelled, false);
        }
        let clauses = parse_query_clauses(query);
        if clauses.is_empty() {
            return (SearchOutcome::Hits(Vec::new()), false);
        }
        let allowed_roots: Vec<u32> = granted_roots
            .iter()
            .filter_map(|r| self.inner.roots.get(r).copied())
            .collect();
        if allowed_roots.is_empty() {
            return (SearchOutcome::Hits(Vec::new()), false);
        }

        let corpus_docs = self.inner.live_docs.max(1) as f32;
        let avg_dl = self.inner.avg_doc_len.max(1.0);
        let n_segs = self.inner.segments.len();
        if n_segs == 0 {
            return (SearchOutcome::Hits(Vec::new()), false);
        }

        let needle_folded = if with_excerpts {
            query
                .split(|c: char| !c.is_alphanumeric() && c != '_')
                .find(|t| !t.is_empty())
                .map(fold_case)
                .unwrap_or_default()
        } else {
            String::new()
        };

        let ranges = if max_workers > 1 && n_segs > 2 && self.inner.live_docs >= 100_000 {
            segment_ranges(n_segs, max_workers)
        } else {
            vec![0..n_segs]
        };

        let mut seg_limit = limit.max(20);
        let mut any_prefix_trunc = false;
        loop {
            if aborted() {
                return (SearchOutcome::Cancelled, false);
            }
            let collected: Vec<(Vec<(usize, SegmentHitRef)>, bool, bool)> = if ranges.len() > 1 {
                ranges
                    .par_iter()
                    .map(|range| {
                        let mut local = Vec::new();
                        let mut more = false;
                        let mut ptrunc = false;
                        for seg_idx in range.clone() {
                            if aborted() {
                                return (Vec::new(), false, false);
                            }
                            let seg = &self.inner.segments[seg_idx];
                            let (refs, had_more, p_trunc) = seg.reader.search_refs(
                                &clauses,
                                &allowed_roots,
                                &seg.deleted,
                                corpus_docs,
                                avg_dl,
                                seg_limit,
                                &aborted,
                            );
                            if had_more {
                                more = true;
                            }
                            if p_trunc {
                                ptrunc = true;
                            }
                            for r in refs {
                                local.push((seg_idx, r));
                            }
                        }
                        (local, more, ptrunc)
                    })
                    .collect()
            } else {
                let mut local = Vec::new();
                let mut more = false;
                let mut ptrunc = false;
                for seg_idx in ranges[0].clone() {
                    if aborted() {
                        return (SearchOutcome::Cancelled, false);
                    }
                    let seg = &self.inner.segments[seg_idx];
                    let (refs, had_more, p_trunc) = seg.reader.search_refs(
                        &clauses,
                        &allowed_roots,
                        &seg.deleted,
                        corpus_docs,
                        avg_dl,
                        seg_limit,
                        &aborted,
                    );
                    if had_more {
                        more = true;
                    }
                    if p_trunc {
                        ptrunc = true;
                    }
                    for r in refs {
                        local.push((seg_idx, r));
                    }
                }
                vec![(local, more, ptrunc)]
            };
            if aborted() {
                return (SearchOutcome::Cancelled, false);
            }

            let mut any_more = false;
            let mut all_refs: Vec<(usize, SegmentHitRef)> = Vec::new();
            for (part, more, ptrunc) in collected {
                if more {
                    any_more = true;
                }
                if ptrunc {
                    any_prefix_trunc = true;
                }
                all_refs.extend(part);
            }
            all_refs.sort_by(|a, b| {
                b.1.score
                    .total_cmp(&a.1.score)
                    .then_with(|| a.1.doc_id.cmp(&b.1.doc_id))
            });

            let mut lut_vec: Option<Vec<u16>> = None;
            let mut caches: HashMap<usize, HashMap<usize, Vec<u8>>> = HashMap::new();
            let mut accepted: Vec<TextHit> = Vec::with_capacity(limit.min(all_refs.len()));
            for (seg_idx, r) in all_refs {
                if aborted() {
                    return (SearchOutcome::Cancelled, false);
                }
                let seg = &self.inner.segments[seg_idx];
                let lut_buf = lut_vec.get_or_insert_with(|| vec![0u16; HUFF_LUT_SIZE]);
                let lut: &mut [u16; HUFF_LUT_SIZE] =
                    lut_buf.as_mut_slice().try_into().expect("lut size matches");
                let seg_cache = caches.entry(seg_idx).or_default();
                let Some((path_str, text)) =
                    seg.reader
                        .read_doc_cached_opt(r.local_doc, with_excerpts, seg_cache, lut)
                else {
                    continue;
                };
                let pbuf = PathBuf::from(&path_str);
                if !accept_path(&pbuf) {
                    continue;
                }
                let excerpt = if with_excerpts {
                    lazy_excerpt_unicode_safe(&text, &needle_folded, 120)
                } else {
                    String::new()
                };
                // Final permission/cancellation fence before emitting an authorized row (A36-01).
                if aborted() {
                    return (SearchOutcome::Cancelled, false);
                }
                let root_id = self
                    .inner
                    .root_names
                    .get(&r.root_idx)
                    .cloned()
                    .unwrap_or_default();
                accepted.push(TextHit {
                    doc_id: r.doc_id,
                    root_id,
                    path: pbuf,
                    score_milli: (r.score.max(0.0) * 1000.0).round() as u32,
                    excerpt,
                });
                if accepted.len() >= limit {
                    return (SearchOutcome::Hits(accepted), any_prefix_trunc);
                }
            }
            if !any_more || seg_limit == usize::MAX {
                return (SearchOutcome::Hits(accepted), any_prefix_trunc);
            }
            seg_limit = seg_limit.saturating_mul(4);
        }
    }
}

const HOT_KEYS_CAP: usize = 1_024;

pub struct AtonIndex {
    dir: PathBuf,
    manifest: Manifest,
    live_map: Option<CompactLiveMap>,
    /// Tiny bounded recent-write overlay (<100 KiB) so repeated cold saves skip `.paths` scans.
    hot_keys: HashMap<(u32, String), (usize, u32, u64)>,
    snapshot: RwLock<AtonSnapshot>,
    permission_rev: Arc<AtomicU64>,
}

impl AtonIndex {
    /// Instant memory-mapped open without scanning `DocMeta` pages when manifest stats exist.
    pub fn open(dir: &Path) -> Result<Self, AtonError> {
        std::fs::create_dir_all(dir)?;
        let manifest_path = dir.join(MANIFEST_FILE);
        let mut manifest: Manifest = if manifest_path.exists() {
            let text = std::fs::read_to_string(&manifest_path)?;
            let m: Manifest = serde_json::from_str(&text)
                .map_err(|e| AtonError::Corrupt(format!("invalid manifest: {e}")))?;
            if m.version != 5 {
                return Err(AtonError::UnsupportedVersion(m.version));
            }
            m
        } else {
            Manifest::default()
        };

        let mut loaded = Vec::with_capacity(manifest.segments.len());
        let have_stats = manifest.segments.is_empty() || manifest.total_doc_len > 0 || manifest.live_docs == 0;
        let mut total_live = manifest.live_docs;
        let mut total_len = manifest.total_doc_len;
        if !have_stats {
            total_live = 0;
            total_len = 0;
        }
        let mut max_doc_id = manifest.doc_id_hwm;

        for entry in &manifest.segments {
            let reader = Arc::new(SegmentReader::open(&dir.join(&entry.file))?);
            let mut deleted = vec![false; reader.header.doc_count as usize];
            for &d in &entry.deleted {
                if let Some(slot) = deleted.get_mut(d as usize) {
                    *slot = true;
                }
            }
            if !have_stats {
                for d in 0..reader.header.doc_count {
                    if deleted[d as usize] {
                        continue;
                    }
                    if let Some(m) = reader.doc_meta(d) {
                        max_doc_id = max_doc_id.max(m.doc_id);
                        total_live += 1;
                        total_len += m.doc_len as u64;
                    }
                }
            }
            loaded.push(LoadedSegment { reader, deleted: Arc::new(deleted) });
        }

        manifest.doc_id_hwm = max_doc_id;
        manifest.live_docs = total_live;
        manifest.total_doc_len = total_len;
        let root_names: HashMap<u32, String> =
            manifest.roots.iter().map(|(k, &v)| (v, k.clone())).collect();
        let avg_doc_len = if total_live == 0 { 1.0 } else { total_len as f32 / total_live as f32 };
        let permission_rev = Arc::new(AtomicU64::new(1));
        let inner = Arc::new(SnapshotInner {
            segments: loaded,
            roots: manifest.roots.clone(),
            root_names,
            live_docs: total_live,
            total_doc_len: total_len,
            avg_doc_len,
        });
        Ok(Self {
            dir: dir.to_path_buf(),
            manifest,
            live_map: None,
            hot_keys: HashMap::new(),
            snapshot: RwLock::new(AtonSnapshot {
                inner,
                permission_rev: permission_rev.clone(),
            }),
            permission_rev,
        })
    }

    pub fn verify_all(&self) -> Result<(), AtonError> {
        let snap = self.snapshot();
        for seg in &snap.inner.segments {
            seg.reader.verify_integrity()?;
        }
        Ok(())
    }

    pub fn snapshot(&self) -> AtonSnapshot {
        self.snapshot.read().clone()
    }

    pub fn bump_permission_rev(&self) -> u64 {
        self.permission_rev.fetch_add(1, Ordering::AcqRel) + 1
    }

    pub fn segment_count(&self) -> usize {
        self.manifest.segments.len()
    }

    /// Releases the writer-side `live_map` cache when indexing goes idle.
    pub fn release_writer_state(&mut self) {
        self.live_map = None;
    }

    /// Merges the smallest segments directly (zero re-tokenization, zero `dump_live_docs`,
    /// block-level raw store copy-through, staged manifest commit before mutating `self`).
    pub fn merge_small_segments_if_needed(&mut self, max_segments: usize) -> Result<bool, AtonError> {
        if self.manifest.segments.len() <= max_segments {
            return Ok(false);
        }
        let mut by_size: Vec<(usize, u32)> = self
            .manifest
            .segments
            .iter()
            .enumerate()
            .map(|(i, s)| (i, s.doc_count))
            .collect();
        by_size.sort_by_key(|&(_, count)| count);
        let merge_target = (self.manifest.segments.len() - max_segments + 6).min(by_size.len());
        let mut merge_indices: Vec<usize> = by_size.into_iter().take(merge_target).map(|(i, _)| i).collect();
        merge_indices.sort_unstable();
        let mut merge_mask = vec![false; self.manifest.segments.len()];
        for &idx in &merge_indices {
            merge_mask[idx] = true;
        }
        let mut old_to_new: Vec<Option<usize>> = vec![None; self.manifest.segments.len()];

        let snap = self.snapshot();
        let mut old_files = Vec::with_capacity(merge_indices.len());
        let mut keep_entries = Vec::with_capacity(self.manifest.segments.len());
        let mut keep_loaded = Vec::with_capacity(self.manifest.segments.len());
        let mut removed_live = 0usize;
        let mut removed_len = 0u64;
        let mut merged_live_est = 0usize;

        for (i, seg) in snap.inner.segments.iter().enumerate() {
            if merge_mask[i] {
                let entry = &self.manifest.segments[i];
                old_files.push(entry.file.clone());
                if entry.deleted.is_empty() {
                    let c = seg.reader.header.doc_count as usize;
                    removed_live += c;
                    merged_live_est += c;
                    removed_len = removed_len.saturating_add(seg.reader.header.total_doc_len);
                } else {
                    let mut seg_live = seg.reader.header.doc_count as usize;
                    let mut seg_len = seg.reader.header.total_doc_len;
                    for d in 0..seg.reader.header.doc_count {
                        if seg.deleted.get(d as usize).copied().unwrap_or(false) {
                            seg_live = seg_live.saturating_sub(1);
                            if let Some(m) = seg.reader.doc_meta(d) {
                                seg_len = seg_len.saturating_sub(m.doc_len as u64);
                            }
                        }
                    }
                    removed_live += seg_live;
                    merged_live_est += seg_live;
                    removed_len = removed_len.saturating_add(seg_len);
                }
            } else {
                old_to_new[i] = Some(keep_entries.len());
                keep_entries.push(self.manifest.segments[i].clone());
                keep_loaded.push(LoadedSegment {
                    reader: seg.reader.clone(),
                    deleted: seg.deleted.clone(),
                });
            }
        }

        // Split `merge_indices` into 1 or 2 CONTIGUOUS balanced groups by doc count so large merges
        // run in parallel via `rayon` with ZERO combined `Vec<InputDoc>` buffer AND preserve
        // sequential `doc_id`s (`META_FLAG_SEQ_DOC_ID`), eliminating the 8 B/doc side array!
        let mut groups: Vec<Vec<usize>> = Vec::with_capacity(2);
        if merged_live_est >= 32_768 && merge_indices.len() >= 2 {
            let half = merged_live_est / 2;
            let mut acc = 0usize;
            let mut split = 1usize;
            for (k, &si) in merge_indices.iter().enumerate() {
                acc += self.manifest.segments[si].doc_count as usize;
                if acc >= half && k + 1 < merge_indices.len() {
                    split = k + 1;
                    break;
                }
            }
            groups.push(merge_indices[..split].to_vec());
            groups.push(merge_indices[split..].to_vec());
        } else {
            groups.push(merge_indices);
        }

        let base_id = self.manifest.next_seg_id;
        let dir = self.dir.clone();
        let seg_paths: Vec<PathBuf> = self
            .manifest
            .segments
            .iter()
            .map(|e| dir.join(&e.file))
            .collect();
        let jobs: Vec<(Vec<usize>, String)> = groups
            .into_iter()
            .enumerate()
            .map(|(gi, g)| (g, format!("seg_{:06}.aton", base_id + gi as u64)))
            .collect();

        let built_res: Result<Vec<(String, Vec<usize>, super::segment::DirectMergeOutput, Option<Arc<SegmentReader>>)>, AtonError> =
            if jobs.len() > 1 {
                jobs.par_iter()
                    .map(|(g, out_file)| {
                        let out_path = dir.join(out_file);
                        let inputs: Vec<(&Path, &SegmentReader, &[bool])> = g
                            .iter()
                            .map(|&si| {
                                (
                                    seg_paths[si].as_path(),
                                    snap.inner.segments[si].reader.as_ref(),
                                    snap.inner.segments[si].deleted.as_slice(),
                                )
                            })
                            .collect();
                        let mout = merge_segments_direct(&inputs, &out_path)?;
                        let reader = if mout.doc_count > 0 {
                            Some(Arc::new(SegmentReader::open(&out_path)?))
                        } else {
                            None
                        };
                        Ok((out_file.clone(), g.clone(), mout, reader))
                    })
                    .collect()
            } else {
                jobs.iter()
                    .map(|(g, out_file)| {
                        let out_path = dir.join(out_file);
                        let inputs: Vec<(&Path, &SegmentReader, &[bool])> = g
                            .iter()
                            .map(|&si| {
                                (
                                    seg_paths[si].as_path(),
                                    snap.inner.segments[si].reader.as_ref(),
                                    snap.inner.segments[si].deleted.as_slice(),
                                )
                            })
                            .collect();
                        let mout = merge_segments_direct(&inputs, &out_path)?;
                        let reader = if mout.doc_count > 0 {
                            Some(Arc::new(SegmentReader::open(&out_path)?))
                        } else {
                            None
                        };
                        Ok((out_file.clone(), g.clone(), mout, reader))
                    })
                    .collect()
            };

        let built = match built_res {
            Ok(b) => b,
            Err(e) => {
                for (_, out_file) in &jobs {
                    let p = self.dir.join(out_file);
                    let _ = std::fs::remove_file(&p);
                    let _ = std::fs::remove_file(p.with_extension("paths"));
                    let _ = std::fs::remove_file(p.with_extension("aton.tmp"));
                    let _ = std::fs::remove_file(p.with_extension("paths.tmp"));
                }
                return Err(e);
            }
        };

        let mut new_files: Vec<String> = Vec::with_capacity(built.len());
        let mut added_live = 0usize;
        let mut added_len = 0u64;
        let mut merged_remap: Vec<Option<(usize, Vec<u32>)>> = vec![None; self.manifest.segments.len()];

        for (seg_file, group_indices, mout, reader_opt) in built {
            if let Some(reader) = reader_opt {
                let new_seg_idx = keep_entries.len();
                let count = mout.doc_count;
                added_live += count;
                added_len = added_len.saturating_add(mout.total_doc_len);
                new_files.push(seg_file.clone());
                keep_entries.push(SegmentEntry {
                    file: seg_file,
                    doc_count: count as u32,
                    deleted: Vec::new(),
                });
                keep_loaded.push(LoadedSegment {
                    reader,
                    deleted: Arc::new(vec![false; count]),
                });
                for (si, lmap) in group_indices.into_iter().zip(mout.local_maps.into_iter()) {
                    merged_remap[si] = Some((new_seg_idx, lmap));
                }
            }
        }

        // Incremental totals derived from prior snapshot minus merged live inputs plus verified outputs.
        let live_docs = snap.inner.live_docs.saturating_sub(removed_live).saturating_add(added_live);
        let total_len = snap.inner.total_doc_len.saturating_sub(removed_len).saturating_add(added_len);

        // Stage manifest changes on a clone and commit durably BEFORE mutating `self`!
        let mut next_manifest = self.manifest.clone();
        next_manifest.next_seg_id = base_id + jobs.len() as u64;
        next_manifest.segments = keep_entries;
        next_manifest.generation += 1;
        next_manifest.live_docs = live_docs;
        next_manifest.total_doc_len = total_len;
        if let Err(e) = self.save_manifest_value(&next_manifest) {
            for f in new_files {
                let p = self.dir.join(&f);
                let _ = std::fs::remove_file(&p);
                let _ = std::fs::remove_file(p.with_extension("paths"));
            }
            return Err(e);
        }
        self.manifest = next_manifest;
        self.hot_keys.clear();

        if let Some(map) = self.live_map.as_mut() {
            let remap_refs: Vec<Option<(usize, &[u32])>> = merged_remap
                .iter()
                .map(|o| o.as_ref().map(|(ns, v)| (*ns, v.as_slice())))
                .collect();
            map.remap_after_merge(&old_to_new, &remap_refs);
        }

        let root_names: HashMap<u32, String> =
            self.manifest.roots.iter().map(|(k, &v)| (v, k.clone())).collect();
        let avg_doc_len = if live_docs == 0 { 1.0 } else { total_len as f32 / live_docs as f32 };
        *self.snapshot.write() = AtonSnapshot {
            inner: Arc::new(SnapshotInner {
                segments: keep_loaded,
                roots: self.manifest.roots.clone(),
                root_names,
                live_docs,
                total_doc_len: total_len,
                avg_doc_len,
            }),
            permission_rev: self.permission_rev.clone(),
        };
        for f in old_files {
            let p = self.dir.join(&f);
            let _ = std::fs::remove_file(&p);
            let _ = std::fs::remove_file(p.with_extension("paths"));
        }
        Ok(true)
    }

    fn ensure_live_map(&mut self) -> &mut CompactLiveMap {
        if self.live_map.is_none() {
            let mut map = CompactLiveMap::new();
            let snap = self.snapshot();
            for (seg_idx, seg) in snap.inner.segments.iter().enumerate() {
                let seg_path = self.manifest.segments.get(seg_idx).map(|e| self.dir.join(&e.file));
                let used_sidecar = seg_path.as_deref().is_some_and(|p| {
                    try_visit_paths_sidecar(p, &seg.reader, |d, m, path| {
                        if !seg.deleted[d as usize] {
                            map.insert_unchecked_or_overflow(
                                m.root_idx,
                                path,
                                seg_idx,
                                d,
                                m.generation,
                                &snap.inner.segments,
                            );
                        }
                    })
                });
                if !used_sidecar {
                    seg.reader.visit_all_paths(|d, m, p| {
                        if !seg.deleted[d as usize] {
                            map.insert_unchecked_or_overflow(
                                m.root_idx,
                                p,
                                seg_idx,
                                d,
                                m.generation,
                                &snap.inner.segments,
                            );
                        }
                    });
                }
            }
            self.live_map = Some(map);
        }
        self.live_map.as_mut().expect("live_map initialized above")
    }

    fn root_idx(&mut self, root_id: &str) -> u32 {
        if let Some(&idx) = self.manifest.roots.get(root_id) {
            return idx;
        }
        let idx = self.manifest.next_root_idx;
        self.manifest.next_root_idx += 1;
        self.manifest.roots.insert(root_id.to_string(), idx);
        idx
    }

    fn save_manifest_value(&self, manifest: &Manifest) -> Result<(), AtonError> {
        let tmp = self.dir.join(format!("{MANIFEST_FILE}.tmp"));
        let dst = self.dir.join(MANIFEST_FILE);
        let mut f = std::fs::File::create(&tmp)?;
        let json = serde_json::to_vec(manifest)
            .map_err(|e| AtonError::Corrupt(format!("manifest serialize: {e}")))?;
        f.write_all(&json)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, &dst)?;
        Ok(())
    }

    fn save_manifest(&self) -> Result<(), AtonError> {
        self.save_manifest_value(&self.manifest)
    }

    /// Inserts/updates a batch; automatically builds immutable segments in parallel
    /// via `rayon` when `docs.len() >= PARALLEL_THRESHOLD`.
    pub fn upsert_batch(&mut self, root_id: &str, items: &[(PathBuf, Fingerprint, String, u64)]) -> usize {
        if items.is_empty() {
            return 0;
        }
        let r_idx = self.root_idx(root_id);
        let mut coalesced: HashMap<String, usize> = HashMap::with_capacity(items.len());
        for (i, (p, _, _, g)) in items.iter().enumerate() {
            let key = p.to_string_lossy().into_owned();
            match coalesced.get(&key) {
                Some(&prev) if items[prev].3 > *g => {}
                _ => {
                    coalesced.insert(key, i);
                }
            }
        }
        let mut indices: Vec<usize> = coalesced.into_values().collect();
        indices.sort_unstable();

        let (docs, to_delete, hwm) = {
            let mut hwm = self.manifest.doc_id_hwm;
            // A37-03: On cold small writes (<= 2048 keys), scan `.paths` sidecars directly
            // for ONLY the incoming keys instead of rebuilding a 1M-entry HashMap!
            let targeted_hits: Option<HashMap<String, (usize, u32, u64)>> =
                if self.live_map.is_none() && indices.len() <= 2_048 && !self.manifest.segments.is_empty() {
                    let owned_keys: Vec<String> = indices
                        .iter()
                        .map(|&i| items[i].0.to_string_lossy().into_owned())
                        .collect();
                    let mut map: HashMap<String, (usize, u32, u64)> = HashMap::new();
                    let mut missing: Vec<&str> = Vec::new();
                    for k in &owned_keys {
                        if let Some(&entry) = self.hot_keys.get(&(r_idx, k.clone())) {
                            map.insert(k.clone(), entry);
                        } else {
                            missing.push(k.as_str());
                        }
                    }
                    if missing.is_empty() {
                        Some(map)
                    } else {
                        let target_set: std::collections::HashSet<&str> = missing.into_iter().collect();
                        let snap = self.snapshot();
                        let ranges = segment_ranges(snap.inner.segments.len(), 4);
                        let res: Option<Vec<(usize, Vec<(String, u32, u64)>)>> = ranges
                            .par_iter()
                            .map(|range| {
                                let mut out = Vec::new();
                                for seg_idx in range.clone() {
                                    let seg_path = self.dir.join(&self.manifest.segments[seg_idx].file);
                                    let seg = &snap.inner.segments[seg_idx];
                                    let found = try_lookup_paths_sidecar(&seg_path, &seg.reader, r_idx, &target_set)?;
                                    out.push((seg_idx, found));
                                }
                                Some(out)
                            })
                            .collect::<Option<Vec<_>>>()
                            .map(|parts| parts.into_iter().flatten().collect());
                        res.map(|per_seg| {
                            for (seg_idx, hits) in per_seg {
                                let seg = &snap.inner.segments[seg_idx];
                                for (p, local_d, generation) in hits {
                                    if !seg.deleted.get(local_d as usize).copied().unwrap_or(false) {
                                        match map.get(&p) {
                                            Some(&(_, _, old_g)) if old_g > generation => {}
                                            _ => {
                                                map.insert(p, (seg_idx, local_d, generation));
                                            }
                                        }
                                    }
                                }
                            }
                            map
                        })
                    }
                } else {
                    None
                };

            let mut doc_refs: Vec<(u64, u64, String, usize)> = Vec::with_capacity(indices.len());
            let mut to_delete: Vec<(usize, u32)> = Vec::new();
            if let Some(hits) = targeted_hits {
                for i in indices {
                    let (path, _, _, generation) = &items[i];
                    let p_str = path.to_string_lossy().into_owned();
                    if let Some(&(seg_idx, local_d, old_gen)) = hits.get(&p_str) {
                        if old_gen > *generation {
                            continue;
                        }
                        to_delete.push((seg_idx, local_d));
                    }
                    hwm += 1;
                    doc_refs.push((hwm, *generation, p_str, i));
                }
            } else {
                let snap = self.snapshot();
                let live_map = self.ensure_live_map();
                for i in indices {
                    let (path, _, _, generation) = &items[i];
                    let p_str = path.to_string_lossy().into_owned();
                    if let Some((seg_idx, local_d, old_gen)) =
                        live_map.get_verified(r_idx, &p_str, &snap.inner.segments)
                    {
                        if old_gen > *generation {
                            continue;
                        }
                        to_delete.push((seg_idx, local_d));
                    }
                    hwm += 1;
                    doc_refs.push((hwm, *generation, p_str, i));
                }
            }
            (doc_refs, to_delete, hwm)
        };
        if docs.is_empty() {
            return 0;
        }

        let written = docs.len();
        let dir = self.dir.clone();
        let base_seg_id = self.manifest.next_seg_id;
        let base_seg_idx = self.manifest.segments.len();

        // A37-02: Only split into 64K chunks for very large single-call batches (>= 16,384 docs).
        // Splitting 10K streaming batches into 2x5K doubled segment count and merge amplification.
        let chunk_ranges: Vec<(usize, usize, String)> = if written >= 16_384 && written > PARALLEL_CHUNK_DOCS {
            let mut out = Vec::new();
            let mut start = 0usize;
            let mut id = base_seg_id;
            while start < written {
                let end = (start + PARALLEL_CHUNK_DOCS).min(written);
                out.push((start, end, format!("seg_{id:06}.aton")));
                id += 1;
                start = end;
            }
            out
        } else {
            vec![(0, written, format!("seg_{base_seg_id:06}.aton"))]
        };

        // Write immutable segments in parallel borrowing text directly from `items` (zero clone!).
        let built: Result<Vec<(String, usize, Arc<SegmentReader>)>, AtonError> = chunk_ranges
            .par_iter()
            .map(|(start, end, file)| {
                let path = dir.join(file);
                let refs: Vec<InputDocRef<'_>> = docs[*start..*end]
                    .iter()
                    .map(|(doc_id, generation, p_str, item_idx)| InputDocRef {
                        doc_id: *doc_id,
                        root_idx: r_idx,
                        generation: *generation,
                        path: p_str.as_str(),
                        text: items[*item_idx].2.as_str(),
                    })
                    .collect();
                write_segment_ref(&path, &refs)?;
                let reader = Arc::new(SegmentReader::open(&path)?);
                Ok((file.clone(), end - start, reader))
            })
            .collect();
        let Ok(new_built) = built else {
            return 0;
        };

        // A33-04: stage manifest changes on a clone and commit durably BEFORE mutating self!
        let mut next_manifest = self.manifest.clone();
        for &(seg_idx, local_d) in &to_delete {
            if let Some(s) = next_manifest.segments.get_mut(seg_idx) {
                s.deleted.push(local_d);
            }
        }
        next_manifest.next_seg_id = base_seg_id + new_built.len() as u64;
        next_manifest.generation += 1;
        next_manifest.doc_id_hwm = hwm;

        let old = self.snapshot();
        let mut del_by_seg: HashMap<usize, Vec<u32>> = HashMap::new();
        for &(seg_idx, local_d) in &to_delete {
            del_by_seg.entry(seg_idx).or_default().push(local_d);
        }
        let mut new_segs: Vec<LoadedSegment> = Vec::with_capacity(old.inner.segments.len() + new_built.len());
        let mut live_docs = old.inner.live_docs;
        let mut total_doc_len = old.inner.total_doc_len;
        for (s_idx, s) in old.inner.segments.iter().enumerate() {
            let deleted = if let Some(dels) = del_by_seg.get(&s_idx) {
                let mut v = (*s.deleted).clone();
                for &d in dels {
                    if let Some(slot) = v.get_mut(d as usize)
                        && !*slot
                    {
                        *slot = true;
                        live_docs = live_docs.saturating_sub(1);
                        if let Some(m) = s.reader.doc_meta(d) {
                            total_doc_len = total_doc_len.saturating_sub(m.doc_len as u64);
                        }
                    }
                }
                Arc::new(v)
            } else {
                s.deleted.clone()
            };
            new_segs.push(LoadedSegment { reader: s.reader.clone(), deleted });
        }

        let mut new_files: Vec<String> = Vec::with_capacity(new_built.len());
        let mut new_entries: Vec<(usize, usize)> = Vec::with_capacity(new_built.len());
        for (offset, (seg_file, count, reader)) in new_built.into_iter().enumerate() {
            let seg_idx = base_seg_idx + offset;
            total_doc_len = total_doc_len.saturating_add(reader.header.total_doc_len);
            live_docs += count;
            new_files.push(seg_file.clone());
            next_manifest.segments.push(SegmentEntry {
                file: seg_file,
                doc_count: count as u32,
                deleted: Vec::new(),
            });
            new_entries.push((seg_idx, count));
            new_segs.push(LoadedSegment {
                reader,
                deleted: Arc::new(vec![false; count]),
            });
        }
        next_manifest.live_docs = live_docs;
        next_manifest.total_doc_len = total_doc_len;
        if self.save_manifest_value(&next_manifest).is_err() {
            for f in new_files {
                let p = self.dir.join(&f);
                let _ = std::fs::remove_file(&p);
                let _ = std::fs::remove_file(p.with_extension("paths"));
            }
            return 0;
        }
        self.manifest = next_manifest;

        // Only update live_map if it was already materialized — cold targeted writes stay low-RAM!
        let mut docs_iter = docs.into_iter();
        for (seg_idx, count) in new_entries {
            for local_d in 0..count {
                if let Some((_, generation, path, _)) = docs_iter.next() {
                    if let Some(live_map) = self.live_map.as_mut() {
                        live_map.insert_after_lookup(
                            r_idx,
                            &path,
                            seg_idx,
                            local_d as u32,
                            generation,
                            &new_segs,
                        );
                    }
                    if self.hot_keys.len() >= HOT_KEYS_CAP
                        && !self.hot_keys.contains_key(&(r_idx, path.clone()))
                    {
                        self.hot_keys.clear();
                    }
                    if self.hot_keys.len() < HOT_KEYS_CAP
                        || self.hot_keys.contains_key(&(r_idx, path.clone()))
                    {
                        self.hot_keys.insert((r_idx, path), (seg_idx, local_d as u32, generation));
                    }
                }
            }
        }

        let root_names: HashMap<u32, String> =
            self.manifest.roots.iter().map(|(k, &v)| (v, k.clone())).collect();
        let avg_doc_len = if live_docs == 0 { 1.0 } else { total_doc_len as f32 / live_docs as f32 };
        let inner = Arc::new(SnapshotInner {
            segments: new_segs,
            roots: self.manifest.roots.clone(),
            root_names,
            live_docs,
            total_doc_len,
            avg_doc_len,
        });
        *self.snapshot.write() = AtonSnapshot {
            inner,
            permission_rev: self.permission_rev.clone(),
        };
        written
    }

    /// Bounded multi-worker streaming ingest (A37-02): builds `max_workers` consecutive
    /// `chunk_docs` segments in parallel per wave, commits durably in order, and calls
    /// `merge_small_segments_if_needed(max_segments)` without doubling segment count.
    pub fn upsert_stream_bounded(
        &mut self,
        root_id: &str,
        items: &[(PathBuf, Fingerprint, String, u64)],
        chunk_docs: usize,
        max_workers: usize,
        max_segments: usize,
    ) -> Result<usize, AtonError> {
        if items.is_empty() {
            return Ok(0);
        }
        let step = chunk_docs.max(1).saturating_mul(max_workers.max(1));
        let mut total = 0usize;
        let mut pos = 0usize;
        while pos < items.len() {
            let wave_end = (pos + step).min(items.len());
            let wave = &items[pos..wave_end];
            // Coalesce inside the wave cleanly via existing upsert_wave with explicit chunk_docs.
            total += self.upsert_wave(root_id, wave, chunk_docs.max(1))?;
            self.merge_small_segments_if_needed(max_segments)?;
            pos = wave_end;
        }
        Ok(total)
    }

    fn upsert_wave(
        &mut self,
        root_id: &str,
        items: &[(PathBuf, Fingerprint, String, u64)],
        chunk_docs: usize,
    ) -> Result<usize, AtonError> {
        if items.is_empty() {
            return Ok(0);
        }
        if items.len() <= chunk_docs {
            return Ok(self.upsert_batch(root_id, items));
        }
        let r_idx = self.root_idx(root_id);
        let mut coalesced: HashMap<String, usize> = HashMap::with_capacity(items.len());
        for (i, (p, _, _, g)) in items.iter().enumerate() {
            let key = p.to_string_lossy().into_owned();
            match coalesced.get(&key) {
                Some(&prev) if items[prev].3 > *g => {}
                _ => {
                    coalesced.insert(key, i);
                }
            }
        }
        let mut indices: Vec<usize> = coalesced.into_values().collect();
        indices.sort_unstable();

        let (docs, to_delete, hwm) = {
            let mut hwm = self.manifest.doc_id_hwm;
            let snap = self.snapshot();
            let live_map = self.ensure_live_map();
            let mut docs: Vec<(u64, u64, String, usize)> = Vec::with_capacity(indices.len());
            let mut to_delete: Vec<(usize, u32)> = Vec::new();
            for i in indices {
                let (path, _, _, generation) = &items[i];
                let p_str = path.to_string_lossy().into_owned();
                if let Some((seg_idx, local_d, old_gen)) =
                    live_map.get_verified(r_idx, &p_str, &snap.inner.segments)
                {
                    if old_gen > *generation {
                        continue;
                    }
                    to_delete.push((seg_idx, local_d));
                }
                hwm += 1;
                docs.push((hwm, *generation, p_str, i));
            }
            (docs, to_delete, hwm)
        };
        if docs.is_empty() {
            return Ok(0);
        }
        let written = docs.len();
        let dir = self.dir.clone();
        let base_seg_id = self.manifest.next_seg_id;
        let base_seg_idx = self.manifest.segments.len();
        let mut chunk_ranges = Vec::new();
        let mut start = 0usize;
        let mut id = base_seg_id;
        while start < written {
            let end = (start + chunk_docs).min(written);
            chunk_ranges.push((start, end, format!("seg_{id:06}.aton")));
            id += 1;
            start = end;
        }
        let new_built: Vec<(String, usize, Arc<SegmentReader>)> = chunk_ranges
            .par_iter()
            .map(|(s, e, file)| {
                let path = dir.join(file);
                let refs: Vec<InputDocRef<'_>> = docs[*s..*e]
                    .iter()
                    .map(|(doc_id, generation, p_str, item_idx)| InputDocRef {
                        doc_id: *doc_id,
                        root_idx: r_idx,
                        generation: *generation,
                        path: p_str.as_str(),
                        text: items[*item_idx].2.as_str(),
                    })
                    .collect();
                write_segment_ref(&path, &refs)?;
                let reader = Arc::new(SegmentReader::open(&path)?);
                Ok((file.clone(), e - s, reader))
            })
            .collect::<Result<Vec<_>, AtonError>>()?;
        let mut next_manifest = self.manifest.clone();
        for &(seg_idx, local_d) in &to_delete {
            if let Some(s) = next_manifest.segments.get_mut(seg_idx) {
                s.deleted.push(local_d);
            }
        }
        next_manifest.next_seg_id = base_seg_id + new_built.len() as u64;
        next_manifest.generation += 1;
        next_manifest.doc_id_hwm = hwm;

        let old = self.snapshot();
        let mut del_by_seg: HashMap<usize, Vec<u32>> = HashMap::new();
        for &(seg_idx, local_d) in &to_delete {
            del_by_seg.entry(seg_idx).or_default().push(local_d);
        }
        let mut new_segs: Vec<LoadedSegment> = Vec::with_capacity(old.inner.segments.len() + new_built.len());
        let mut live_docs = old.inner.live_docs;
        let mut total_doc_len = old.inner.total_doc_len;
        for (s_idx, s) in old.inner.segments.iter().enumerate() {
            let deleted = if let Some(dels) = del_by_seg.get(&s_idx) {
                let mut v = (*s.deleted).clone();
                for &d in dels {
                    if let Some(slot) = v.get_mut(d as usize)
                        && !*slot
                    {
                        *slot = true;
                        live_docs = live_docs.saturating_sub(1);
                        if let Some(m) = s.reader.doc_meta(d) {
                            total_doc_len = total_doc_len.saturating_sub(m.doc_len as u64);
                        }
                    }
                }
                Arc::new(v)
            } else {
                s.deleted.clone()
            };
            new_segs.push(LoadedSegment { reader: s.reader.clone(), deleted });
        }
        let mut new_files = Vec::with_capacity(new_built.len());
        let mut new_entries = Vec::with_capacity(new_built.len());
        for (offset, (seg_file, count, reader)) in new_built.into_iter().enumerate() {
            total_doc_len = total_doc_len.saturating_add(reader.header.total_doc_len);
            live_docs += count;
            new_files.push(seg_file.clone());
            next_manifest.segments.push(SegmentEntry {
                file: seg_file,
                doc_count: count as u32,
                deleted: Vec::new(),
            });
            new_entries.push((base_seg_idx + offset, count));
            new_segs.push(LoadedSegment {
                reader,
                deleted: Arc::new(vec![false; count]),
            });
        }
        next_manifest.live_docs = live_docs;
        next_manifest.total_doc_len = total_doc_len;
        if let Err(e) = self.save_manifest_value(&next_manifest) {
            for f in new_files {
                let p = self.dir.join(&f);
                let _ = std::fs::remove_file(&p);
                let _ = std::fs::remove_file(p.with_extension("paths"));
            }
            return Err(e);
        }
        self.manifest = next_manifest;
        if let Some(live_map) = self.live_map.as_mut() {
            let mut docs_iter = docs.into_iter();
            for (seg_idx, count) in new_entries {
                for local_d in 0..count {
                    if let Some((_, generation, path, _)) = docs_iter.next() {
                        live_map.insert_after_lookup(
                            r_idx,
                            &path,
                            seg_idx,
                            local_d as u32,
                            generation,
                            &new_segs,
                        );
                    }
                }
            }
        }
        let root_names: HashMap<u32, String> =
            self.manifest.roots.iter().map(|(k, &v)| (v, k.clone())).collect();
        let avg_doc_len = if live_docs == 0 { 1.0 } else { total_doc_len as f32 / live_docs as f32 };
        *self.snapshot.write() = AtonSnapshot {
            inner: Arc::new(SnapshotInner {
                segments: new_segs,
                roots: self.manifest.roots.clone(),
                root_names,
                live_docs,
                total_doc_len,
                avg_doc_len,
            }),
            permission_rev: self.permission_rev.clone(),
        };
        Ok(written)
    }

    pub fn compact(&mut self) -> Result<(), AtonError> {
        if self.manifest.segments.len() <= 1
            && self.manifest.segments.iter().all(|s| s.deleted.is_empty())
        {
            return Ok(());
        }
        let old_files: Vec<String> = self.manifest.segments.iter().map(|s| s.file.clone()).collect();
        let all_live: Vec<InputDoc> = {
            let snap = self.snapshot();
            snap.inner
                .segments
                .iter()
                .flat_map(|s| s.reader.dump_live_docs(&s.deleted))
                .collect()
        };
        let mut new_segs = Vec::new();
        let mut loaded = Vec::new();
        let mut total_len = 0u64;
        let total_live = all_live.len();
        if !all_live.is_empty() {
            let seg_file = format!("seg_{:06}.aton", self.manifest.next_seg_id);
            let seg_path = self.dir.join(&seg_file);
            write_segment(&seg_path, &all_live)?;
            let reader = Arc::new(SegmentReader::open(&seg_path)?);
            total_len = reader.header.total_doc_len;
            self.manifest.next_seg_id += 1;
            new_segs.push(SegmentEntry {
                file: seg_file,
                doc_count: total_live as u32,
                deleted: Vec::new(),
            });
            loaded.push(LoadedSegment {
                reader,
                deleted: Arc::new(vec![false; total_live]),
            });
        }
        self.manifest.segments = new_segs;
        self.manifest.generation += 1;
        self.manifest.live_docs = total_live;
        self.manifest.total_doc_len = total_len;
        self.save_manifest()?;
        self.live_map = None;
        self.hot_keys.clear();
        let root_names: HashMap<u32, String> =
            self.manifest.roots.iter().map(|(k, &v)| (v, k.clone())).collect();
        let avg_doc_len = if total_live == 0 { 1.0 } else { total_len as f32 / total_live as f32 };
        *self.snapshot.write() = AtonSnapshot {
            inner: Arc::new(SnapshotInner {
                segments: loaded,
                roots: self.manifest.roots.clone(),
                root_names,
                live_docs: total_live,
                total_doc_len: total_len,
                avg_doc_len,
            }),
            permission_rev: self.permission_rev.clone(),
        };
        for f in old_files {
            let p = self.dir.join(&f);
            let _ = std::fs::remove_file(&p);
            let _ = std::fs::remove_file(p.with_extension("paths"));
        }
        Ok(())
    }
}

impl LexicalIndex for AtonIndex {
    fn upsert_text(
        &mut self,
        root_id: &str,
        path: PathBuf,
        fingerprint: Fingerprint,
        text: &str,
        generation: u64,
    ) -> IndexStatus {
        let n = self.upsert_batch(root_id, &[(path, fingerprint, text.to_string(), generation)]);
        if n == 1 { IndexStatus::Indexed } else { IndexStatus::Changed }
    }

    fn remove_root(&mut self, root_id: &str) {
        self.bump_permission_rev();
        let Some(&r_idx) = self.manifest.roots.get(root_id) else {
            return;
        };
        let old = self.snapshot();
        let mut changed = false;
        let mut live_docs = old.inner.live_docs;
        let mut total_doc_len = old.inner.total_doc_len;
        let mut new_segs = Vec::with_capacity(old.inner.segments.len());

        for (seg_idx, s) in old.inner.segments.iter().enumerate() {
            let mut v = (*s.deleted).clone();
            let mut seg_changed = false;
            for d in 0..s.reader.header.doc_count {
                if !v[d as usize]
                    && let Some(m) = s.reader.doc_meta(d)
                    && m.root_idx == r_idx
                {
                    v[d as usize] = true;
                    self.manifest.segments[seg_idx].deleted.push(d);
                    live_docs = live_docs.saturating_sub(1);
                    total_doc_len = total_doc_len.saturating_sub(m.doc_len as u64);
                    seg_changed = true;
                    changed = true;
                }
            }
            new_segs.push(LoadedSegment {
                reader: s.reader.clone(),
                deleted: if seg_changed { Arc::new(v) } else { s.deleted.clone() },
            });
        }
        if changed {
            // Invalidate live_map lazily rather than scanning 1M entries under lock on revoke.
            self.live_map = None;
            self.hot_keys.retain(|&(ri, _), _| ri != r_idx);
            self.manifest.generation += 1;
            self.manifest.live_docs = live_docs;
            self.manifest.total_doc_len = total_doc_len;
            let _ = self.save_manifest();
            let avg_doc_len = if live_docs == 0 { 1.0 } else { total_doc_len as f32 / live_docs as f32 };
            *self.snapshot.write() = AtonSnapshot {
                inner: Arc::new(SnapshotInner {
                    segments: new_segs,
                    roots: old.inner.roots.clone(),
                    root_names: old.inner.root_names.clone(),
                    live_docs,
                    total_doc_len,
                    avg_doc_len,
                }),
                permission_rev: self.permission_rev.clone(),
            };
        }
    }

    fn search(&self, query: &str, granted_roots: &[String], limit: usize) -> Vec<TextHit> {
        let snap = self.snapshot();
        let rev = snap.permission_rev();
        snap.search_filtered(query, granted_roots, limit, rev, true, &|| false)
            .into_hits()
    }

    fn doc_count(&self) -> usize {
        self.snapshot().doc_count()
    }
}
