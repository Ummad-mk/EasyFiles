//! EasyTimeline: durable operation headers, item records, crash reconciliation
//! and reverse-order inverse planning (TL-01..TL-04).
//!
//! Disabled callers construct nothing and touch no files. When enabled, callers
//! persist an [`Transition::Intent`] record (flushed with `sync_all`) before a
//! protected mutation, then record `Applied`, `Verified` and `Completed` with
//! the actual destination chosen by the move engine (including collision renames).

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::operation::{ErrorCategory, FileRef, Fingerprint, JobOrigin, StepResult};

pub const TIMELINE_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpKind {
    Move,
    Copy,
    Rename,
    RenameBatch,
    Create,
    Recycle,
    Archive,
    Organize,
    Resume,
    Undo,
    Redo,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Transition {
    Intent,
    Applied,
    Verified,
    Completed,
    Unapplied,
    NeedsReview,
    Deferred,
    Failed,
}

impl Transition {
    pub fn is_incomplete(self) -> bool {
        matches!(self, Transition::Intent | Transition::Applied | Transition::Verified | Transition::Deferred)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OperationHeader {
    pub id: u64,
    pub parent_id: Option<u64>,
    pub origin: JobOrigin,
    pub kind: OpKind,
    pub created_ms: i64,
    pub updated_ms: i64,
    pub total: u32,
    pub done: u32,
    pub failed: u32,
    pub skipped: u32,
    /// True if ordinary history recording encountered a write failure gap.
    pub gap: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ItemRecord {
    pub operation_id: u64,
    pub ordinal: u32,
    pub before: FileRef,
    pub expected_before: Fingerprint,
    pub expected_after: Option<FileRef>,
    /// Actual destination chosen by the worker (may differ on collision rename).
    pub actual_after: Option<FileRef>,
    pub post_state: Fingerprint,
    pub transition: Transition,
    pub result: StepResult,
    pub error: ErrorCategory,
    pub inverse: Option<String>,
    pub backup_id: Option<String>,
}

impl ItemRecord {
    pub fn key(&self) -> (u64, u32) {
        (self.operation_id, self.ordinal)
    }
}

/// Evidence collected when inspecting an interrupted move after restart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveEvidence {
    OriginalMatchesTargetAbsent,
    OriginalAbsentTargetVerified,
    BothPresent,
    NeitherPresent,
    IdentityUncertain,
    VolumeOffline,
}

/// Recovery decision table from TL-03. Never repeats a move automatically
/// merely because its completion record is missing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryDecision {
    UnappliedOfferFreshPreview,
    FinalizeWithoutMoving,
    PreserveAndReview,
    DeferUntilReconnect,
}

pub fn reconcile_move(evidence: MoveEvidence) -> RecoveryDecision {
    match evidence {
        MoveEvidence::OriginalMatchesTargetAbsent => RecoveryDecision::UnappliedOfferFreshPreview,
        MoveEvidence::OriginalAbsentTargetVerified => RecoveryDecision::FinalizeWithoutMoving,
        MoveEvidence::BothPresent | MoveEvidence::NeitherPresent | MoveEvidence::IdentityUncertain => RecoveryDecision::PreserveAndReview,
        MoveEvidence::VolumeOffline => RecoveryDecision::DeferUntilReconnect,
    }
}

/// Applies the TL-03 recovery table idempotently to an item record. Calling it
/// again on an already-reconciled record yields the same state and decision.
pub fn reconcile_item(item: &ItemRecord, evidence: MoveEvidence) -> (ItemRecord, RecoveryDecision) {
    let decision = reconcile_move(evidence);
    let mut updated = item.clone();
    match (item.transition, decision) {
        (Transition::Completed, _) => return (updated, RecoveryDecision::FinalizeWithoutMoving),
        (Transition::Unapplied, _) => return (updated, RecoveryDecision::UnappliedOfferFreshPreview),
        (Transition::NeedsReview, _) => return (updated, RecoveryDecision::PreserveAndReview),
        (_, RecoveryDecision::UnappliedOfferFreshPreview) => {
            updated.transition = Transition::Unapplied;
            updated.result = StepResult::Deferred;
            updated.error = ErrorCategory::None;
        }
        (_, RecoveryDecision::FinalizeWithoutMoving) => {
            updated.transition = Transition::Completed;
            updated.result = StepResult::Completed;
            updated.error = ErrorCategory::None;
            if updated.actual_after.is_none() {
                updated.actual_after = updated.expected_after.clone();
            }
        }
        (_, RecoveryDecision::PreserveAndReview) => {
            updated.transition = Transition::NeedsReview;
            updated.result = StepResult::Conflict;
            updated.error = ErrorCategory::IdentityChanged;
        }
        (_, RecoveryDecision::DeferUntilReconnect) => {
            updated.transition = Transition::Deferred;
            updated.result = StepResult::Deferred;
            updated.error = ErrorCategory::VolumeOffline;
        }
    }
    (updated, decision)
}

/// Current filesystem state used when planning reverse-order undo (TL-04).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InverseCheck {
    Ready,
    IdentityChanged,
    DestinationOccupied,
    SourceMissing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InverseStatus {
    Ready,
    SkipConflict,
    SkipIdentityChanged,
    SkipMissing,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InversePlanItem {
    pub operation_id: u64,
    pub ordinal: u32,
    pub from: Option<FileRef>,
    pub to: FileRef,
    pub status: InverseStatus,
    /// True when this step participates in a swap/cycle (e.g. A->B, B->A) so
    /// undo must route through temporary names instead of direct moves.
    pub use_two_phase_temp: bool,
    /// True when the original path is occupied or changed, so restoring to a
    /// different folder is safer than overwriting.
    pub restore_elsewhere_suggested: bool,
}

/// Filter criteria for paging large operation histories (TL-02).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TimelineFilter {
    pub kind: Option<OpKind>,
    pub origin: Option<JobOrigin>,
    pub needs_review_only: bool,
    pub since_ms: Option<i64>,
    pub until_ms: Option<i64>,
    pub folder_prefix: Option<PathBuf>,
}

/// Privacy-safe aggregate summary for redacted exports (TL-06).
/// Contains only counts and timestamps — never paths, names or backup IDs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RedactedTimelineSummary {
    pub version: u32,
    pub operations: usize,
    pub items: usize,
    pub incomplete_items: usize,
    pub gap_operations: usize,
    pub oldest_ms: Option<i64>,
    pub newest_ms: Option<i64>,
    pub by_kind: BTreeMap<String, usize>,
    pub by_transition: BTreeMap<String, usize>,
}

/// Plans inverses in reverse ordinal order so dependent steps unwind safely,
/// flagging swap cycles that require two-phase temporary names (TL-04).
pub fn plan_inverses(items: &[ItemRecord], check: &dyn Fn(&ItemRecord) -> InverseCheck) -> Vec<InversePlanItem> {
    let mut ordered: Vec<&ItemRecord> = items.iter().filter(|i| i.transition == Transition::Completed).collect();
    ordered.sort_by(|a, b| b.ordinal.cmp(&a.ordinal));
    let sources: std::collections::HashSet<&PathBuf> = ordered
        .iter()
        .filter_map(|i| i.actual_after.as_ref().or(i.expected_after.as_ref()).and_then(|r| r.native_path.as_ref()))
        .collect();
    let targets: std::collections::HashSet<&PathBuf> = ordered
        .iter()
        .filter_map(|i| i.before.native_path.as_ref())
        .collect();
    ordered
        .into_iter()
        .map(|item| {
            let status = match check(item) {
                InverseCheck::Ready => InverseStatus::Ready,
                InverseCheck::IdentityChanged => InverseStatus::SkipIdentityChanged,
                InverseCheck::DestinationOccupied => InverseStatus::SkipConflict,
                InverseCheck::SourceMissing => InverseStatus::SkipMissing,
            };
            let from = item.actual_after.clone().or_else(|| item.expected_after.clone());
            let in_cycle = item.before.native_path.as_ref().is_some_and(|p| sources.contains(p))
                && from.as_ref().and_then(|r| r.native_path.as_ref()).is_some_and(|p| targets.contains(p));
            let restore_elsewhere_suggested = matches!(status, InverseStatus::SkipConflict | InverseStatus::SkipIdentityChanged);
            InversePlanItem {
                operation_id: item.operation_id,
                ordinal: item.ordinal,
                from,
                to: item.before.clone(),
                status,
                use_two_phase_temp: in_cycle,
                restore_elsewhere_suggested,
            }
        })
        .collect()
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum JournalEntry {
    Header { version: u32, header: OperationHeader },
    Item { version: u32, item: ItemRecord },
}

/// Single-writer durable operation journal with paging indexes.
/// Keeps no background threads and writes nothing unless explicitly opened.
pub struct TimelineStore {
    path: Option<PathBuf>,
    headers: BTreeMap<u64, OperationHeader>,
    items: BTreeMap<(u64, u32), ItemRecord>,
    by_parent: BTreeMap<Option<u64>, Vec<u64>>,
    next_id: u64,
}

impl Default for TimelineStore {
    fn default() -> Self {
        Self::in_memory()
    }
}

impl TimelineStore {
    pub fn in_memory() -> Self {
        Self {
            path: None,
            headers: BTreeMap::new(),
            items: BTreeMap::new(),
            by_parent: BTreeMap::new(),
            next_id: 1,
        }
    }

    /// Opens an existing journal file (replaying valid records) or prepares a
    /// new journal at `path`. A missing file is treated as an empty store and
    /// is only created on the first write.
    pub fn open(path: impl Into<PathBuf>) -> io::Result<Self> {
        let path = path.into();
        let mut store = Self::in_memory();
        store.path = Some(path.clone());
        let file = match File::open(&path) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(store),
            Err(e) => return Err(e),
        };
        for line in BufReader::new(file).lines() {
            let line = match line {
                Ok(l) => l,
                Err(_) => break,
            };
            if line.trim().is_empty() {
                continue;
            }
            // A torn trailing line after a crash is ignored instead of wiping earlier records.
            let Ok(entry) = serde_json::from_str::<JournalEntry>(&line) else {
                continue;
            };
            match entry {
                JournalEntry::Header { version, header } if version <= TIMELINE_VERSION => {
                    store.index_header(header);
                }
                JournalEntry::Item { version, item } if version <= TIMELINE_VERSION => {
                    store.next_id = store.next_id.max(item.operation_id + 1);
                    store.items.insert(item.key(), item);
                }
                _ => {}
            }
        }
        Ok(store)
    }

    fn index_header(&mut self, header: OperationHeader) {
        self.next_id = self.next_id.max(header.id + 1);
        let entry = self.by_parent.entry(header.parent_id).or_default();
        if !entry.contains(&header.id) {
            entry.push(header.id);
        }
        self.headers.insert(header.id, header);
    }

    fn append_durable(&self, entry: &JournalEntry) -> io::Result<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut line = serde_json::to_string(entry).map_err(io::Error::other)?;
        line.push('\n');
        let mut file = OpenOptions::new().create(true).append(true).open(path)?;
        file.write_all(line.as_bytes())?;
        file.sync_all()
    }

    pub fn next_operation_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub fn record_header(&mut self, header: OperationHeader) -> io::Result<()> {
        self.append_durable(&JournalEntry::Header { version: TIMELINE_VERSION, header: header.clone() })?;
        self.index_header(header);
        Ok(())
    }

    /// Persists an intent record durably BEFORE executing a protected mutation.
    /// If this returns `Err`, the caller must abort the protected mutation.
    pub fn record_intent(&mut self, mut item: ItemRecord) -> io::Result<()> {
        item.transition = Transition::Intent;
        self.append_durable(&JournalEntry::Item { version: TIMELINE_VERSION, item: item.clone() })?;
        self.items.insert(item.key(), item);
        Ok(())
    }

    /// Persists a subsequent transition (`Applied`, `Verified`, `Completed`, etc.),
    /// preserving the actual destination chosen by the worker.
    pub fn record_item(&mut self, item: ItemRecord) -> io::Result<()> {
        self.append_durable(&JournalEntry::Item { version: TIMELINE_VERSION, item: item.clone() })?;
        self.items.insert(item.key(), item);
        Ok(())
    }

    /// Records the completed outcome of a move, preserving any collision-renamed
    /// destination reported by the worker.
    pub fn record_completed_move(
        &mut self,
        operation_id: u64,
        ordinal: u32,
        actual_after: FileRef,
        post_state: Fingerprint,
    ) -> io::Result<ItemRecord> {
        let mut item = self
            .items
            .get(&(operation_id, ordinal))
            .cloned()
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "missing intent record"))?;
        item.actual_after = Some(actual_after);
        item.post_state = post_state;
        item.transition = Transition::Completed;
        item.result = StepResult::Completed;
        item.error = ErrorCategory::None;
        item.inverse = Some("move_back".into());
        self.record_item(item.clone())?;
        Ok(item)
    }

    /// Reconciles every incomplete item using caller-supplied evidence,
    /// persisting each updated decision so repeated restarts stay consistent.
    pub fn reconcile_incomplete(
        &mut self,
        probe: &dyn Fn(&ItemRecord) -> MoveEvidence,
    ) -> io::Result<Vec<(ItemRecord, RecoveryDecision)>> {
        let pending: Vec<ItemRecord> = self
            .items
            .values()
            .filter(|i| i.transition.is_incomplete())
            .cloned()
            .collect();
        let mut results = Vec::with_capacity(pending.len());
        for item in pending {
            let evidence = probe(&item);
            let (updated, decision) = reconcile_item(&item, evidence);
            if updated != item {
                self.record_item(updated.clone())?;
            }
            results.push((updated, decision));
        }
        Ok(results)
    }

    /// Pages operation headers newest-first.
    pub fn page_headers(&self, offset: usize, limit: usize) -> Vec<&OperationHeader> {
        let mut all: Vec<&OperationHeader> = self.headers.values().collect();
        all.sort_by(|a, b| b.created_ms.cmp(&a.created_ms).then_with(|| b.id.cmp(&a.id)));
        all.into_iter().skip(offset).take(limit).collect()
    }

    fn header_matches(&self, h: &OperationHeader, filter: &TimelineFilter) -> bool {
        if let Some(kind) = filter.kind
            && h.kind != kind
        {
            return false;
        }
        if let Some(origin) = filter.origin
            && h.origin != origin
        {
            return false;
        }
        if let Some(since) = filter.since_ms
            && h.created_ms < since
        {
            return false;
        }
        if let Some(until) = filter.until_ms
            && h.created_ms > until
        {
            return false;
        }
        if filter.needs_review_only {
            let has_issue = self
                .items
                .range((h.id, 0)..=(h.id, u32::MAX))
                .any(|(_, item)| matches!(item.transition, Transition::NeedsReview | Transition::Deferred | Transition::Failed));
            if !has_issue {
                return false;
            }
        }
        if let Some(prefix) = &filter.folder_prefix {
            let hit = self.items.range((h.id, 0)..=(h.id, u32::MAX)).any(|(_, item)| {
                item.before.native_path.as_ref().is_some_and(|p| p.starts_with(prefix))
                    || item.actual_after.as_ref().and_then(|r| r.native_path.as_ref()).is_some_and(|p| p.starts_with(prefix))
            });
            if !hit {
                return false;
            }
        }
        true
    }

    /// Pages operation headers newest-first with TL-02 filter criteria.
    pub fn page_headers_filtered(&self, filter: &TimelineFilter, offset: usize, limit: usize) -> Vec<&OperationHeader> {
        let mut all: Vec<&OperationHeader> = self.headers.values().filter(|h| self.header_matches(h, filter)).collect();
        all.sort_by(|a, b| b.created_ms.cmp(&a.created_ms).then_with(|| b.id.cmp(&a.id)));
        all.into_iter().skip(offset).take(limit).collect()
    }

    /// Total header count matching `filter` for pagination controls.
    pub fn total_headers_filtered(&self, filter: &TimelineFilter) -> usize {
        self.headers.values().filter(|h| self.header_matches(h, filter)).count()
    }

    /// Builds a redacted summary safe for diagnostic export (TL-06).
    pub fn redacted_summary(&self) -> RedactedTimelineSummary {
        let mut by_kind: BTreeMap<String, usize> = BTreeMap::new();
        let mut by_transition: BTreeMap<String, usize> = BTreeMap::new();
        let mut oldest_ms: Option<i64> = None;
        let mut newest_ms: Option<i64> = None;
        let mut gap_operations = 0usize;
        for h in self.headers.values() {
            let key = serde_json::to_value(h.kind).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default();
            *by_kind.entry(key).or_insert(0) += 1;
            if h.gap {
                gap_operations += 1;
            }
            oldest_ms = Some(oldest_ms.map_or(h.created_ms, |m| m.min(h.created_ms)));
            newest_ms = Some(newest_ms.map_or(h.created_ms, |m| m.max(h.created_ms)));
        }
        let mut incomplete_items = 0usize;
        for item in self.items.values() {
            let key = serde_json::to_value(item.transition).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default();
            *by_transition.entry(key).or_insert(0) += 1;
            if item.transition.is_incomplete() {
                incomplete_items += 1;
            }
        }
        RedactedTimelineSummary {
            version: TIMELINE_VERSION,
            operations: self.headers.len(),
            items: self.items.len(),
            incomplete_items,
            gap_operations,
            oldest_ms,
            newest_ms,
            by_kind,
            by_transition,
        }
    }

    /// Serializes [`Self::redacted_summary`] as JSON without leaking paths or names.
    pub fn export_redacted_json(&self) -> io::Result<String> {
        serde_json::to_string_pretty(&self.redacted_summary()).map_err(io::Error::other)
    }

    /// Pages items for one operation in ordinal order.
    pub fn page_items(&self, operation_id: u64, offset: usize, limit: usize) -> Vec<&ItemRecord> {
        self.items
            .range((operation_id, 0)..=(operation_id, u32::MAX))
            .skip(offset)
            .take(limit)
            .map(|(_, item)| item)
            .collect()
    }

    pub fn children_of(&self, parent_id: Option<u64>) -> &[u64] {
        self.by_parent.get(&parent_id).map(Vec::as_slice).unwrap_or(&[])
    }

    pub fn header(&self, id: u64) -> Option<&OperationHeader> {
        self.headers.get(&id)
    }

    pub fn item(&self, operation_id: u64, ordinal: u32) -> Option<&ItemRecord> {
        self.items.get(&(operation_id, ordinal))
    }

    pub fn incomplete_count(&self) -> usize {
        self.items.values().filter(|i| i.transition.is_incomplete()).count()
    }

    /// Removes completed/unapplied operations older than `cutoff_ms` while
    /// preserving any operation that still has incomplete or needs-review items
    /// (TL-03 / TL-06: never discard recovery intents).
    pub fn prune_older_than(&mut self, cutoff_ms: i64) -> io::Result<usize> {
        let drop_ids: Vec<u64> = self
            .headers
            .values()
            .filter(|h| h.created_ms < cutoff_ms)
            .filter(|h| {
                !self
                    .items
                    .range((h.id, 0)..=(h.id, u32::MAX))
                    .any(|(_, item)| item.transition.is_incomplete() || item.transition == Transition::NeedsReview)
            })
            .map(|h| h.id)
            .collect();
        if drop_ids.is_empty() {
            return Ok(0);
        }
        let drop_set: std::collections::HashSet<u64> = drop_ids.iter().copied().collect();
        self.headers.retain(|id, _| !drop_set.contains(id));
        self.items.retain(|(op_id, _), _| !drop_set.contains(op_id));
        self.by_parent.clear();
        for h in self.headers.values() {
            self.by_parent.entry(h.parent_id).or_default().push(h.id);
        }
        if let Some(path) = &self.path {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)?;
            }
            let tmp = path.with_extension(format!("jsonl.{}.tmp", std::process::id()));
            let mut out = String::new();
            for h in self.headers.values() {
                out.push_str(&serde_json::to_string(&JournalEntry::Header { version: TIMELINE_VERSION, header: h.clone() }).map_err(io::Error::other)?);
                out.push('\n');
            }
            for item in self.items.values() {
                out.push_str(&serde_json::to_string(&JournalEntry::Item { version: TIMELINE_VERSION, item: item.clone() }).map_err(io::Error::other)?);
                out.push('\n');
            }
            let mut f = File::create(&tmp)?;
            f.write_all(out.as_bytes())?;
            f.sync_all()?;
            drop(f);
            fs::rename(&tmp, path).inspect_err(|_| {
                let _ = fs::remove_file(&tmp);
            })?;
        }
        Ok(drop_ids.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation::{ObjectId, TimePrecision};

    fn temp_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rf-timeline-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir.join("timeline.jsonl")
    }

    #[test]
    fn collision_renamed_destination_is_recorded_and_persists_across_reload() {
        let path = temp_path("collision");
        let mut store = TimelineStore::open(&path).unwrap();
        let op_id = store.next_operation_id();
        store
            .record_header(OperationHeader {
                id: op_id,
                parent_id: None,
                origin: JobOrigin::User,
                kind: OpKind::Move,
                created_ms: 1_000,
                updated_ms: 1_000,
                total: 1,
                done: 0,
                failed: 0,
                skipped: 0,
                gap: false,
            })
            .unwrap();
        let before = FileRef::local("root-a", PathBuf::from(r"C:\A\report.pdf"), Some(ObjectId { volume_id: 1, file_id: 9 }));
        let expected_after = FileRef::local("root-b", PathBuf::from(r"C:\B\report.pdf"), Some(ObjectId { volume_id: 1, file_id: 9 }));
        let actual_after = FileRef::local("root-b", PathBuf::from(r"C:\B\report (2).pdf"), Some(ObjectId { volume_id: 1, file_id: 9 }));
        let fp = Fingerprint::from_meta(2048, 500, TimePrecision::SubSecond);
        store
            .record_intent(ItemRecord {
                operation_id: op_id,
                ordinal: 0,
                before,
                expected_before: fp.clone(),
                expected_after: Some(expected_after),
                actual_after: None,
                post_state: Fingerprint::unknown(),
                transition: Transition::Intent,
                result: StepResult::Deferred,
                error: ErrorCategory::None,
                inverse: None,
                backup_id: None,
            })
            .unwrap();
        store.record_completed_move(op_id, 0, actual_after.clone(), fp).unwrap();
        drop(store);

        let reloaded = TimelineStore::open(&path).unwrap();
        let item = reloaded.item(op_id, 0).expect("item persisted");
        assert_eq!(item.transition, Transition::Completed);
        assert_eq!(item.actual_after, Some(actual_after));
        assert_eq!(reloaded.incomplete_count(), 0);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn interrupted_move_reconciles_identically_across_two_restarts() {
        let path = temp_path("reconcile-twice");
        let mut store = TimelineStore::open(&path).unwrap();
        let op_id = store.next_operation_id();
        let base_item = |ordinal, src: &str, dst: &str| ItemRecord {
            operation_id: op_id,
            ordinal,
            before: FileRef::local("root", PathBuf::from(src), Some(ObjectId { volume_id: 1, file_id: u64::from(ordinal) + 1 })),
            expected_before: Fingerprint::from_meta(10, 100, TimePrecision::Second),
            expected_after: Some(FileRef::local("root", PathBuf::from(dst), Some(ObjectId { volume_id: 1, file_id: u64::from(ordinal) + 1 }))),
            actual_after: None,
            post_state: Fingerprint::unknown(),
            transition: Transition::Intent,
            result: StepResult::Deferred,
            error: ErrorCategory::None,
            inverse: None,
            backup_id: None,
        };
        store.record_intent(base_item(0, r"C:\A\unapplied.txt", r"C:\B\unapplied.txt")).unwrap();
        store.record_intent(base_item(1, r"C:\A\finished.txt", r"C:\B\finished.txt")).unwrap();
        store.record_intent(base_item(2, r"C:\A\both.txt", r"C:\B\both.txt")).unwrap();
        store.record_intent(base_item(3, r"C:\A\offline.txt", r"D:\B\offline.txt")).unwrap();
        drop(store);

        let probe = |item: &ItemRecord| match item.ordinal {
            0 => MoveEvidence::OriginalMatchesTargetAbsent,
            1 => MoveEvidence::OriginalAbsentTargetVerified,
            2 => MoveEvidence::BothPresent,
            _ => MoveEvidence::VolumeOffline,
        };

        // First restart.
        let mut first = TimelineStore::open(&path).unwrap();
        let r1 = first.reconcile_incomplete(&probe).unwrap();
        assert_eq!(r1.len(), 4);
        assert_eq!(first.item(op_id, 0).unwrap().transition, Transition::Unapplied);
        assert_eq!(first.item(op_id, 1).unwrap().transition, Transition::Completed);
        assert_eq!(first.item(op_id, 2).unwrap().transition, Transition::NeedsReview);
        assert_eq!(first.item(op_id, 3).unwrap().transition, Transition::Deferred);
        drop(first);

        // Second restart: only the deferred offline item remains incomplete.
        let mut second = TimelineStore::open(&path).unwrap();
        let r2 = second.reconcile_incomplete(&probe).unwrap();
        assert_eq!(r2.len(), 1);
        assert_eq!(second.item(op_id, 0).unwrap().transition, Transition::Unapplied);
        assert_eq!(second.item(op_id, 1).unwrap().transition, Transition::Completed);
        assert_eq!(second.item(op_id, 2).unwrap().transition, Transition::NeedsReview);
        assert_eq!(second.item(op_id, 3).unwrap().transition, Transition::Deferred);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn inverse_plan_runs_in_reverse_order_and_skips_conflicts() {
        let mk = |ordinal| ItemRecord {
            operation_id: 7,
            ordinal,
            before: FileRef::local("root", PathBuf::from(format!(r"C:\A\{ordinal}.txt")), None),
            expected_before: Fingerprint::unknown(),
            expected_after: Some(FileRef::local("root", PathBuf::from(format!(r"C:\B\{ordinal}.txt")), None)),
            actual_after: Some(FileRef::local("root", PathBuf::from(format!(r"C:\B\{ordinal}.txt")), None)),
            post_state: Fingerprint::unknown(),
            transition: Transition::Completed,
            result: StepResult::Completed,
            error: ErrorCategory::None,
            inverse: Some("move_back".into()),
            backup_id: None,
        };
        let items = [mk(0), mk(1), mk(2)];
        let plan = plan_inverses(&items, &|item| match item.ordinal {
            1 => InverseCheck::DestinationOccupied,
            2 => InverseCheck::IdentityChanged,
            _ => InverseCheck::Ready,
        });
        assert_eq!(plan.iter().map(|p| p.ordinal).collect::<Vec<_>>(), [2, 1, 0]);
        assert_eq!(plan[0].status, InverseStatus::SkipIdentityChanged);
        assert_eq!(plan[1].status, InverseStatus::SkipConflict);
        assert_eq!(plan[2].status, InverseStatus::Ready);
    }

    #[test]
    fn torn_trailing_journal_line_does_not_discard_valid_records() {
        let path = temp_path("torn");
        let mut store = TimelineStore::open(&path).unwrap();
        let op_id = store.next_operation_id();
        store
            .record_header(OperationHeader {
                id: op_id,
                parent_id: None,
                origin: JobOrigin::User,
                kind: OpKind::Move,
                created_ms: 42,
                updated_ms: 42,
                total: 1,
                done: 1,
                failed: 0,
                skipped: 0,
                gap: false,
            })
            .unwrap();
        drop(store);
        let mut f = OpenOptions::new().append(true).open(&path).unwrap();
        f.write_all(b"{\"type\":\"item\",\"version\":1,\"trun").unwrap();
        drop(f);
        let reloaded = TimelineStore::open(&path).unwrap();
        assert!(reloaded.header(op_id).is_some());
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn filtered_paging_and_redacted_export_hide_paths() {
        let mut store = TimelineStore::in_memory();
        for (i, (kind, ms, folder)) in [
            (OpKind::Move, 100, r"C:\Work\Alpha"),
            (OpKind::Copy, 200, r"C:\Private\SecretDocs"),
            (OpKind::Recycle, 300, r"C:\Work\Beta"),
        ]
        .into_iter()
        .enumerate()
        {
            let id = store.next_operation_id();
            store
                .record_header(OperationHeader {
                    id,
                    parent_id: None,
                    origin: JobOrigin::User,
                    kind,
                    created_ms: ms,
                    updated_ms: ms,
                    total: 1,
                    done: 1,
                    failed: 0,
                    skipped: 0,
                    gap: i == 1,
                })
                .unwrap();
            store
                .record_item(ItemRecord {
                    operation_id: id,
                    ordinal: 0,
                    before: FileRef::local("local", PathBuf::from(folder).join("file.txt"), None),
                    expected_before: Fingerprint::unknown(),
                    expected_after: None,
                    actual_after: None,
                    post_state: Fingerprint::unknown(),
                    transition: if i == 2 { Transition::NeedsReview } else { Transition::Completed },
                    result: StepResult::Completed,
                    error: ErrorCategory::None,
                    inverse: None,
                    backup_id: Some("backup-secret-id".into()),
                })
                .unwrap();
        }
        let work = TimelineFilter { folder_prefix: Some(PathBuf::from(r"C:\Work")), ..Default::default() };
        assert_eq!(store.total_headers_filtered(&work), 2);
        assert_eq!(store.page_headers_filtered(&work, 0, 1).len(), 1);
        assert_eq!(store.page_headers_filtered(&work, 0, 1)[0].kind, OpKind::Recycle);
        let review = TimelineFilter { needs_review_only: true, ..Default::default() };
        assert_eq!(store.total_headers_filtered(&review), 1);
        let json = store.export_redacted_json().unwrap();
        assert!(!json.contains("SecretDocs"), "redacted export must not leak folder names");
        assert!(!json.contains("file.txt"), "redacted export must not leak filenames");
        assert!(!json.contains("backup-secret-id"), "redacted export must not leak backup IDs");
        assert!(json.contains("\"gap_operations\": 1"));
    }

    #[test]
    fn inverse_plan_detects_swap_cycle_for_two_phase_rename() {
        let mk = |ordinal, from: &str, to: &str| ItemRecord {
            operation_id: 9,
            ordinal,
            before: FileRef::local("local", PathBuf::from(from), None),
            expected_before: Fingerprint::unknown(),
            expected_after: Some(FileRef::local("local", PathBuf::from(to), None)),
            actual_after: Some(FileRef::local("local", PathBuf::from(to), None)),
            post_state: Fingerprint::unknown(),
            transition: Transition::Completed,
            result: StepResult::Completed,
            error: ErrorCategory::None,
            inverse: Some("move_back".into()),
            backup_id: None,
        };
        let items = [
            mk(0, r"C:\D\a.txt", r"C:\D\b.txt"),
            mk(1, r"C:\D\b.txt", r"C:\D\a.txt"),
            mk(2, r"C:\D\c.txt", r"C:\D\d.txt"),
        ];
        let plan = plan_inverses(&items, &|item| if item.ordinal == 2 { InverseCheck::DestinationOccupied } else { InverseCheck::Ready });
        assert_eq!(plan.iter().map(|p| p.ordinal).collect::<Vec<_>>(), [2, 1, 0]);
        assert!(!plan[0].use_two_phase_temp);
        assert!(plan[0].restore_elsewhere_suggested);
        assert!(plan[1].use_two_phase_temp);
        assert!(plan[2].use_two_phase_temp);
    }

    #[test]
    fn prune_removes_old_completed_operations_but_keeps_incomplete_recovery_intents() {
        let path = temp_path("prune");
        let mut store = TimelineStore::open(&path).unwrap();
        let old_done = store.next_operation_id();
        store
            .record_header(OperationHeader { id: old_done, parent_id: None, origin: JobOrigin::User, kind: OpKind::Move, created_ms: 10, updated_ms: 10, total: 1, done: 1, failed: 0, skipped: 0, gap: false })
            .unwrap();
        store
            .record_item(ItemRecord { operation_id: old_done, ordinal: 0, before: FileRef::local("local", r"C:\A\old.txt", None), expected_before: Fingerprint::unknown(), expected_after: None, actual_after: None, post_state: Fingerprint::unknown(), transition: Transition::Completed, result: StepResult::Completed, error: ErrorCategory::None, inverse: None, backup_id: None })
            .unwrap();
        let old_intent = store.next_operation_id();
        store
            .record_header(OperationHeader { id: old_intent, parent_id: None, origin: JobOrigin::User, kind: OpKind::Move, created_ms: 10, updated_ms: 10, total: 1, done: 0, failed: 0, skipped: 0, gap: false })
            .unwrap();
        store
            .record_intent(ItemRecord { operation_id: old_intent, ordinal: 0, before: FileRef::local("local", r"C:\A\pending.txt", None), expected_before: Fingerprint::unknown(), expected_after: None, actual_after: None, post_state: Fingerprint::unknown(), transition: Transition::Intent, result: StepResult::Deferred, error: ErrorCategory::None, inverse: None, backup_id: None })
            .unwrap();

        let removed = store.prune_older_than(100).unwrap();
        assert_eq!(removed, 1);
        assert!(store.header(old_done).is_none());
        assert!(store.header(old_intent).is_some(), "incomplete intent must be retained");
        drop(store);
        let reloaded = TimelineStore::open(&path).unwrap();
        assert!(reloaded.header(old_done).is_none());
        assert!(reloaded.header(old_intent).is_some());
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
