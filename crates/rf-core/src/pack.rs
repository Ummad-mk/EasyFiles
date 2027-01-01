//! EasyPack: pure archive selection planner with presets, safety checks before
//! overrides, and local secret-like filename warnings (PK-01..PK-03).

use std::collections::BTreeSet;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::operation::Fingerprint;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PackPreset {
    University,
    Rust,
    NodeJs,
    Python,
    PrivateShare,
    FullBackup,
    Custom,
}

impl PackPreset {
    /// Convenience directory/file exclusions suggested for this preset.
    /// `FullBackup` applies no convenience exclusions.
    pub fn default_exclusions(self) -> &'static [&'static str] {
        match self {
            PackPreset::Rust => &["target", ".git"],
            PackPreset::NodeJs => &["node_modules", ".git", "dist"],
            PackPreset::Python => &[".venv", "venv", "__pycache__", ".git"],
            PackPreset::University => &[".git", "__pycache__", "target", "node_modules"],
            PackPreset::PrivateShare => &[".git", ".env", "target", "node_modules", ".venv"],
            PackPreset::FullBackup | PackPreset::Custom => &[],
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackCandidate {
    pub abs_path: PathBuf,
    pub rel_path: PathBuf,
    pub is_dir: bool,
    pub is_link: bool,
    pub size: u64,
    pub fingerprint: Fingerprint,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExcludeReason {
    Preset(String),
    UserOverride,
    EscapesRoot,
    UnsafeLink,
    DuplicateArchiveName,
    OutputInsideSelection,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PackEntry {
    pub rel_path: String,
    pub size: u64,
    pub fingerprint: Fingerprint,
    pub included: bool,
    pub reason: Option<ExcludeReason>,
    /// True if the filename resembles a secret/key/credential (never logged by name).
    pub secret_warning: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackPlan {
    pub entries: Vec<PackEntry>,
    pub included_count: usize,
    pub excluded_count: usize,
    pub estimated_bytes: u64,
    pub secret_warning_count: usize,
}

impl PackPlan {
    pub fn has_secret_warnings(&self) -> bool {
        self.secret_warning_count > 0
    }

    /// Returns whether a user override is allowed for `entry`. Safety rejections
    /// can never be overridden.
    pub fn can_override(entry: &PackEntry) -> bool {
        !matches!(
            entry.reason,
            Some(
                ExcludeReason::EscapesRoot
                    | ExcludeReason::UnsafeLink
                    | ExcludeReason::DuplicateArchiveName
                    | ExcludeReason::OutputInsideSelection
            )
        )
    }

    /// Returns entries currently marked included in deterministic sorted order.
    pub fn included_entries(&self) -> impl Iterator<Item = &PackEntry> {
        self.entries.iter().filter(|e| e.included)
    }
}

fn looks_like_secret_name(rel: &str) -> bool {
    let name = Path::new(rel)
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    name == ".env"
        || name.starts_with(".env.")
        || name.ends_with(".pem")
        || name.ends_with(".key")
        || name.ends_with(".pfx")
        || name.ends_with(".p12")
        || name.starts_with("id_rsa")
        || name.starts_with("id_ed25519")
        || name.contains("credentials")
        || name.contains("secret")
}

fn normalize_rel(rel: &Path) -> Result<String, ExcludeReason> {
    let mut parts = Vec::new();
    for c in rel.components() {
        match c {
            Component::Normal(n) => parts.push(n.to_string_lossy().into_owned()),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return Err(ExcludeReason::EscapesRoot),
        }
    }
    if parts.is_empty() {
        return Err(ExcludeReason::EscapesRoot);
    }
    Ok(parts.join("/"))
}

/// Builds a deterministic, sorted archive manifest. Safety checks always run
/// before user overrides so escaped paths, unsafe links, duplicates and output
/// archives inside the selection can never slip in.
pub fn plan_pack(
    preset: PackPreset,
    candidates: &[PackCandidate],
    output_path: &Path,
    force_include: &BTreeSet<String>,
    force_exclude: &BTreeSet<String>,
) -> PackPlan {
    let exclusions = preset.default_exclusions();
    let mut entries = Vec::with_capacity(candidates.len());
    let mut seen_names = BTreeSet::new();
    let mut sorted: Vec<&PackCandidate> = candidates.iter().filter(|c| !c.is_dir).collect();
    sorted.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));

    let mut included_count = 0usize;
    let mut excluded_count = 0usize;
    let mut estimated_bytes = 0u64;
    let mut secret_warning_count = 0usize;

    for c in sorted {
        let rel = match normalize_rel(&c.rel_path) {
            Ok(r) => r,
            Err(reason) => {
                excluded_count += 1;
                entries.push(PackEntry {
                    rel_path: String::new(),
                    size: c.size,
                    fingerprint: c.fingerprint.clone(),
                    included: false,
                    reason: Some(reason),
                    secret_warning: false,
                });
                continue;
            }
        };
        let secret = looks_like_secret_name(&rel);
        let safety_reject = if c.abs_path == output_path {
            Some(ExcludeReason::OutputInsideSelection)
        } else if c.is_link {
            Some(ExcludeReason::UnsafeLink)
        } else if !seen_names.insert(rel.to_ascii_lowercase()) {
            Some(ExcludeReason::DuplicateArchiveName)
        } else {
            None
        };

        let (included, reason) = if let Some(r) = safety_reject {
            (false, Some(r))
        } else if force_exclude.contains(&rel) {
            (false, Some(ExcludeReason::UserOverride))
        } else if force_include.contains(&rel) {
            (true, None)
        } else if let Some(hit) = rel
            .split('/')
            .find(|seg| exclusions.iter().any(|ex| ex.eq_ignore_ascii_case(seg)))
        {
            (false, Some(ExcludeReason::Preset(hit.to_string())))
        } else {
            (true, None)
        };

        if included {
            included_count += 1;
            estimated_bytes = estimated_bytes.saturating_add(c.size);
            if secret {
                secret_warning_count += 1;
            }
        } else {
            excluded_count += 1;
        }
        entries.push(PackEntry { rel_path: rel, size: c.size, fingerprint: c.fingerprint.clone(), included, reason, secret_warning: secret });
    }
    PackPlan { entries, included_count, excluded_count, estimated_bytes, secret_warning_count }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cand(abs: &str, rel: &str, size: u64, is_link: bool) -> PackCandidate {
        PackCandidate {
            abs_path: PathBuf::from(abs),
            rel_path: PathBuf::from(rel),
            is_dir: false,
            is_link,
            size,
            fingerprint: Fingerprint::from_meta(size, 100, crate::operation::TimePrecision::Second),
        }
    }

    #[test]
    fn safety_checks_run_before_overrides_and_presets_exclude_build_dirs() {
        let output = Path::new(r"C:\Proj\out.zip");
        let list = [
            cand(r"C:\Proj\src\main.rs", r"src/main.rs", 100, false),
            cand(r"C:\Proj\target\debug\app.exe", r"target/debug/app.exe", 9999, false),
            cand(r"C:\Proj\.env", r".env", 50, false),
            cand(r"C:\Proj\out.zip", r"out.zip", 10, false),
            cand(r"C:\Proj\bad", r"../secret.txt", 10, false),
            cand(r"C:\Proj\lnk", r"link.txt", 10, true),
        ];
        let mut force_include = BTreeSet::new();
        force_include.insert("../secret.txt".into());
        force_include.insert("out.zip".into());
        force_include.insert("link.txt".into());
        let plan = plan_pack(PackPreset::Rust, &list, output, &force_include, &BTreeSet::new());
        assert_eq!(plan.included_count, 2, "only src/main.rs and .env included");
        assert_eq!(plan.estimated_bytes, 150);
        assert_eq!(plan.secret_warning_count, 1);

        let full = plan_pack(PackPreset::FullBackup, &list[..2], output, &BTreeSet::new(), &BTreeSet::new());
        assert_eq!(full.included_count, 2, "full backup applies no convenience exclusions");
        assert!(!full.has_secret_warnings());
    }

    #[test]
    fn manual_overrides_toggle_regular_files_but_never_safety_rejections() {
        let output = Path::new(r"C:\Proj\out.zip");
        let list = [
            cand(r"C:\Proj\src\main.rs", r"src/main.rs", 100, false),
            cand(r"C:\Proj\target\keep.bin", r"target/keep.bin", 200, false),
            cand(r"C:\Proj\lnk", r"link.txt", 10, true),
        ];
        let mut force_include = BTreeSet::new();
        force_include.insert("target/keep.bin".into());
        force_include.insert("link.txt".into());
        let mut force_exclude = BTreeSet::new();
        force_exclude.insert("src/main.rs".into());
        let plan = plan_pack(PackPreset::Rust, &list, output, &force_include, &force_exclude);
        let included: Vec<&str> = plan.included_entries().map(|e| e.rel_path.as_str()).collect();
        assert_eq!(included, ["target/keep.bin"]);
        let link = plan.entries.iter().find(|e| e.rel_path == "link.txt").unwrap();
        assert!(!PackPlan::can_override(link));
        let keep = plan.entries.iter().find(|e| e.rel_path == "target/keep.bin").unwrap();
        assert!(PackPlan::can_override(keep));
    }
}
