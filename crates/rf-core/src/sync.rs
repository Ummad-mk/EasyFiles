//! EasySync: pure root validation, one-way preview and common-base two-way
//! reconciliation following SY-01..SY-05. Never deletes automatically and
//! never treats an offline volume as an empty tree.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::entry::fold_case;
use crate::operation::Fingerprint;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncDirection {
    OneWayLeftToRight,
    OneWayRightToLeft,
    TwoWay,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncProfile {
    pub id: String,
    pub name: String,
    pub left_root: PathBuf,
    pub right_root: PathBuf,
    pub direction: SyncDirection,
    pub exclusions: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RootError {
    IdenticalRoots,
    NestedRoots,
}

impl SyncProfile {
    /// Rejects identical or nested roots so a profile cannot sync into itself.
    pub fn validate_roots_only(&self) -> Result<(), RootError> {
        validate_roots(&self.left_root, &self.right_root)
    }
}

pub const SYNC_BASE_VERSION: u32 = 1;

/// Per-entry verified common-base record for EasySync (SY-01/SY-05).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncBaseEntry {
    pub rel_path: String,
    pub left_base: Fingerprint,
    pub right_base: Fingerprint,
    pub last_verified_op_id: u64,
}

/// Versioned, atomic common-base store for one sync profile.
/// Newer schema versions open read-only and refuse writes so a common base is
/// never downgraded or rebuilt from one side.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyncBaseFile {
    pub version: u32,
    pub profile_id: String,
    pub entries: std::collections::BTreeMap<String, SyncBaseEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedSyncBase {
    pub file: SyncBaseFile,
    pub read_only: bool,
}

impl SyncBaseFile {
    pub fn new(profile_id: impl Into<String>) -> Self {
        Self { version: SYNC_BASE_VERSION, profile_id: profile_id.into(), entries: std::collections::BTreeMap::new() }
    }

    pub fn load(path: &Path, profile_id: &str) -> std::io::Result<LoadedSyncBase> {
        let text = match crate::read_config(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(LoadedSyncBase { file: Self::new(profile_id), read_only: false });
            }
            Err(e) => return Err(e),
        };
        let value: serde_json::Value = serde_json::from_str(&text).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        let version = value.get("version").and_then(serde_json::Value::as_u64).unwrap_or(1) as u32;
        if version > SYNC_BASE_VERSION {
            return Ok(LoadedSyncBase {
                file: SyncBaseFile { version, profile_id: profile_id.into(), entries: std::collections::BTreeMap::new() },
                read_only: true,
            });
        }
        let file: Self = serde_json::from_value(value).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        Ok(LoadedSyncBase { file, read_only: false })
    }

    pub fn save_checkpoint(&self, path: &Path, read_only: bool) -> std::io::Result<()> {
        if read_only || self.version > SYNC_BASE_VERSION {
            return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "sync base file is read-only (newer schema)"));
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        if path.exists() {
            let mut bak = path.file_name().map(|n| n.to_os_string()).unwrap_or_default();
            bak.push(".bak");
            let _ = std::fs::copy(path, path.with_file_name(bak));
        }
        let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
        let bytes = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(&tmp, path).inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
    }
}

/// Returns true if two sync profiles share an identical or nested root so the
/// scheduler refuses to run them concurrently (SY-04).
pub fn profiles_overlap(a: &SyncProfile, b: &SyncProfile) -> bool {
    let pairs = [
        (&a.left_root, &b.left_root),
        (&a.left_root, &b.right_root),
        (&a.right_root, &b.left_root),
        (&a.right_root, &b.right_root),
    ];
    pairs.into_iter().any(|(x, y)| validate_roots(x, y).is_err())
}

fn norm_path(p: &Path) -> String {
    let s = fold_case(&p.to_string_lossy().replace('/', "\\"));
    if s.len() > 3 { s.trim_end_matches('\\').to_string() } else { s }
}

/// Rejects identical or nested roots so a profile cannot sync into itself.
pub fn validate_roots(left: &Path, right: &Path) -> Result<(), RootError> {
    let l = norm_path(left);
    let r = norm_path(right);
    if l == r {
        return Err(RootError::IdenticalRoots);
    }
    let sep_l = if l.ends_with('\\') { l.clone() } else { format!("{l}\\") };
    let sep_r = if r.ends_with('\\') { r.clone() } else { format!("{r}\\") };
    if l.starts_with(&sep_r) || r.starts_with(&sep_l) {
        return Err(RootError::NestedRoots);
    }
    Ok(())
}

/// Side state compared against the last verified common base.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SideChange {
    Unchanged,
    Modified(Fingerprint),
    Deleted,
}

/// Two-way reconciliation decision matching the SY-05 table verbatim.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TwoWayAction {
    Skip,
    CopyLeftToRight,
    CopyRightToLeft,
    AdvanceBaseEqualDigest,
    ConflictKeepBothOrAsk,
    ConflictPreserveSurvivor,
    ReportMissingLeaveSurvivor,
    PausePreservePriorBase,
}

/// Pure SY-05 two-way reconciliation function.
pub fn reconcile_two_way(
    scan_complete: bool,
    left: &SideChange,
    right: &SideChange,
) -> TwoWayAction {
    if !scan_complete {
        return TwoWayAction::PausePreservePriorBase;
    }
    match (left, right) {
        (SideChange::Unchanged, SideChange::Unchanged) => TwoWayAction::Skip,
        (SideChange::Modified(_), SideChange::Unchanged) => TwoWayAction::CopyLeftToRight,
        (SideChange::Unchanged, SideChange::Modified(_)) => TwoWayAction::CopyRightToLeft,
        (SideChange::Modified(l), SideChange::Modified(r)) => match l.matches_strong(r) {
            Some(true) => TwoWayAction::AdvanceBaseEqualDigest,
            Some(false) | None => TwoWayAction::ConflictKeepBothOrAsk,
        },
        (SideChange::Deleted, SideChange::Modified(_)) | (SideChange::Modified(_), SideChange::Deleted) => {
            TwoWayAction::ConflictPreserveSurvivor
        }
        (SideChange::Deleted, SideChange::Unchanged) | (SideChange::Unchanged, SideChange::Deleted) => {
            TwoWayAction::ReportMissingLeaveSurvivor
        }
        (SideChange::Deleted, SideChange::Deleted) => TwoWayAction::Skip,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation::{Digest, TimePrecision};

    #[test]
    fn rejects_identical_and_nested_roots() {
        assert_eq!(validate_roots(Path::new(r"C:\A"), Path::new(r"c:/a/")), Err(RootError::IdenticalRoots));
        assert_eq!(validate_roots(Path::new(r"C:\A"), Path::new(r"C:\A\Sub")), Err(RootError::NestedRoots));
        assert!(validate_roots(Path::new(r"C:\A"), Path::new(r"C:\AB")).is_ok());
    }

    #[test]
    fn two_way_table_handles_all_seven_cases() {
        let f1 = Fingerprint::from_meta(10, 100, TimePrecision::Second).with_digest(Digest::sha256("aa"));
        let f1_same = Fingerprint::from_meta(10, 200, TimePrecision::Second).with_digest(Digest::sha256("aa"));
        let f2 = Fingerprint::from_meta(10, 100, TimePrecision::Second).with_digest(Digest::sha256("bb"));
        let f_no_digest = Fingerprint::from_meta(10, 100, TimePrecision::Second);

        assert_eq!(reconcile_two_way(true, &SideChange::Unchanged, &SideChange::Unchanged), TwoWayAction::Skip);
        assert_eq!(reconcile_two_way(true, &SideChange::Modified(f1.clone()), &SideChange::Unchanged), TwoWayAction::CopyLeftToRight);
        assert_eq!(reconcile_two_way(true, &SideChange::Unchanged, &SideChange::Modified(f1.clone())), TwoWayAction::CopyRightToLeft);
        assert_eq!(reconcile_two_way(true, &SideChange::Modified(f1.clone()), &SideChange::Modified(f1_same)), TwoWayAction::AdvanceBaseEqualDigest);
        assert_eq!(reconcile_two_way(true, &SideChange::Modified(f1.clone()), &SideChange::Modified(f2)), TwoWayAction::ConflictKeepBothOrAsk);
        assert_eq!(reconcile_two_way(true, &SideChange::Modified(f_no_digest.clone()), &SideChange::Modified(f_no_digest)), TwoWayAction::ConflictKeepBothOrAsk);
        assert_eq!(reconcile_two_way(true, &SideChange::Deleted, &SideChange::Modified(f1)), TwoWayAction::ConflictPreserveSurvivor);
        assert_eq!(reconcile_two_way(true, &SideChange::Deleted, &SideChange::Unchanged), TwoWayAction::ReportMissingLeaveSurvivor);
        assert_eq!(reconcile_two_way(false, &SideChange::Deleted, &SideChange::Unchanged), TwoWayAction::PausePreservePriorBase);
    }

    #[test]
    fn sync_base_persists_checkpoints_protects_newer_schemas_and_detects_overlaps() {
        let dir = std::env::temp_dir().join(format!("rf-sync-base-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("base.json");

        let mut base = SyncBaseFile::new("prof-1");
        let fp = Fingerprint::from_meta(42, 1000, TimePrecision::Second).with_digest(Digest::sha256("deadbeef"));
        base.entries.insert(
            "notes.txt".into(),
            SyncBaseEntry { rel_path: "notes.txt".into(), left_base: fp.clone(), right_base: fp, last_verified_op_id: 7 },
        );
        base.save_checkpoint(&path, false).unwrap();
        base.save_checkpoint(&path, false).unwrap();
        assert!(dir.join("base.json.bak").exists());

        let reloaded = SyncBaseFile::load(&path, "prof-1").unwrap();
        assert!(!reloaded.read_only);
        assert_eq!(reloaded.file.entries.get("notes.txt").unwrap().last_verified_op_id, 7);

        std::fs::write(&path, r#"{"version": 99, "profile_id": "prof-1", "entries": {}}"#).unwrap();
        let newer = SyncBaseFile::load(&path, "prof-1").unwrap();
        assert!(newer.read_only);
        assert!(base.save_checkpoint(&path, newer.read_only).is_err());

        let p1 = SyncProfile { id: "1".into(), name: "A".into(), left_root: PathBuf::from(r"C:\Docs"), right_root: PathBuf::from(r"D:\Backup"), direction: SyncDirection::OneWayLeftToRight, exclusions: vec![] };
        let p2 = SyncProfile { id: "2".into(), name: "B".into(), left_root: PathBuf::from(r"D:\Backup\Sub"), right_root: PathBuf::from(r"E:\Mirror"), direction: SyncDirection::TwoWay, exclusions: vec![] };
        let p3 = SyncProfile { id: "3".into(), name: "C".into(), left_root: PathBuf::from(r"F:\Photos"), right_root: PathBuf::from(r"G:\Photos"), direction: SyncDirection::TwoWay, exclusions: vec![] };
        assert!(profiles_overlap(&p1, &p2));
        assert!(!profiles_overlap(&p1, &p3));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
