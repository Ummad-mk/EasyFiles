//! HyperSearch 3.0 content-index coordinator.
//!
//! Design invariants:
//! - Completely independent from the existing filename indexer (`rf-win::indexer`).
//! - Defaults off (`Settings::content_index_enabled == false`): zero startup work,
//!   zero background threads, zero open handles and zero extra idle RAM when disabled.
//! - **Lock-free reader / single writer separation** (H3-03): searches clone a
//!   `TantivySnapshot` under a nanosecond `RwLock` read and never block on commits,
//!   reloads or segment merges. Distinguishes `Busy` / `Cancelled` / `Unavailable`
//!   from genuine empty results.
//! - **Bounded extraction & separate commit cadence** (H3-04): flushes at 256 docs
//!   OR 8 MiB of text (never 512 MiB bursts) and commits every 10,000 docs or 2 s.
//! - **Controlled merges & idle writer release** (H3-06): only compacts when
//!   segment count > 8 or deleted ratio >= 20%, and drops the 32 MiB writer arena
//!   immediately when idle.
//! - **Iterative refill filtering** (H3-07): excludes folders and `*.easyvault`
//!   containers at index time and search time without starving past 320 hits.
//! - **Load-adaptive throttling** (H3-13): lowers Windows thread priority and
//!   pauses during heavy file transfers, Energy Saver or >= 90% memory pressure.

use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, UNIX_EPOCH};

use rf_core::entry::fold_case;
use rf_core::operation::{Fingerprint, TimePrecision};
use rf_core::query::Query;
use rf_core::textindex::{
    ExtractionBudget, FolderIndexReport, LexicalIndex, MAX_BATCH_BYTES, MAX_BATCH_DOCS,
    MAX_TEXT_BYTES, MemoryBm25Index, SearchOutcome, TextHit, extract_utf8_bounded,
};

/// Conservative per-root file cap for background indexing.
const MAX_CONTENT_FILES_PER_ROOT: usize = 50_000;
/// Separate Tantivy commit cadence (H3-04).
const COMMIT_DOC_THRESHOLD: usize = 10_000;
const COMMIT_MAX_ELAPSED: Duration = Duration::from_secs(2);
/// Pause sleep slice when throttled by transfers, battery saver or memory pressure.
const THROTTLE_SLEEP: Duration = Duration::from_millis(250);
/// Compaction thresholds (H3-06).
#[cfg(feature = "tantivy-index")]
const COMPACT_MAX_SEGMENTS: usize = 8;
#[cfg(feature = "tantivy-index")]
const COMPACT_MAX_DELETED_RATIO: f32 = 0.20;

#[cfg(feature = "tantivy-index")]
type ActiveBackend = rf_core::tantivy_index::TantivyIndex;
#[cfg(all(not(feature = "tantivy-index"), feature = "sqlite-fts"))]
type ActiveBackend = rf_core::sqlite_index_opt::SqliteFtsOptIndex;
#[cfg(all(not(feature = "tantivy-index"), not(feature = "sqlite-fts")))]
type ActiveBackend = MemoryBm25Index;

#[cfg(feature = "tantivy-index")]
#[derive(Clone)]
struct SnapshotHandle {
    snap: rf_core::tantivy_index::TantivySnapshot,
    excluded_prefixes: Arc<Vec<String>>,
    perm_rev: u64,
}

#[cfg(feature = "tantivy-index")]
static SNAPSHOT: parking_lot::RwLock<Option<SnapshotHandle>> = parking_lot::RwLock::new(None);

#[derive(Clone)]
struct AtonSnapshotHandle {
    snap: rf_core::aton::AtonSnapshot,
    excluded_prefixes: Arc<Vec<String>>,
    perm_rev: u64,
}

static ATON_SNAPSHOT: parking_lot::RwLock<Option<AtonSnapshotHandle>> =
    parking_lot::RwLock::new(None);

/// Max segments before streaming ATON ingestion merges small tail segments.
const ATON_MAX_SEGMENTS: usize = 18;
/// ATON 4.1 initial-crawl wave limits (A41-02 / A41-05): groups extracted docs up
/// to 10K docs or 24 MiB so initial builds emit ~10 durable manifest syncs per 100K
/// docs instead of ~391 while keeping incoming memory bounded.
const ATON_WAVE_MAX_DOCS: usize = 10_000;
const ATON_WAVE_MAX_BYTES: usize = 24 * 1024 * 1024;
/// Validated bounded worker policy for ATON 4.1 streaming builds.
const ATON_MAX_WORKERS: usize = 2;

struct WriterState {
    index: Option<ActiveBackend>,
    /// Experimental opt-in ATON engine (`content_aton/`). Never loaded alongside `index`.
    aton_index: Option<rf_core::aton::AtonIndex>,
    indexed_roots: Vec<String>,
    excluded_prefixes: Arc<Vec<String>>,
    /// Per-root USN journal checkpoints `(journal_id, next_usn)` (H3-12).
    #[cfg(windows)]
    usn_checkpoints: HashMap<String, (u64, i64)>,
    last_report: FolderIndexReport,
}

static WRITER: OnceLock<Mutex<WriterState>> = OnceLock::new();
static ENABLED: AtomicBool = AtomicBool::new(false);
static USE_ATON: AtomicBool = AtomicBool::new(false);
static INDEXING: AtomicBool = AtomicBool::new(false);
static GENERATION: AtomicU64 = AtomicU64::new(0);
static SEARCH_GEN: AtomicU64 = AtomicU64::new(0);
static PERM_REV: AtomicU64 = AtomicU64::new(1);
static ACTIVE_TRANSFERS: AtomicUsize = AtomicUsize::new(0);
static LAST_SEARCH_US: AtomicU64 = AtomicU64::new(0);
static LAST_SEARCH_HITS: AtomicUsize = AtomicUsize::new(0);
static LAST_PREFIX_TRUNCATED: AtomicBool = AtomicBool::new(false);

/// Privacy-safe content-search diagnostics (A39-01): contains no paths, queries or text.
#[allow(dead_code)]
#[derive(Debug, Clone, Copy)]
pub(crate) struct ContentDiagnostics {
    pub enabled: bool,
    pub backend: &'static str,
    pub indexing: bool,
    pub last_search_us: u64,
    pub last_hits: usize,
    pub last_prefix_truncated: bool,
    pub last_failed: usize,
    pub aton_docs: usize,
}

#[allow(dead_code)]
pub(crate) fn diagnostics() -> ContentDiagnostics {
    let enabled = is_enabled();
    let use_aton = USE_ATON.load(Ordering::Acquire);
    let backend = if !enabled {
        "off"
    } else if use_aton {
        "aton"
    } else {
        #[cfg(feature = "tantivy-index")]
        { "tantivy" }
        #[cfg(all(not(feature = "tantivy-index"), feature = "sqlite-fts"))]
        { "sqlite" }
        #[cfg(all(not(feature = "tantivy-index"), not(feature = "sqlite-fts")))]
        { "memory" }
    };
    let aton_docs = if enabled && use_aton {
        ATON_SNAPSHOT.read().as_ref().map_or(0, |h| h.snap.doc_count())
    } else {
        0
    };
    let last_failed = WRITER
        .get()
        .and_then(|c| c.try_lock().ok())
        .map_or(0, |g| g.last_report.failed);
    ContentDiagnostics {
        enabled,
        backend,
        indexing: is_indexing(),
        last_search_us: LAST_SEARCH_US.load(Ordering::Relaxed),
        last_hits: LAST_SEARCH_HITS.load(Ordering::Relaxed),
        last_prefix_truncated: LAST_PREFIX_TRUNCATED.load(Ordering::Relaxed),
        last_failed,
        aton_docs,
    }
}

fn writer_state() -> &'static Mutex<WriterState> {
    WRITER.get_or_init(|| {
        Mutex::new(WriterState {
            index: None,
            aton_index: None,
            indexed_roots: Vec::new(),
            excluded_prefixes: Arc::new(Vec::new()),
            #[cfg(windows)]
            usn_checkpoints: HashMap::new(),
            last_report: FolderIndexReport::default(),
        })
    })
}

fn index_dir() -> PathBuf {
    let base = std::env::var_os("EASYFILES_CONFIG_DIR").map(PathBuf::from);
    #[cfg(windows)]
    let base = base.or_else(rf_win::portable::data_dir);
    match base {
        Some(cfg) => cfg.join("index"),
        None => std::env::var_os("LOCALAPPDATA")
            .map_or_else(std::env::temp_dir, PathBuf::from)
            .join("easyfiles")
            .join("index"),
    }
}

fn root_key(path: &Path) -> String {
    fold_case(&path.to_string_lossy().replace('/', "\\"))
        .trim_end_matches('\\')
        .to_string()
}

fn is_excluded_path(path: &Path, excluded_prefixes: &[String]) -> bool {
    if path
        .components()
        .any(|c| fold_case(&c.as_os_str().to_string_lossy()).ends_with(".easyvault"))
    {
        return true;
    }
    if excluded_prefixes.is_empty() {
        return false;
    }
    let norm = root_key(path);
    excluded_prefixes
        .iter()
        .any(|ex| norm == *ex || norm.starts_with(&format!("{ex}\\")))
}

/// Checks Windows Energy Saver flag without extra dependencies (H3-13).
#[cfg(windows)]
fn battery_saver_active() -> bool {
    #[repr(C)]
    struct SystemPowerStatus {
        ac_line_status: u8,
        battery_flag: u8,
        battery_life_percent: u8,
        system_status_flag: u8,
        battery_life_time: u32,
        battery_full_life_time: u32,
    }
    unsafe extern "system" {
        fn GetSystemPowerStatus(status: *mut SystemPowerStatus) -> i32;
    }
    let mut s = SystemPowerStatus {
        ac_line_status: 255,
        battery_flag: 255,
        battery_life_percent: 255,
        system_status_flag: 0,
        battery_life_time: u32::MAX,
        battery_full_life_time: u32::MAX,
    };
    unsafe { GetSystemPowerStatus(&mut s) != 0 && s.system_status_flag == 1 }
}

#[cfg(not(windows))]
fn battery_saver_active() -> bool {
    false
}

/// Checks Windows physical memory pressure (>= 90% load pauses indexing, H3-13).
#[cfg(windows)]
fn low_memory_pressure() -> bool {
    #[repr(C)]
    struct MemoryStatusEx {
        dw_length: u32,
        dw_memory_load: u32,
        ull_total_phys: u64,
        ull_avail_phys: u64,
        ull_total_page_file: u64,
        ull_avail_page_file: u64,
        ull_total_virtual: u64,
        ull_avail_virtual: u64,
        ull_avail_extended_virtual: u64,
    }
    unsafe extern "system" {
        fn GlobalMemoryStatusEx(buf: *mut MemoryStatusEx) -> i32;
    }
    let mut m = MemoryStatusEx {
        dw_length: std::mem::size_of::<MemoryStatusEx>() as u32,
        dw_memory_load: 0,
        ull_total_phys: 0,
        ull_avail_phys: 0,
        ull_total_page_file: 0,
        ull_avail_page_file: 0,
        ull_total_virtual: 0,
        ull_avail_virtual: 0,
        ull_avail_extended_virtual: 0,
    };
    unsafe { GlobalMemoryStatusEx(&mut m) != 0 && m.dw_memory_load >= 90 }
}

#[cfg(not(windows))]
fn low_memory_pressure() -> bool {
    false
}

/// Lowers background indexer thread priority so interactive filename search wins CPU.
#[cfg(windows)]
fn lower_current_thread_priority() {
    const THREAD_PRIORITY_BELOW_NORMAL: i32 = -1;
    unsafe extern "system" {
        fn GetCurrentThread() -> isize;
        fn SetThreadPriority(thread: isize, priority: i32) -> i32;
    }
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
}

#[cfg(not(windows))]
fn lower_current_thread_priority() {}

fn should_throttle() -> bool {
    ACTIVE_TRANSFERS.load(Ordering::Relaxed) > 0 || battery_saver_active() || low_memory_pressure()
}

/// Updates whether content indexing is enabled, which engine is selected (`use_aton`),
/// and applies excluded folders. Never keeps Tantivy and ATON loaded simultaneously.
/// When disabled, immediately bumps permission rev, clears snapshots and drops all handles.
pub(crate) fn configure(enabled: bool, use_aton: bool, excluded_folders: Vec<PathBuf>) {
    let was_enabled = ENABLED.swap(enabled, Ordering::AcqRel);
    let was_aton = USE_ATON.swap(use_aton, Ordering::AcqRel);
    let engine_changed = was_aton != use_aton;
    let mut excluded: Vec<String> = excluded_folders
        .iter()
        .map(|p| root_key(p))
        .filter(|s| !s.is_empty())
        .collect();
    excluded.sort();
    excluded.dedup();
    let excluded_arc = Arc::new(excluded);

    let new_rev = PERM_REV.fetch_add(1, Ordering::AcqRel) + 1;
    if let Some(cell) = WRITER.get()
        && let Ok(guard) = cell.try_lock()
    {
        #[cfg(feature = "tantivy-index")]
        if let Some(backend) = guard.index.as_ref() {
            backend.bump_permission_rev();
        }
        if let Some(aton) = guard.aton_index.as_ref() {
            aton.bump_permission_rev();
        }
    }

    if !enabled {
        GENERATION.fetch_add(1, Ordering::AcqRel);
        SEARCH_GEN.fetch_add(1, Ordering::AcqRel);
        #[cfg(feature = "tantivy-index")]
        {
            *SNAPSHOT.write() = None;
        }
        *ATON_SNAPSHOT.write() = None;
        if let Some(cell) = WRITER.get()
            && let Ok(mut guard) = cell.lock()
        {
            guard.index = None;
            guard.aton_index = None;
            guard.indexed_roots.clear();
            guard.excluded_prefixes = excluded_arc;
        }
        return;
    }

    if engine_changed {
        GENERATION.fetch_add(1, Ordering::AcqRel);
        SEARCH_GEN.fetch_add(1, Ordering::AcqRel);
        if use_aton {
            #[cfg(feature = "tantivy-index")]
            {
                *SNAPSHOT.write() = None;
            }
        } else {
            *ATON_SNAPSHOT.write() = None;
        }
        if let Some(cell) = WRITER.get()
            && let Ok(mut guard) = cell.lock()
        {
            if use_aton {
                guard.index = None;
            } else {
                guard.aton_index = None;
            }
            guard.indexed_roots.clear();
            guard.excluded_prefixes = excluded_arc;
            return;
        }
    }

    #[cfg(feature = "tantivy-index")]
    if let Some(slot) = SNAPSHOT.write().as_mut() {
        slot.excluded_prefixes = excluded_arc.clone();
        slot.perm_rev = new_rev;
    }
    if let Some(slot) = ATON_SNAPSHOT.write().as_mut() {
        slot.excluded_prefixes = excluded_arc.clone();
        slot.perm_rev = new_rev;
    }
    if was_enabled {
        if let Some(cell) = WRITER.get()
            && let Ok(mut guard) = cell.lock()
        {
            guard.excluded_prefixes = excluded_arc;
        }
    } else if let Ok(mut guard) = writer_state().lock() {
        guard.excluded_prefixes = excluded_arc;
    }
}

pub(crate) fn set_active_transfers(count: usize) {
    ACTIVE_TRANSFERS.store(count, Ordering::Relaxed);
}

pub(crate) fn is_enabled() -> bool {
    ENABLED.load(Ordering::Acquire)
}

pub(crate) fn is_aton_active() -> bool {
    ENABLED.load(Ordering::Acquire) && USE_ATON.load(Ordering::Acquire)
}

pub(crate) fn is_indexing() -> bool {
    INDEXING.load(Ordering::Relaxed)
}

pub(crate) fn cancel_pending_searches() {
    SEARCH_GEN.fetch_add(1, Ordering::AcqRel);
}

fn open_backend_or_recover() -> Option<ActiveBackend> {
    #[cfg(feature = "tantivy-index")]
    {
        let base = index_dir();
        let dir = base.join("content_tantivy");
        match rf_core::tantivy_index::TantivyIndex::open(
            &dir,
            rf_core::tantivy_index::DEFAULT_WRITER_MEMORY_BYTES,
            rf_core::tantivy_index::DEFAULT_WRITER_THREADS,
        ) {
            Ok(idx) => return Some(idx),
            Err(err) => {
                log::warn!("content_tantivy failed to open ({err}); quarantining and recreating");
                if dir.exists() {
                    rf_core::backup_corrupt(&dir);
                }
                return rf_core::tantivy_index::TantivyIndex::open(
                    &dir,
                    rf_core::tantivy_index::DEFAULT_WRITER_MEMORY_BYTES,
                    rf_core::tantivy_index::DEFAULT_WRITER_THREADS,
                )
                .ok();
            }
        }
    }
    #[cfg(all(not(feature = "tantivy-index"), feature = "sqlite-fts"))]
    {
        let base = index_dir();
        let db = base.join("content_fts_opt.db");
        match rf_core::sqlite_index_opt::SqliteFtsOptIndex::open(&db) {
            Ok(idx) => return Some(idx),
            Err(err) => {
                log::warn!("content_fts_opt.db failed to open ({err}); quarantining and recreating");
                if db.exists() {
                    rf_core::backup_corrupt(&db);
                }
                return rf_core::sqlite_index_opt::SqliteFtsOptIndex::open(&db).ok();
            }
        }
    }
    #[cfg(all(not(feature = "tantivy-index"), not(feature = "sqlite-fts")))]
    {
        Some(MemoryBm25Index::new())
    }
}

fn open_aton_or_recover() -> Option<rf_core::aton::AtonIndex> {
    let dir = index_dir().join("content_aton");
    match rf_core::aton::AtonIndex::open(&dir) {
        Ok(idx) => Some(idx),
        Err(err) => {
            log::warn!("content_aton failed to open ({err}); quarantining and recreating");
            if dir.exists() {
                rf_core::backup_corrupt(&dir);
            }
            rf_core::aton::AtonIndex::open(&dir).ok()
        }
    }
}

fn publish_aton_snapshot(aton: &rf_core::aton::AtonIndex, excluded: Arc<Vec<String>>) {
    let snap = aton.snapshot();
    let perm_rev = PERM_REV.load(Ordering::Acquire);
    *ATON_SNAPSHOT.write() = Some(AtonSnapshotHandle {
        snap,
        excluded_prefixes: excluded,
        perm_rev,
    });
}

/// Flushes buffered docs to ATON 4.1 under the writer lock, re-checking
/// generation and exclusion rules so revoked roots or switched backends never
/// receive delayed writes (A41-05). Propagates errors into `combined.failed`.
fn flush_aton_batch(
    guard: &mut WriterState,
    root_key: &str,
    items: &mut Vec<(PathBuf, Fingerprint, String, u64)>,
    expected_gen: u64,
    is_initial: bool,
    publish: bool,
    combined: &mut FolderIndexReport,
) -> usize {
    if items.is_empty() {
        return 0;
    }
    if !is_enabled() || !USE_ATON.load(Ordering::Acquire) || GENERATION.load(Ordering::Acquire) != expected_gen {
        items.clear();
        return 0;
    }
    let exc = guard.excluded_prefixes.clone();
    // Re-filter against latest exclusions in case the user added one during extraction.
    items.retain(|(p, _, _, _)| !is_excluded_path(p, &exc));
    if items.is_empty() {
        return 0;
    }
    let Some(aton) = guard.aton_index.as_mut() else {
        items.clear();
        return 0;
    };
    let written = if is_initial {
        match aton.upsert_stream_bounded(
            root_key,
            items,
            ATON_WAVE_MAX_DOCS,
            ATON_MAX_WORKERS,
            ATON_MAX_SEGMENTS,
        ) {
            Ok(n) => {
                if n == 0 && !items.is_empty() {
                    combined.failed += 1;
                    log::warn!("ATON 4.1 initial wave wrote 0 of {} docs", items.len());
                }
                n
            }
            Err(err) => {
                combined.failed += items.len();
                log::warn!("ATON 4.1 streaming upsert/merge failed: {err}");
                0
            }
        }
    } else {
        let n = aton.upsert_batch(root_key, items);
        if n == 0 && !items.is_empty() {
            combined.failed += 1;
            log::warn!("ATON 4.1 incremental batch wrote 0 of {} docs", items.len());
        }
        n
    };
    combined.indexed += written;
    if publish {
        if let Err(err) = aton.merge_small_segments_if_needed(ATON_MAX_SEGMENTS) {
            combined.failed += 1;
            log::warn!("ATON 4.1 segment merge failed: {err}");
        }
        publish_aton_snapshot(aton, exc);
    }
    items.clear();
    written
}

#[cfg(feature = "tantivy-index")]
fn publish_snapshot(backend: &rf_core::tantivy_index::TantivyIndex, excluded: Arc<Vec<String>>) {
    let snap = backend.snapshot();
    let perm_rev = PERM_REV.load(Ordering::Acquire);
    *SNAPSHOT.write() = Some(SnapshotHandle {
        snap,
        excluded_prefixes: excluded,
        perm_rev,
    });
}

fn record_migration_marker() {
    #[cfg(feature = "tantivy-index")]
    {
        let base = index_dir();
        let legacy = base.join("content_fts.db");
        let marker = base.join("content_migration.json");
        if legacy.exists() && !marker.exists() {
            let payload = serde_json::json!({
                "backend": "tantivy_h3",
                "migrated_from": "content_fts.db",
                "legacy_preserved": true,
            });
            let _ = std::fs::write(marker, payload.to_string());
        }
    }
}

fn stage_batch(
    backend: &mut ActiveBackend,
    root_id: &str,
    batch: &[(PathBuf, Fingerprint, String, u64)],
    is_initial: bool,
) -> usize {
    #[cfg(feature = "tantivy-index")]
    {
        if is_initial {
            backend.stage_new_docs(root_id, batch)
        } else {
            backend.upsert_batch(root_id, batch)
        }
    }
    #[cfg(all(not(feature = "tantivy-index"), feature = "sqlite-fts"))]
    {
        let _ = is_initial;
        backend.upsert_batch(root_id, batch)
    }
    #[cfg(all(not(feature = "tantivy-index"), not(feature = "sqlite-fts")))]
    {
        let _ = is_initial;
        let mut count = 0;
        for (p, fp, text, generation) in batch {
            if backend.upsert_text(root_id, p.clone(), fp.clone(), text, *generation)
                == rf_core::textindex::IndexStatus::Indexed
            {
                count += 1;
            }
        }
        count
    }
}

fn commit_and_publish(backend: &mut ActiveBackend, excluded: &Arc<Vec<String>>) {
    #[cfg(feature = "tantivy-index")]
    {
        if backend.commit_and_publish() {
            publish_snapshot(backend, excluded.clone());
        }
    }
    #[cfg(not(feature = "tantivy-index"))]
    {
        let _ = (backend, excluded);
    }
}

fn finish_indexing_pass(backend: &mut ActiveBackend, excluded: &Arc<Vec<String>>) {
    #[cfg(feature = "tantivy-index")]
    {
        let _ = backend.commit_and_publish();
        if !should_throttle() && backend.should_compact(COMPACT_MAX_SEGMENTS, COMPACT_MAX_DELETED_RATIO) {
            let _ = backend.optimize();
        }
        backend.release_writer();
        publish_snapshot(backend, excluded.clone());
    }
    #[cfg(all(not(feature = "tantivy-index"), feature = "sqlite-fts"))]
    {
        let _ = excluded;
        if !should_throttle() {
            let _ = backend.optimize();
        }
    }
    #[cfg(all(not(feature = "tantivy-index"), not(feature = "sqlite-fts")))]
    {
        let _ = (backend, excluded);
    }
}

/// Ensures the granted roots are scheduled for bounded, low-priority background
/// content indexing when `content_index_enabled` is on. Returns immediately.
pub(crate) fn ensure_roots_indexed(granted_roots: Vec<PathBuf>) {
    if !is_enabled() || granted_roots.is_empty() {
        return;
    }
    let mut keys: Vec<(String, PathBuf)> = granted_roots
        .into_iter()
        .map(|p| (root_key(&p), p))
        .collect();
    keys.sort_by(|a, b| a.0.cmp(&b.0));
    keys.dedup_by(|a, b| a.0 == b.0);
    let wanted: Vec<String> = keys.iter().map(|(k, _)| k.clone()).collect();

    let use_aton_now = USE_ATON.load(Ordering::Acquire);
    if let Ok(guard) = writer_state().try_lock()
        && ((use_aton_now && guard.aton_index.is_some()) || (!use_aton_now && guard.index.is_some()))
        && guard.indexed_roots == wanted
    {
        return;
    }
    if INDEXING
        .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
        .is_err()
    {
        return;
    }
    let next_gen = GENERATION.fetch_add(1, Ordering::AcqRel) + 1;
    let spawned = std::thread::Builder::new()
        .name("easyfiles-content-index".into())
        .spawn(move || {
            lower_current_thread_priority();
            let active_aton = USE_ATON.load(Ordering::Acquire);
            let excluded = {
                let Ok(mut guard) = writer_state().lock() else {
                    INDEXING.store(false, Ordering::Release);
                    return;
                };
                if !is_enabled() || GENERATION.load(Ordering::Acquire) != next_gen {
                    INDEXING.store(false, Ordering::Release);
                    return;
                }
                if active_aton {
                    guard.index = None;
                    if guard.aton_index.is_none() {
                        guard.aton_index = open_aton_or_recover();
                    }
                } else {
                    guard.aton_index = None;
                    if guard.index.is_none() {
                        guard.index = open_backend_or_recover();
                    }
                }
                let wanted_set: HashSet<&str> = wanted.iter().map(String::as_str).collect();
                let revoked: Vec<String> = guard
                    .indexed_roots
                    .iter()
                    .filter(|old| !wanted_set.contains(old.as_str()))
                    .cloned()
                    .collect();
                let exc = guard.excluded_prefixes.clone();
                if active_aton {
                    if let Some(aton) = guard.aton_index.as_mut() {
                        for old in &revoked {
                            aton.remove_root(old);
                        }
                        if !revoked.is_empty() || ATON_SNAPSHOT.read().is_none() {
                            publish_aton_snapshot(aton, exc.clone());
                        }
                    }
                } else if let Some(backend) = guard.index.as_mut() {
                    for old in &revoked {
                        backend.remove_root(old);
                    }
                    #[cfg(feature = "tantivy-index")]
                    if !revoked.is_empty() || SNAPSHOT.read().is_none() {
                        publish_snapshot(backend, exc.clone());
                    }
                }
                guard.indexed_roots.retain(|k| wanted_set.contains(k.as_str()));
                exc
            };

            let mut combined = FolderIndexReport::default();
            for (key, root) in keys {
                if !is_enabled() || GENERATION.load(Ordering::Acquire) != next_gen {
                    break;
                }
                // H3-12: check Windows USN journal checkpoint for already-indexed roots.
                #[cfg(windows)]
                let skip_unchanged = {
                    let prev = writer_state()
                        .lock()
                        .ok()
                        .and_then(|g| g.usn_checkpoints.get(&key).copied());
                    if let (Some((jid, from_usn)), Some(cur)) = (prev, rf_win::usn::query(&root))
                        && cur.id == jid
                    {
                        match rf_win::usn::changed_folders(&root, jid, from_usn, 4096) {
                            Ok((changed, next_usn)) => {
                                if let Ok(mut g) = writer_state().lock() {
                                    g.usn_checkpoints.insert(key.clone(), (jid, next_usn));
                                }
                                changed.is_empty()
                            }
                            Err(_) => false,
                        }
                    } else {
                        false
                    }
                };
                #[cfg(not(windows))]
                let skip_unchanged = false;
                if skip_unchanged {
                    continue;
                }

                #[cfg(windows)]
                let new_usn = rf_win::usn::query(&root).map(|j| (j.id, j.next));

                let is_initial = writer_state()
                    .lock()
                    .ok()
                    .is_some_and(|g| !g.indexed_roots.contains(&key));
                let mut stack = vec![root];
                let mut seen = 0usize;
                let mut batch: Vec<(PathBuf, Fingerprint, String, u64)> = Vec::with_capacity(MAX_BATCH_DOCS);
                // A41-05: during initial ATON builds, group 256-doc extraction slices into
                // bounded waves (<= 10K docs / 24 MiB / 2 s) to eliminate ~390 redundant manifest syncs.
                let mut aton_wave: Vec<(PathBuf, Fingerprint, String, u64)> = Vec::new();
                let mut aton_wave_bytes: usize = 0;
                // H3-04: enforce BOTH 256-doc AND 8 MiB byte cap during extraction.
                let mut budget = ExtractionBudget::new(MAX_BATCH_DOCS, MAX_BATCH_BYTES);
                let mut docs_since_commit = 0usize;
                let mut last_commit = Instant::now();

                while let Some(dir) = stack.pop() {
                    if !is_enabled() || GENERATION.load(Ordering::Acquire) != next_gen || seen >= MAX_CONTENT_FILES_PER_ROOT {
                        break;
                    }
                    while should_throttle() {
                        if !is_enabled() || GENERATION.load(Ordering::Acquire) != next_gen {
                            break;
                        }
                        std::thread::sleep(THROTTLE_SLEEP);
                    }
                    let Ok(rd) = std::fs::read_dir(&dir) else {
                        combined.failed += 1;
                        continue;
                    };
                    for entry in rd.flatten() {
                        if !is_enabled() || GENERATION.load(Ordering::Acquire) != next_gen || seen >= MAX_CONTENT_FILES_PER_ROOT {
                            break;
                        }
                        let path = entry.path();
                        if is_excluded_path(&path, &excluded) {
                            combined.skipped_vault += 1;
                            continue;
                        }
                        let Ok(meta) = std::fs::symlink_metadata(&path) else {
                            combined.failed += 1;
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
                            combined.skipped_unsupported += 1;
                            continue;
                        }
                        let Ok(file) = std::fs::File::open(&path) else {
                            combined.failed += 1;
                            continue;
                        };
                        let mut buf = Vec::new();
                        if file.take(MAX_TEXT_BYTES as u64).read_to_end(&mut buf).is_err() {
                            combined.failed += 1;
                            continue;
                        }
                        let Some(text) = extract_utf8_bounded(&buf, MAX_TEXT_BYTES) else {
                            combined.skipped_binary += 1;
                            continue;
                        };
                        let modified_ms = meta
                            .modified()
                            .ok()
                            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                            .map_or(0, |d| d.as_millis() as i64);
                        let fp = Fingerprint::from_meta(meta.len(), modified_ms, TimePrecision::SubSecond);
                        let text_len = text.len();
                        if active_aton && is_initial {
                            aton_wave_bytes = aton_wave_bytes.saturating_add(text_len);
                            aton_wave.push((path, fp, text, next_gen));
                            let slice_full = budget.record(text_len);
                            let wave_due = aton_wave.len() >= ATON_WAVE_MAX_DOCS
                                || aton_wave_bytes >= ATON_WAVE_MAX_BYTES
                                || (slice_full && last_commit.elapsed() >= COMMIT_MAX_ELAPSED);
                            if wave_due {
                                if let Ok(mut guard) = writer_state().lock() {
                                    flush_aton_batch(
                                        &mut guard,
                                        &key,
                                        &mut aton_wave,
                                        next_gen,
                                        true,
                                        true,
                                        &mut combined,
                                    );
                                }
                                aton_wave_bytes = 0;
                                last_commit = Instant::now();
                            }
                            if slice_full {
                                budget.reset();
                            }
                            continue;
                        }
                        batch.push((path, fp, text, next_gen));
                        if budget.record(text_len) {
                            if let Ok(mut guard) = writer_state().lock() {
                                if active_aton {
                                    let staged = flush_aton_batch(
                                        &mut guard,
                                        &key,
                                        &mut batch,
                                        next_gen,
                                        false,
                                        false,
                                        &mut combined,
                                    );
                                    docs_since_commit += staged;
                                    if docs_since_commit >= COMMIT_DOC_THRESHOLD
                                        || last_commit.elapsed() >= COMMIT_MAX_ELAPSED
                                    {
                                        let exc = guard.excluded_prefixes.clone();
                                        if let Some(aton) = guard.aton_index.as_mut() {
                                            if let Err(err) = aton.merge_small_segments_if_needed(ATON_MAX_SEGMENTS) {
                                                combined.failed += 1;
                                                log::warn!("ATON 4.1 segment merge failed: {err}");
                                            }
                                            publish_aton_snapshot(aton, exc);
                                        }
                                        docs_since_commit = 0;
                                        last_commit = Instant::now();
                                    }
                                } else if let Some(backend) = guard.index.as_mut() {
                                    let staged = stage_batch(backend, &key, &batch, is_initial);
                                    combined.indexed += staged;
                                    docs_since_commit += staged;
                                    if is_initial
                                        && (docs_since_commit >= COMMIT_DOC_THRESHOLD
                                            || last_commit.elapsed() >= COMMIT_MAX_ELAPSED)
                                    {
                                        commit_and_publish(backend, &excluded);
                                        docs_since_commit = 0;
                                        last_commit = Instant::now();
                                    }
                                }
                            }
                            batch.clear();
                            budget.reset();
                        }
                    }
                }
                if !aton_wave.is_empty()
                    && let Ok(mut guard) = writer_state().lock()
                {
                    flush_aton_batch(
                        &mut guard,
                        &key,
                        &mut aton_wave,
                        next_gen,
                        true,
                        true,
                        &mut combined,
                    );
                }
                if !batch.is_empty()
                    && is_enabled()
                    && GENERATION.load(Ordering::Acquire) == next_gen
                    && let Ok(mut guard) = writer_state().lock()
                {
                    if active_aton {
                        flush_aton_batch(
                            &mut guard,
                            &key,
                            &mut batch,
                            next_gen,
                            false,
                            false,
                            &mut combined,
                        );
                    } else if let Some(backend) = guard.index.as_mut() {
                        combined.indexed += stage_batch(backend, &key, &batch, is_initial);
                    }
                }
                if is_enabled()
                    && GENERATION.load(Ordering::Acquire) == next_gen
                    && let Ok(mut guard) = writer_state().lock()
                {
                    if !guard.indexed_roots.contains(&key) {
                        guard.indexed_roots.push(key.clone());
                        guard.indexed_roots.sort();
                    }
                    #[cfg(windows)]
                    if let Some(cp) = new_usn {
                        guard.usn_checkpoints.insert(key, cp);
                    }
                }
            }

            if is_enabled()
                && GENERATION.load(Ordering::Acquire) == next_gen
                && let Ok(mut guard) = writer_state().lock()
            {
                if active_aton {
                    let exc = guard.excluded_prefixes.clone();
                    if let Some(aton) = guard.aton_index.as_mut() {
                        if !should_throttle()
                            && let Err(err) = aton.merge_small_segments_if_needed(ATON_MAX_SEGMENTS)
                        {
                            combined.failed += 1;
                            log::warn!("ATON 4.1 final segment merge failed: {err}");
                        }
                        aton.release_writer_state();
                        publish_aton_snapshot(aton, exc);
                    }
                } else if let Some(backend) = guard.index.as_mut() {
                    finish_indexing_pass(backend, &excluded);
                    record_migration_marker();
                }
                guard.last_report = combined;
            }
            INDEXING.store(false, Ordering::Release);
        });
    if spawned.is_err() {
        INDEXING.store(false, Ordering::Release);
    }
}

/// Lock-free search returning explicit [`SearchOutcome`] so contention or
/// cancellation is never confused with a genuine empty result (H3-03).
pub(crate) fn search_content_outcome(
    query: &Query,
    granted_roots: &[PathBuf],
    limit: usize,
    stop: &(dyn Fn() -> bool + Sync),
) -> SearchOutcome {
    if !is_enabled() {
        return SearchOutcome::Unavailable;
    }
    if query.folders_only || granted_roots.is_empty() || limit == 0 {
        return SearchOutcome::Hits(Vec::new());
    }
    if stop() {
        return SearchOutcome::Cancelled;
    }
    let effective = query.effective_roots(granted_roots);
    if effective.is_empty() {
        return SearchOutcome::Hits(Vec::new());
    }
    let root_ids: Vec<String> = effective.iter().map(|p| root_key(p)).collect();
    let combined = if query.requires_content_evidence() {
        let mut terms = Vec::with_capacity(query.content_terms.len() + query.ocr_terms.len());
        terms.extend(query.content_terms.iter().map(String::as_str));
        terms.extend(query.ocr_terms.iter().map(String::as_str));
        terms.join(" ")
    } else {
        query.words_text()
    };
    if combined.trim().is_empty() {
        return SearchOutcome::Hits(Vec::new());
    }

    let my_gen = SEARCH_GEN.fetch_add(1, Ordering::AcqRel) + 1;
    let cancelled = || stop() || !is_enabled() || SEARCH_GEN.load(Ordering::Acquire) != my_gen;

    let requested_prefixes: Vec<String> = query
        .roots
        .iter()
        .map(|r| root_key(Path::new(r)))
        .collect();
    let has_meta = !query.size_filters.is_empty() || !query.date_filters.is_empty();

    let accept_candidate = |path: &Path, exc: &[String]| -> bool {
        if is_excluded_path(path, exc) {
            return false;
        }
        if !requested_prefixes.is_empty() {
            let hp = root_key(path);
            if !requested_prefixes
                .iter()
                .any(|pref| hp == *pref || hp.starts_with(&format!("{pref}\\")))
            {
                return false;
            }
        }
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if !query.matches_name(&name) {
            return false;
        }
        if has_meta {
            let Ok(meta) = std::fs::metadata(path) else {
                return false;
            };
            if !query.size_filters.iter().all(|sf| sf.matches(meta.len())) {
                return false;
            }
            if !query.date_filters.is_empty() {
                let mod_ms = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_millis() as i64);
                let cre_ms = meta
                    .created()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map_or(mod_ms, |d| d.as_millis() as i64);
                let ok = query.date_filters.iter().all(|df| match df.field {
                    rf_core::query::DateField::Modified => df.matches(mod_ms),
                    rf_core::query::DateField::Created => df.matches(cre_ms),
                });
                if !ok {
                    return false;
                }
            }
        }
        true
    };

    if USE_ATON.load(Ordering::Acquire) {
        let Some(handle) = ATON_SNAPSHOT.read().clone() else {
            return if is_indexing() {
                SearchOutcome::Busy
            } else {
                SearchOutcome::Unavailable
            };
        };
        let exc = handle.excluded_prefixes.clone();
        let snap_perm_rev = handle.snap.permission_rev();
        let accept_path = |path: &Path| -> bool { accept_candidate(path, &exc) };
        let t0 = Instant::now();
        let (outcome, truncated) = handle.snap.search_with_status(
            &combined,
            &root_ids,
            limit,
            snap_perm_rev,
            &accept_path,
            true,
            4,
            &cancelled,
        );
        LAST_SEARCH_US.store(t0.elapsed().as_micros() as u64, Ordering::Relaxed);
        LAST_PREFIX_TRUNCATED.store(truncated, Ordering::Relaxed);
        if let SearchOutcome::Hits(ref hits) = outcome {
            LAST_SEARCH_HITS.store(hits.len(), Ordering::Relaxed);
        }
        return outcome;
    }

    #[cfg(feature = "tantivy-index")]
    {
        // Nanosecond read lock only — never blocks on commits, reloads or merges (H3-03).
        let Some(handle) = SNAPSHOT.read().clone() else {
            return if is_indexing() {
                SearchOutcome::Busy
            } else {
                SearchOutcome::Unavailable
            };
        };
        let exc = handle.excluded_prefixes.clone();
        let snap_perm_rev = handle.snap.permission_rev();
        let accept_path = |path: &Path| -> bool { accept_candidate(path, &exc) };
        handle
            .snap
            .search_filtered(&combined, &root_ids, limit, snap_perm_rev, &accept_path, &cancelled)
    }

    #[cfg(not(feature = "tantivy-index"))]
    {
        let Ok(guard) = writer_state().try_lock() else {
            return SearchOutcome::Busy;
        };
        let Some(backend) = guard.index.as_ref() else {
            return SearchOutcome::Unavailable;
        };
        let exc = guard.excluded_prefixes.clone();
        let raw_hits = backend.search(&combined, &root_ids, limit.saturating_mul(16).max(200));
        if cancelled() {
            return SearchOutcome::Cancelled;
        }
        let mut out = Vec::with_capacity(limit.min(raw_hits.len()));
        for hit in raw_hits {
            if accept_candidate(&hit.path, &exc) {
                out.push(hit);
                if out.len() >= limit {
                    break;
                }
            }
        }
        SearchOutcome::Hits(out)
    }
}

pub(crate) fn search_content(
    query: &Query,
    granted_roots: &[PathBuf],
    limit: usize,
    stop: &(dyn Fn() -> bool + Sync),
) -> Vec<TextHit> {
    search_content_outcome(query, granted_roots, limit, stop).into_hits()
}
