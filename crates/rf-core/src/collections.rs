//! EasyCollections: live reference collections with manual links, smart queries
//! or their union, exclusions applied last, hard-link-preserving deduplication
//! and generation-checked cursor pagination (CL-01..CL-05).

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::operation::{EntryKey, FileRef};

pub const COLLECTION_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CollectionKind {
    Manual,
    Smart,
    #[default]
    Union,
}

/// Versioned collection definition (stores references only, never file bytes).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Collection {
    pub version: u32,
    pub id: String,
    pub revision: u64,
    pub name: String,
    pub kind: CollectionKind,
    pub scoped_roots: Vec<PathBuf>,
    pub query: String,
    pub query_grammar_version: u32,
    pub includes: Vec<FileRef>,
    pub exclusions: Vec<FileRef>,
    pub sort_by: String,
    pub columns: Vec<String>,
}

/// Stable pagination cursor bound to a snapshot generation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollectionCursor {
    pub snapshot_generation: u64,
    pub last_sort_key: String,
    pub last_id: String,
}

/// One paged slice of collection entries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectionPage {
    pub snapshot_generation: u64,
    pub items: Vec<FileRef>,
    pub next_cursor: Option<CollectionCursor>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CursorError {
    StaleSnapshot { expected: u64, actual: u64 },
}

fn entry_id(r: &FileRef) -> Option<EntryKey> {
    r.entry_key()
}

fn stable_id_string(key: &EntryKey) -> String {
    match key {
        EntryKey::Path { backend, root_id, path } => format!("{backend:?}:{root_id}:{}", path.to_string_lossy()),
        EntryKey::Remote { backend, root_id, id } => format!("{backend:?}:{root_id}:{id}"),
    }
}

/// Evaluates manual links, smart query matches, or their union with exclusions
/// applied last. Collapses repeated references to the exact same directory entry
/// while preserving distinct hard-link names.
pub fn evaluate_collection(collection: &Collection, smart_hits: &[FileRef]) -> Vec<FileRef> {
    let excluded: BTreeSet<EntryKey> = collection.exclusions.iter().filter_map(entry_id).collect();
    let mut by_entry: BTreeMap<EntryKey, FileRef> = BTreeMap::new();
    let mut add = |item: &FileRef| {
        let Some(key) = entry_id(item) else { return };
        if excluded.contains(&key) {
            return;
        }
        by_entry.entry(key).or_insert_with(|| item.clone());
    };
    if matches!(collection.kind, CollectionKind::Manual | CollectionKind::Union) {
        for item in &collection.includes {
            add(item);
        }
    }
    if matches!(collection.kind, CollectionKind::Smart | CollectionKind::Union) {
        for item in smart_hits {
            add(item);
        }
    }
    by_entry.into_values().collect()
}

/// Applies incremental watcher add/remove deltas to an existing snapshot,
/// keeping exclusions applied last and preserving distinct hard-link entries (CL-03).
pub fn apply_event_delta(
    current: &[FileRef],
    added: &[FileRef],
    removed: &[FileRef],
    exclusions: &[FileRef],
) -> Vec<FileRef> {
    let excluded: BTreeSet<EntryKey> = exclusions.iter().filter_map(entry_id).collect();
    let dropped: BTreeSet<EntryKey> = removed.iter().filter_map(entry_id).collect();
    let mut by_entry: BTreeMap<EntryKey, FileRef> = BTreeMap::new();
    for item in current.iter().chain(added.iter()) {
        let Some(key) = entry_id(item) else { continue };
        if dropped.contains(&key) || excluded.contains(&key) {
            continue;
        }
        by_entry.entry(key).or_insert_with(|| item.clone());
    }
    by_entry.into_values().collect()
}

/// Preview produced before importing a collection definition (CL-05).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectionImportPreview {
    pub collection: Collection,
    pub missing_roots: Vec<PathBuf>,
}

impl Collection {
    pub fn template_recent_pdfs(id: impl Into<String>, root: PathBuf) -> Self {
        Self {
            version: COLLECTION_VERSION,
            id: id.into(),
            revision: 1,
            name: "Recent PDFs".into(),
            kind: CollectionKind::Smart,
            scoped_roots: vec![root],
            query: "ext:pdf".into(),
            query_grammar_version: 1,
            includes: Vec::new(),
            exclusions: Vec::new(),
            sort_by: "modified_desc".into(),
            columns: vec!["name".into(), "folder".into(), "modified".into()],
        }
    }

    pub fn template_modified_git(id: impl Into<String>, repo_root: PathBuf) -> Self {
        Self {
            version: COLLECTION_VERSION,
            id: id.into(),
            revision: 1,
            name: "Modified Git files".into(),
            kind: CollectionKind::Manual,
            scoped_roots: vec![repo_root],
            query: String::new(),
            query_grammar_version: 1,
            includes: Vec::new(),
            exclusions: Vec::new(),
            sort_by: "name".into(),
            columns: vec!["name".into(), "folder".into(), "git".into()],
        }
    }

    pub fn template_received_downloads(id: impl Into<String>, downloads_root: PathBuf) -> Self {
        Self {
            version: COLLECTION_VERSION,
            id: id.into(),
            revision: 1,
            name: "Received downloads".into(),
            kind: CollectionKind::Smart,
            scoped_roots: vec![downloads_root],
            query: String::new(),
            query_grammar_version: 1,
            includes: Vec::new(),
            exclusions: Vec::new(),
            sort_by: "modified_desc".into(),
            columns: vec!["name".into(), "folder".into(), "size".into()],
        }
    }

    /// Exports a portable JSON definition containing no file bytes or credentials.
    pub fn export_portable(&self) -> std::io::Result<String> {
        serde_json::to_string_pretty(self).map_err(std::io::Error::other)
    }

    /// Validates imported roots before evaluation so missing locations can be rebound.
    pub fn prepare_import(self, root_exists: &dyn Fn(&PathBuf) -> bool) -> CollectionImportPreview {
        let missing_roots = self.scoped_roots.iter().filter(|r| !root_exists(r)).cloned().collect();
        CollectionImportPreview { collection: self, missing_roots }
    }
}

/// Returns a deterministic page of items using `cursor`. Rejects cursors from
/// older snapshot generations so UI paging never duplicates or skips silently.
pub fn page_collection(
    snapshot_generation: u64,
    items: &[FileRef],
    cursor: Option<&CollectionCursor>,
    limit: usize,
) -> Result<CollectionPage, CursorError> {
    if let Some(c) = cursor
        && c.snapshot_generation != snapshot_generation
    {
        return Err(CursorError::StaleSnapshot { expected: snapshot_generation, actual: c.snapshot_generation });
    }
    let mut keyed: Vec<(String, String, &FileRef)> = items
        .iter()
        .filter_map(|item| {
            let key = entry_id(item)?;
            let id = stable_id_string(&key);
            let sort_key = item
                .native_path
                .as_ref()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().to_lowercase())
                .or_else(|| item.remote_id.clone())
                .unwrap_or_default();
            Some((sort_key, id, item))
        })
        .collect();
    keyed.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

    let start = match cursor {
        None => 0,
        Some(c) => keyed
            .iter()
            .position(|(sk, id, _)| (sk.as_str(), id.as_str()) > (c.last_sort_key.as_str(), c.last_id.as_str()))
            .unwrap_or(keyed.len()),
    };
    let slice: Vec<_> = keyed.into_iter().skip(start).take(limit).collect();
    let has_more = slice.len() == limit && start + limit < items.len();
    let next_cursor = has_more.then(|| {
        let last = slice.last().unwrap();
        CollectionCursor { snapshot_generation, last_sort_key: last.0.clone(), last_id: last.1.clone() }
    });
    Ok(CollectionPage {
        snapshot_generation,
        items: slice.into_iter().map(|(_, _, r)| r.clone()).collect(),
        next_cursor,
    })
}

/// Versioned, atomic file store for collections (F0-04).
/// Newer schema versions open read-only and refuse writes so data is never downgraded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollectionFile {
    pub version: u32,
    pub collections: Vec<Collection>,
}

impl Default for CollectionFile {
    fn default() -> Self {
        Self { version: COLLECTION_VERSION, collections: Vec::new() }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedCollections {
    pub file: CollectionFile,
    pub read_only: bool,
}

impl CollectionFile {
    pub fn load(path: &std::path::Path) -> std::io::Result<LoadedCollections> {
        let text = match crate::read_config(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(LoadedCollections { file: Self::default(), read_only: false });
            }
            Err(e) => return Err(e),
        };
        let value: serde_json::Value = serde_json::from_str(&text).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        let version = value.get("version").and_then(serde_json::Value::as_u64).unwrap_or(1) as u32;
        if version > COLLECTION_VERSION {
            return Ok(LoadedCollections {
                file: CollectionFile { version, collections: Vec::new() },
                read_only: true,
            });
        }
        let parsed: Self = serde_json::from_value(value).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        Ok(LoadedCollections { file: parsed, read_only: false })
    }

    pub fn save(&self, path: &std::path::Path, read_only: bool) -> std::io::Result<()> {
        if read_only || self.version > COLLECTION_VERSION {
            return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "collection file is read-only (newer schema)"));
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::operation::ObjectId;

    #[test]
    fn union_deduplicates_same_entry_preserves_hard_links_and_applies_exclusions_last() {
        let obj = Some(ObjectId { volume_id: 1, file_id: 99 });
        let link_a = FileRef::local("r1", r"C:\A\same.pdf", obj);
        let link_b = FileRef::local("r1", r"C:\B\same.pdf", obj);
        let excluded = FileRef::local("r2", r"D:\Drop\skip.pdf", Some(ObjectId { volume_id: 2, file_id: 7 }));
        let col = Collection {
            version: COLLECTION_VERSION,
            id: "col-1".into(),
            revision: 1,
            name: "Reports".into(),
            kind: CollectionKind::Union,
            scoped_roots: vec![],
            query: "ext:pdf".into(),
            query_grammar_version: 1,
            includes: vec![link_a.clone(), link_a.clone(), excluded.clone()],
            exclusions: vec![excluded.clone()],
            sort_by: "name".into(),
            columns: vec![],
        };
        let smart = vec![link_a.clone(), link_b.clone(), excluded];
        let out = evaluate_collection(&col, &smart);
        assert_eq!(out.len(), 2, "duplicate entry collapsed, distinct hard link preserved, exclusion removed");
        assert!(out.contains(&link_a));
        assert!(out.contains(&link_b));
    }

    #[test]
    fn cursor_pagination_is_complete_and_rejects_stale_snapshot_generation() {
        let items: Vec<FileRef> = (0..5)
            .map(|i| FileRef::local("r", format!(r"C:\Dir\f{i}.txt"), None))
            .collect();
        let p1 = page_collection(1, &items, None, 2).unwrap();
        assert_eq!(p1.items.len(), 2);
        let p2 = page_collection(1, &items, p1.next_cursor.as_ref(), 2).unwrap();
        assert_eq!(p2.items.len(), 2);
        let p3 = page_collection(1, &items, p2.next_cursor.as_ref(), 2).unwrap();
        assert_eq!(p3.items.len(), 1);
        assert!(p3.next_cursor.is_none());

        let stale = page_collection(2, &items, p1.next_cursor.as_ref(), 2);
        assert_eq!(stale, Err(CursorError::StaleSnapshot { expected: 2, actual: 1 }));
    }

    #[test]
    fn newer_collection_schema_opens_read_only_and_save_keeps_backup() {
        let dir = std::env::temp_dir().join(format!("rf-col-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("collections.json");
        let file = CollectionFile::default();
        file.save(&path, false).unwrap();
        let mut updated = file.clone();
        updated.collections.push(Collection {
            version: COLLECTION_VERSION,
            id: "c1".into(),
            revision: 1,
            name: "Pinned".into(),
            kind: CollectionKind::Manual,
            scoped_roots: vec![],
            query: String::new(),
            query_grammar_version: 1,
            includes: vec![],
            exclusions: vec![],
            sort_by: "name".into(),
            columns: vec![],
        });
        updated.save(&path, false).unwrap();
        assert!(dir.join("collections.json.bak").exists());

        std::fs::write(&path, r#"{"version": 99, "collections": []}"#).unwrap();
        let loaded = CollectionFile::load(&path).unwrap();
        assert!(loaded.read_only);
        assert!(updated.save(&path, loaded.read_only).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn event_deltas_and_portable_import_preserve_exclusions_and_flag_missing_roots() {
        let a = FileRef::local("r", r"C:\Docs\a.pdf", None);
        let b = FileRef::local("r", r"C:\Docs\b.pdf", None);
        let c = FileRef::local("r", r"C:\Docs\c.pdf", None);
        let ex = FileRef::local("r", r"C:\Docs\skip.pdf", None);
        let next = apply_event_delta(&[a.clone(), b.clone()], &[c.clone(), ex.clone()], &[a], &[ex]);
        assert_eq!(next, vec![b, c]);

        let pdfs = Collection::template_recent_pdfs("tpl-pdf", PathBuf::from(r"E:\Offline"));
        let json = pdfs.export_portable().unwrap();
        let parsed: Collection = serde_json::from_str(&json).unwrap();
        let preview = parsed.prepare_import(&|p| p.starts_with(r"C:\"));
        assert_eq!(preview.missing_roots, vec![PathBuf::from(r"E:\Offline")]);
        assert_eq!(Collection::template_modified_git("tpl-git", PathBuf::from(r"C:\Repo")).kind, CollectionKind::Manual);
        assert_eq!(Collection::template_received_downloads("tpl-dl", PathBuf::from(r"C:\Dl")).sort_by, "modified_desc");
    }
}
