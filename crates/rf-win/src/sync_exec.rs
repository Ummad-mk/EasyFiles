//! EasySync one-way staged executor and overlap run lock (SY-03 / SY-04).
//!
//! Copies to a `.rf-sync.part` sibling, verifies streamed byte count and SHA-256
//! digest, rechecks destination state before publishing, never deletes
//! automatically, and checkpoints `SyncBaseFile` after each verified item.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use parking_lot::Mutex;
use rf_core::operation::{Digest, Fingerprint, TimePrecision};
use rf_core::sync::{RootError, SyncBaseEntry, SyncBaseFile, SyncProfile, profiles_overlap, validate_roots};
use sha2::{Digest as _, Sha256};

const CHUNK: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncExecOutcome {
    /// Source matches the verified common base and destination exists identically: zero writes.
    SkippedUnchanged,
    /// Staged, verified and atomically published to `dest`.
    Copied { dest: PathBuf, bytes: u64, sha256: String },
    /// Destination already existed with different bytes; kept both under a numbered name.
    KeptBoth { dest: PathBuf, bytes: u64, sha256: String },
    /// Stopped because `cancelled` fired; temporary `.part` removed and old target preserved.
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncExecError {
    InvalidRoots(RootError),
    UnsafeRelPath,
    SourceChangedSincePreview,
    VerificationMismatch,
    Io(String),
}

impl From<io::Error> for SyncExecError {
    fn from(e: io::Error) -> Self {
        Self::Io(e.to_string())
    }
}

/// Process-local lock ensuring overlapping sync profiles never run concurrently (SY-04).
#[derive(Clone, Default)]
pub struct SyncRunLock {
    active: Arc<Mutex<Vec<SyncProfile>>>,
}

pub struct SyncRunGuard {
    lock: SyncRunLock,
    id: String,
}

impl Drop for SyncRunGuard {
    fn drop(&mut self) {
        self.lock.active.lock().retain(|p| p.id != self.id);
    }
}

impl SyncRunLock {
    pub fn try_acquire(&self, profile: SyncProfile) -> Option<SyncRunGuard> {
        let mut active = self.active.lock();
        if active.iter().any(|p| p.id == profile.id || profiles_overlap(p, &profile)) {
            return None;
        }
        let id = profile.id.clone();
        active.push(profile);
        Some(SyncRunGuard { lock: self.clone(), id })
    }
}

fn safe_rel(rel: &str) -> Result<PathBuf, SyncExecError> {
    let mut out = PathBuf::new();
    for c in Path::new(rel).components() {
        match c {
            Component::Normal(n) => out.push(n),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return Err(SyncExecError::UnsafeRelPath),
        }
    }
    if out.as_os_str().is_empty() {
        return Err(SyncExecError::UnsafeRelPath);
    }
    Ok(out)
}

fn hash_file_sha256(path: &Path) -> io::Result<(u64, String)> {
    let mut f = File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; CHUNK];
    let mut bytes = 0u64;
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
        bytes = bytes.saturating_add(n as u64);
    }
    let hex: String = h.finalize().iter().map(|b| format!("{b:02x}")).collect();
    Ok((bytes, hex))
}

fn numbered_sibling(path: &Path) -> PathBuf {
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let ext = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let dir = path.parent().unwrap_or(Path::new(""));
    for n in 2..100_000u32 {
        let cand = dir.join(format!("{stem} (conflict {n}){ext}"));
        if !cand.exists() {
            return cand;
        }
    }
    path.to_path_buf()
}

/// Copies a single relative file one-way from `left_root` to `right_root` with
/// staging, SHA-256 verification, safe conflict preservation and checkpointing.
#[allow(clippy::too_many_arguments)]
pub fn execute_one_way_file(
    left_root: &Path,
    right_root: &Path,
    rel_path: &str,
    expected_left_size: u64,
    base: &mut SyncBaseFile,
    base_path: &Path,
    op_id: u64,
    cancelled: &dyn Fn() -> bool,
) -> Result<SyncExecOutcome, SyncExecError> {
    validate_roots(left_root, right_root).map_err(SyncExecError::InvalidRoots)?;
    let rel = safe_rel(rel_path)?;
    let src = left_root.join(&rel);
    let dst = right_root.join(&rel);

    let src_meta = fs::symlink_metadata(&src)?;
    if src_meta.file_type().is_symlink() || src_meta.is_dir() || src_meta.len() != expected_left_size {
        return Err(SyncExecError::SourceChangedSincePreview);
    }
    let (src_bytes, src_sha) = hash_file_sha256(&src)?;
    if src_bytes != expected_left_size {
        return Err(SyncExecError::SourceChangedSincePreview);
    }
    let src_mtime = src_meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as i64);
    let src_fp = Fingerprint::from_meta(src_bytes, src_mtime, TimePrecision::SubSecond).with_digest(Digest::sha256(src_sha.clone()));

    if dst.exists() {
        let (dst_bytes, dst_sha) = hash_file_sha256(&dst)?;
        if dst_bytes == src_bytes && dst_sha == src_sha {
            // Re-running an already-synced file performs zero writes.
            base.entries.insert(
                rel_path.to_string(),
                SyncBaseEntry { rel_path: rel_path.to_string(), left_base: src_fp.clone(), right_base: src_fp, last_verified_op_id: op_id },
            );
            base.save_checkpoint(base_path, false)?;
            return Ok(SyncExecOutcome::SkippedUnchanged);
        }
    }

    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent)?;
    }
    let part = dst.with_file_name(format!(
        "{}.rf-sync.{}.part",
        dst.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        std::process::id()
    ));

    let mut reader = File::open(&src)?;
    let mut writer = File::create(&part)?;
    let mut buf = vec![0u8; CHUNK];
    let mut hasher = Sha256::new();
    let mut copied = 0u64;
    loop {
        if cancelled() {
            drop(writer);
            let _ = fs::remove_file(&part);
            return Ok(SyncExecOutcome::Cancelled);
        }
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        writer.write_all(&buf[..n])?;
        hasher.update(&buf[..n]);
        copied = copied.saturating_add(n as u64);
    }
    writer.sync_all()?;
    drop(writer);

    let staged_hex: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if copied != src_bytes || staged_hex != src_sha {
        let _ = fs::remove_file(&part);
        return Err(SyncExecError::VerificationMismatch);
    }
    // Re-read the staged sibling from disk to ensure bytes actually landed.
    let (disk_bytes, disk_sha) = hash_file_sha256(&part)?;
    if disk_bytes != src_bytes || disk_sha != src_sha {
        let _ = fs::remove_file(&part);
        return Err(SyncExecError::VerificationMismatch);
    }

    let kept_both = dst.exists();
    let target = if kept_both { numbered_sibling(&dst) } else { dst };
    fs::rename(&part, &target).inspect_err(|_| {
        let _ = fs::remove_file(&part);
    })?;

    if !kept_both {
        base.entries.insert(
            rel_path.to_string(),
            SyncBaseEntry { rel_path: rel_path.to_string(), left_base: src_fp.clone(), right_base: src_fp, last_verified_op_id: op_id },
        );
        base.save_checkpoint(base_path, false)?;
        Ok(SyncExecOutcome::Copied { dest: target, bytes: copied, sha256: staged_hex })
    } else {
        Ok(SyncExecOutcome::KeptBoth { dest: target, bytes: copied, sha256: staged_hex })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rf_core::sync::SyncDirection;

    #[test]
    fn one_way_staged_copy_is_idempotent_preserves_conflicts_and_cleans_cancelled_parts() {
        let dir = std::env::temp_dir().join(format!("rf-sync-exec-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let left = dir.join("left");
        let right = dir.join("right");
        let base_path = dir.join("base.json");
        fs::create_dir_all(&left).unwrap();
        fs::create_dir_all(&right).unwrap();
        let src = left.join("notes.txt");
        fs::write(&src, b"hello easysync").unwrap();
        let size = fs::metadata(&src).unwrap().len();
        let mut base = SyncBaseFile::new("p1");

        // Cancellation removes .part and leaves destination untouched.
        let cancelled = execute_one_way_file(&left, &right, "notes.txt", size, &mut base, &base_path, 1, &|| true).unwrap();
        assert_eq!(cancelled, SyncExecOutcome::Cancelled);
        assert!(!right.join("notes.txt").exists());

        // Post-preview size mismatch refused.
        assert_eq!(
            execute_one_way_file(&left, &right, "notes.txt", size + 1, &mut base, &base_path, 1, &|| false),
            Err(SyncExecError::SourceChangedSincePreview)
        );

        // First copy succeeds and checkpoints common base.
        let first = execute_one_way_file(&left, &right, "notes.txt", size, &mut base, &base_path, 1, &|| false).unwrap();
        assert!(matches!(first, SyncExecOutcome::Copied { bytes: 14, .. }));
        assert_eq!(fs::read(right.join("notes.txt")).unwrap(), b"hello easysync");
        assert!(base.entries.contains_key("notes.txt"));

        // Re-running performs zero further writes.
        let second = execute_one_way_file(&left, &right, "notes.txt", size, &mut base, &base_path, 2, &|| false).unwrap();
        assert_eq!(second, SyncExecOutcome::SkippedUnchanged);

        // Different bytes at destination preserve both under a conflict name.
        fs::write(right.join("notes.txt"), b"local edit").unwrap();
        let third = execute_one_way_file(&left, &right, "notes.txt", size, &mut base, &base_path, 3, &|| false).unwrap();
        assert!(matches!(third, SyncExecOutcome::KeptBoth { .. }));
        assert_eq!(fs::read(right.join("notes.txt")).unwrap(), b"local edit");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn sync_run_lock_rejects_overlapping_profiles() {
        let lock = SyncRunLock::default();
        let a = SyncProfile { id: "a".into(), name: "A".into(), left_root: PathBuf::from(r"C:\Docs"), right_root: PathBuf::from(r"D:\Bak"), direction: SyncDirection::OneWayLeftToRight, exclusions: vec![] };
        let overlap = SyncProfile { id: "b".into(), name: "B".into(), left_root: PathBuf::from(r"D:\Bak\Sub"), right_root: PathBuf::from(r"E:\Out"), direction: SyncDirection::OneWayLeftToRight, exclusions: vec![] };
        let disjoint = SyncProfile { id: "c".into(), name: "C".into(), left_root: PathBuf::from(r"F:\Pics"), right_root: PathBuf::from(r"G:\Pics"), direction: SyncDirection::OneWayLeftToRight, exclusions: vec![] };

        let _ga = lock.try_acquire(a).expect("first acquires");
        assert!(lock.try_acquire(overlap).is_none(), "overlapping profile must be blocked");
        assert!(lock.try_acquire(disjoint).is_some(), "disjoint profile runs concurrently");
    }
}
