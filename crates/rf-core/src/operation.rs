//! Shared identity, fingerprint, job, planned-step and outcome contracts for
//! file operations, Timeline, HyperSearch, EasyFlow, Sync, Pack, Health and
//! companion adapters (F0-03).
//!
//! Pure data and state-transition helpers: no disk, shell or UI calls live here.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};

/// Where a referenced file lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Backend {
    Local,
    Remote,
    Cloud,
    Archive,
    Virtual,
}

/// Platform object identity (volume serial + file ID / inode) when available.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ObjectId {
    pub volume_id: u64,
    pub file_id: u64,
}

/// Directory-entry reference kept distinct from object identity so hard links
/// can be addressed individually while still detecting shared underlying objects.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct FileRef {
    pub backend: Backend,
    pub root_id: String,
    pub object_id: Option<ObjectId>,
    /// Native path for local/archive entries. Never a lossy display string.
    pub native_path: Option<PathBuf>,
    /// Opaque identifier for remote/cloud/virtual entries.
    pub remote_id: Option<String>,
}

/// Stable key for a directory entry (independent of `object_id`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum EntryKey {
    Path { backend: Backend, root_id: String, path: PathBuf },
    Remote { backend: Backend, root_id: String, id: String },
}

impl FileRef {
    pub fn local(root_id: impl Into<String>, native_path: impl Into<PathBuf>, object_id: Option<ObjectId>) -> Self {
        Self {
            backend: Backend::Local,
            root_id: root_id.into(),
            object_id,
            native_path: Some(native_path.into()),
            remote_id: None,
        }
    }

    pub fn remote(backend: Backend, root_id: impl Into<String>, remote_id: impl Into<String>) -> Self {
        Self {
            backend,
            root_id: root_id.into(),
            object_id: None,
            native_path: None,
            remote_id: Some(remote_id.into()),
        }
    }

    /// Directory-entry key kept separate from [`Self::object_id`], so two hard
    /// links to the same object produce distinct entry keys.
    pub fn entry_key(&self) -> Option<EntryKey> {
        if let Some(id) = &self.remote_id {
            return Some(EntryKey::Remote {
                backend: self.backend,
                root_id: self.root_id.clone(),
                id: id.clone(),
            });
        }
        self.native_path.as_ref().map(|path| EntryKey::Path {
            backend: self.backend,
            root_id: self.root_id.clone(),
            path: path.clone(),
        })
    }

    /// Whether two references point to the same underlying file object.
    /// Returns `None` when either reference lacks an object identity.
    pub fn same_object(&self, other: &Self) -> Option<bool> {
        if self.backend != other.backend {
            return Some(false);
        }
        match (self.object_id, other.object_id) {
            (Some(a), Some(b)) => Some(a == b),
            _ => None,
        }
    }

    /// Returns whether `native_path` stays lexically inside `root` without parent
    /// traversal (`..`). Callers must still validate reparse points and root
    /// identity at the platform boundary.
    pub fn stays_within(root: &Path, candidate: &Path) -> bool {
        use std::path::Component;
        if candidate.components().any(|c| matches!(c, Component::ParentDir)) {
            return false;
        }
        candidate.starts_with(root)
    }
}

/// Resolution of a filesystem's modification timestamp.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimePrecision {
    #[default]
    Unknown,
    SubSecond,
    Second,
    TwoSecond,
}

impl TimePrecision {
    fn tolerance_ms(self) -> i64 {
        match self {
            TimePrecision::SubSecond => 0,
            TimePrecision::Second => 1_000,
            TimePrecision::TwoSecond => 2_000,
            TimePrecision::Unknown => 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DigestAlgo {
    Sha256,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Digest {
    pub algo: DigestAlgo,
    pub hex: String,
}

impl Digest {
    pub fn sha256(hex: impl Into<String>) -> Self {
        Self { algo: DigestAlgo::Sha256, hex: hex.into().to_ascii_lowercase() }
    }
}

/// File state snapshot. Missing fields mean unknown rather than zero.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fingerprint {
    pub size: Option<u64>,
    pub modified_ms: Option<i64>,
    pub time_precision: TimePrecision,
    pub digest: Option<Digest>,
}

impl Fingerprint {
    pub fn unknown() -> Self {
        Self::default()
    }

    pub fn from_meta(size: u64, modified_ms: i64, time_precision: TimePrecision) -> Self {
        Self { size: Some(size), modified_ms: Some(modified_ms), time_precision, digest: None }
    }

    pub fn with_digest(mut self, digest: Digest) -> Self {
        self.digest = Some(digest);
        self
    }

    pub fn is_known(&self) -> bool {
        self.size.is_some() || self.modified_ms.is_some() || self.digest.is_some()
    }

    /// Compares size and modification time within the coarser precision.
    /// Returns `None` when required metadata is missing.
    pub fn matches_weak(&self, other: &Self) -> Option<bool> {
        let (sa, sb) = (self.size?, other.size?);
        if sa != sb {
            return Some(false);
        }
        let (ta, tb) = (self.modified_ms?, other.modified_ms?);
        let tol = self.time_precision.tolerance_ms().max(other.time_precision.tolerance_ms());
        Some((ta - tb).abs() <= tol)
    }

    /// Strong comparison for replacement and undo safety: requires matching size
    /// and matching digest using the same algorithm. Returns `None` when digest
    /// evidence is missing or algorithms differ.
    pub fn matches_strong(&self, other: &Self) -> Option<bool> {
        if let (Some(sa), Some(sb)) = (self.size, other.size)
            && sa != sb
        {
            return Some(false);
        }
        let (da, db) = (self.digest.as_ref()?, other.digest.as_ref()?);
        if da.algo != db.algo {
            return None;
        }
        Some(da.hex.eq_ignore_ascii_case(&db.hex))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobOrigin {
    User,
    Organizer,
    Sync,
    Resume,
    Undo,
    Redo,
    Companion,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourceClass {
    Interactive,
    DiskIo,
    Cpu,
    Network,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Queued,
    Running,
    Paused,
    Cancelling,
    Completed,
    Cancelled,
    Failed,
}

impl JobState {
    pub fn is_terminal(self) -> bool {
        matches!(self, JobState::Completed | JobState::Cancelled | JobState::Failed)
    }
}

/// Shared job record with generation fencing and cooperative cancellation.
#[derive(Debug, Clone)]
pub struct Job {
    pub job_id: u64,
    pub origin: JobOrigin,
    pub generation: u64,
    pub cancel: Arc<AtomicBool>,
    pub resource: ResourceClass,
    pub state: JobState,
}

impl Job {
    pub fn new(job_id: u64, origin: JobOrigin, generation: u64, resource: ResourceClass, cancel: Arc<AtomicBool>) -> Self {
        Self { job_id, origin, generation, cancel, resource, state: JobState::Queued }
    }

    pub fn is_terminal(&self) -> bool {
        self.state.is_terminal()
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    pub fn request_cancel(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        if !self.state.is_terminal() {
            self.state = JobState::Cancelling;
        }
    }

    /// Returns whether an incoming update for `generation` should be accepted.
    /// Older generations and updates after a terminal state are ignored.
    pub fn accepts_update(&self, generation: u64) -> bool {
        !self.state.is_terminal() && generation >= self.generation
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepAction {
    Move,
    Copy,
    Rename,
    Create,
    Recycle,
    Archive,
    Restore,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictChoice {
    Ask,
    Skip,
    KeepBoth,
    Replace,
    RenameTo(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DestPrecondition {
    MustBeAbsent,
    MustMatch(Fingerprint),
    Any,
}

/// One reviewed, executable step belonging to an operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedStep {
    pub operation_id: u64,
    pub ordinal: u32,
    pub input: FileRef,
    pub expected_input: Fingerprint,
    pub destination: Option<FileRef>,
    pub dest_precondition: DestPrecondition,
    pub action: StepAction,
    pub conflict: ConflictChoice,
    pub review_revision: u64,
}

impl PlannedStep {
    pub fn matches_revision(&self, reviewed_revision: u64) -> bool {
        self.review_revision == reviewed_revision
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepResult {
    Completed,
    Skipped,
    Conflict,
    Deferred,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCategory {
    None,
    NotFound,
    PermissionDenied,
    AlreadyExists,
    IdentityChanged,
    VolumeOffline,
    DiskFull,
    Cancelled,
    InvalidInput,
    Io,
}

/// Durable outcome of a single step. Keyed by `(operation_id, ordinal)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outcome {
    pub operation_id: u64,
    pub ordinal: u32,
    pub actual_from: Option<PathBuf>,
    pub actual_to: Option<PathBuf>,
    pub post_state: Fingerprint,
    pub bytes: u64,
    pub result: StepResult,
    pub error: ErrorCategory,
    pub inverse_ref: Option<String>,
}

impl Outcome {
    pub fn key(&self) -> (u64, u32) {
        (self.operation_id, self.ordinal)
    }

    pub fn is_completed(&self) -> bool {
        self.result == StepResult::Completed
    }
}

/// Enforces one durable outcome per `(operation_id, ordinal)`. Retrying a
/// completed step returns the original completed outcome unchanged.
#[derive(Debug, Clone, Default)]
pub struct OutcomeStore {
    entries: BTreeMap<(u64, u32), Outcome>,
}

impl OutcomeStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record(&mut self, outcome: Outcome) -> &Outcome {
        let key = outcome.key();
        if self.entries.get(&key).is_some_and(Outcome::is_completed) {
            return &self.entries[&key];
        }
        self.entries.entry(key).or_insert_with(|| outcome.clone());
        let slot = self.entries.get_mut(&key).unwrap();
        if !slot.is_completed() {
            *slot = outcome;
        }
        &self.entries[&key]
    }

    pub fn get(&self, operation_id: u64, ordinal: u32) -> Option<&Outcome> {
        self.entries.get(&(operation_id, ordinal))
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Tracks active and terminal jobs separately from UI card lifetimes so stale
/// generations are ignored and committed outcomes survive view dismissal.
#[derive(Debug, Default)]
pub struct JobTracker {
    jobs: BTreeMap<u64, Job>,
    terminal: BTreeMap<u64, JobState>,
    outcomes: OutcomeStore,
}

impl JobTracker {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, job_id: u64, origin: JobOrigin, generation: u64, resource: ResourceClass, cancel: Arc<AtomicBool>) -> &Job {
        let job = Job::new(job_id, origin, generation, resource, cancel);
        self.jobs.insert(job_id, job);
        &self.jobs[&job_id]
    }

    /// Accepts state transitions only for the current or newer generation while
    /// the job has not reached a terminal state.
    pub fn apply_state(&mut self, job_id: u64, generation: u64, state: JobState) -> bool {
        if self.terminal.contains_key(&job_id) {
            return false;
        }
        let Some(job) = self.jobs.get_mut(&job_id) else {
            return false;
        };
        if !job.accepts_update(generation) {
            return false;
        }
        job.generation = generation;
        job.state = state;
        if state.is_terminal() {
            self.terminal.insert(job_id, state);
        }
        true
    }

    /// Returns whether an update for `generation` is still current.
    pub fn accepts_generation(&self, job_id: u64, generation: u64) -> bool {
        !self.terminal.contains_key(&job_id) && self.jobs.get(&job_id).is_some_and(|j| j.accepts_update(generation))
    }

    /// Returns the terminal state even after a UI view closes or discards cards.
    pub fn terminal_state(&self, job_id: u64) -> Option<JobState> {
        self.terminal.get(&job_id).copied()
    }

    pub fn job(&self, job_id: u64) -> Option<&Job> {
        self.jobs.get(&job_id)
    }

    pub fn record_outcome(&mut self, outcome: Outcome) -> &Outcome {
        self.outcomes.record(outcome)
    }

    pub fn outcome(&self, operation_id: u64, ordinal: u32) -> Option<&Outcome> {
        self.outcomes.get(operation_id, ordinal)
    }

    /// Drops the live UI handle record while keeping preserved terminal states
    /// and committed outcomes intact.
    pub fn forget_view(&mut self, job_id: u64) {
        if self.terminal.contains_key(&job_id) {
            self.jobs.remove(&job_id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hard_links_keep_distinct_entry_keys_with_same_object_identity() {
        let id = Some(ObjectId { volume_id: 7, file_id: 42 });
        let a = FileRef::local("root-a", PathBuf::from(r"C:\a\one.txt"), id);
        let b = FileRef::local("root-a", PathBuf::from(r"C:\a\two.txt"), id);
        assert_ne!(a.entry_key(), b.entry_key());
        assert_eq!(a.same_object(&b), Some(true));
        let unknown = FileRef::local("root-a", PathBuf::from(r"C:\a\three.txt"), None);
        assert_eq!(a.same_object(&unknown), None);
    }

    #[test]
    fn missing_fingerprint_metadata_is_unknown_and_strong_match_requires_digest() {
        let unknown = Fingerprint::unknown();
        assert!(!unknown.is_known());
        let meta = Fingerprint::from_meta(100, 1_000, TimePrecision::Second);
        assert_eq!(meta.matches_weak(&unknown), None);
        assert_eq!(meta.matches_strong(&meta), None);

        let coarse = Fingerprint::from_meta(100, 2_000, TimePrecision::TwoSecond);
        assert_eq!(meta.matches_weak(&coarse), Some(true));

        let d1 = meta.clone().with_digest(Digest::sha256("AABB"));
        let d2 = meta.clone().with_digest(Digest::sha256("aabb"));
        let d3 = meta.with_digest(Digest::sha256("CCDD"));
        assert_eq!(d1.matches_strong(&d2), Some(true));
        assert_eq!(d1.matches_strong(&d3), Some(false));
    }

    #[test]
    fn stale_generations_are_ignored_and_terminal_outcomes_survive_view_close() {
        let mut tracker = JobTracker::new();
        let cancel = Arc::new(AtomicBool::new(false));
        tracker.register(1, JobOrigin::User, 2, ResourceClass::DiskIo, cancel);
        assert!(!tracker.apply_state(1, 1, JobState::Running));
        assert!(tracker.apply_state(1, 2, JobState::Running));
        assert!(!tracker.accepts_generation(1, 1));
        assert!(tracker.accepts_generation(1, 2));

        let first = Outcome {
            operation_id: 1,
            ordinal: 0,
            actual_from: Some(PathBuf::from(r"C:\a\old.txt")),
            actual_to: Some(PathBuf::from(r"C:\b\old (2).txt")),
            post_state: Fingerprint::from_meta(5, 100, TimePrecision::SubSecond),
            bytes: 5,
            result: StepResult::Completed,
            error: ErrorCategory::None,
            inverse_ref: Some("move-back".into()),
        };
        tracker.record_outcome(first.clone());
        let retry = Outcome { result: StepResult::Failed, error: ErrorCategory::Io, ..first.clone() };
        assert_eq!(tracker.record_outcome(retry), &first);

        assert!(tracker.apply_state(1, 2, JobState::Completed));
        assert!(!tracker.apply_state(1, 3, JobState::Failed));
        tracker.forget_view(1);
        assert_eq!(tracker.terminal_state(1), Some(JobState::Completed));
        assert_eq!(tracker.outcome(1, 0), Some(&first));
    }

    #[test]
    fn path_escape_with_parent_traversal_is_rejected() {
        assert!(FileRef::stays_within(Path::new(r"C:\root"), Path::new(r"C:\root\sub\file.txt")));
        assert!(!FileRef::stays_within(Path::new(r"C:\root"), Path::new(r"C:\root\..\other\file.txt")));
        assert!(!FileRef::stays_within(Path::new(r"C:\root"), Path::new(r"C:\other\file.txt")));
    }
}
