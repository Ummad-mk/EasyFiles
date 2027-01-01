//! EasyWorkspaces: versioned workspace definitions extending existing projects
//! and named sessions with split proportions, collection IDs, contextual rule
//! references and import rebinding (WP-01..WP-04).

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub const WORKSPACE_VERSION: u32 = 1;

/// An optional app shortcut reference (no arbitrary command lines or secrets).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppShortcut {
    pub label: String,
    pub app_id: String,
    /// Imported shortcuts stay disabled until the user reviews and approves them.
    pub enabled: bool,
}

/// Versioned workspace record referencing existing `Project` / `NamedSession` by ID.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Workspace {
    pub version: u32,
    pub id: String,
    pub name: String,
    pub project_id: Option<String>,
    pub session_name: Option<String>,
    /// Left/top pane fraction in `[0.1, 0.9]`.
    pub split_ratio: f32,
    pub root_aliases: BTreeMap<String, PathBuf>,
    pub collection_ids: Vec<String>,
    pub rule_ids: Vec<u32>,
    pub rules_enabled: bool,
    pub app_shortcuts: Vec<AppShortcut>,
}

/// Preview produced before importing a workspace definition.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportPreview {
    pub workspace: Workspace,
    pub missing_aliases: Vec<String>,
}

impl Workspace {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.id.trim().is_empty() || self.name.trim().is_empty() {
            return Err("Workspace requires an id and name");
        }
        if !(0.1..=0.9).contains(&self.split_ratio) {
            return Err("Split ratio must stay between 0.1 and 0.9");
        }
        Ok(())
    }

    /// Prepares an imported workspace: disables rules and app shortcuts until
    /// explicitly reviewed, and reports any aliases that must be rebound.
    pub fn prepare_import(mut self, alias_exists: &dyn Fn(&PathBuf) -> bool) -> ImportPreview {
        self.rules_enabled = false;
        for app in &mut self.app_shortcuts {
            app.enabled = false;
        }
        let missing_aliases = self
            .root_aliases
            .iter()
            .filter(|(_, p)| !alias_exists(p))
            .map(|(k, _)| k.clone())
            .collect();
        ImportPreview { workspace: self, missing_aliases }
    }

    pub fn rebind_alias(&mut self, alias: &str, new_path: PathBuf) -> bool {
        if let Some(slot) = self.root_aliases.get_mut(alias) {
            *slot = new_path;
            true
        } else {
            false
        }
    }

    /// Exports a versioned workspace definition with root aliases and no secrets.
    pub fn export_portable(&self) -> std::io::Result<String> {
        serde_json::to_string_pretty(self).map_err(std::io::Error::other)
    }

    pub fn template_university(id: impl Into<String>) -> Self {
        Self {
            version: WORKSPACE_VERSION,
            id: id.into(),
            name: "University".into(),
            project_id: None,
            session_name: None,
            split_ratio: 0.5,
            root_aliases: BTreeMap::new(),
            collection_ids: Vec::new(),
            rule_ids: Vec::new(),
            rules_enabled: false,
            app_shortcuts: Vec::new(),
        }
    }

    pub fn template_development(id: impl Into<String>) -> Self {
        Self {
            version: WORKSPACE_VERSION,
            id: id.into(),
            name: "Development".into(),
            project_id: None,
            session_name: None,
            split_ratio: 0.6,
            root_aliases: BTreeMap::new(),
            collection_ids: Vec::new(),
            rule_ids: Vec::new(),
            rules_enabled: false,
            app_shortcuts: Vec::new(),
        }
    }

    pub fn template_photography(id: impl Into<String>) -> Self {
        Self {
            version: WORKSPACE_VERSION,
            id: id.into(),
            name: "Photography".into(),
            project_id: None,
            session_name: None,
            split_ratio: 0.5,
            root_aliases: BTreeMap::new(),
            collection_ids: Vec::new(),
            rule_ids: Vec::new(),
            rules_enabled: false,
            app_shortcuts: Vec::new(),
        }
    }
}

/// Versioned, atomic file store for workspaces (F0-04).
/// Newer schema versions open read-only and refuse writes so data is never downgraded.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceFile {
    pub version: u32,
    pub workspaces: Vec<Workspace>,
}

impl Default for WorkspaceFile {
    fn default() -> Self {
        Self { version: WORKSPACE_VERSION, workspaces: Vec::new() }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct LoadedWorkspaces {
    pub file: WorkspaceFile,
    pub read_only: bool,
}

impl WorkspaceFile {
    pub fn load(path: &std::path::Path) -> std::io::Result<LoadedWorkspaces> {
        let text = match crate::read_config(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(LoadedWorkspaces { file: Self::default(), read_only: false });
            }
            Err(e) => return Err(e),
        };
        let value: serde_json::Value = serde_json::from_str(&text).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        let version = value.get("version").and_then(serde_json::Value::as_u64).unwrap_or(1) as u32;
        if version > WORKSPACE_VERSION {
            return Ok(LoadedWorkspaces {
                file: WorkspaceFile { version, workspaces: Vec::new() },
                read_only: true,
            });
        }
        let parsed: Self = serde_json::from_value(value).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        Ok(LoadedWorkspaces { file: parsed, read_only: false })
    }

    pub fn save(&self, path: &std::path::Path, read_only: bool) -> std::io::Result<()> {
        if read_only || self.version > WORKSPACE_VERSION {
            return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "workspace file is read-only (newer schema)"));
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

    #[test]
    fn imported_workspace_disables_rules_and_apps_and_flags_missing_roots() {
        let mut aliases = BTreeMap::new();
        aliases.insert("repo".into(), PathBuf::from(r"C:\Dev\Repo"));
        aliases.insert("usb".into(), PathBuf::from(r"E:\OfflineDrive"));
        let ws = Workspace {
            version: WORKSPACE_VERSION,
            id: "ws-dev".into(),
            name: "Development".into(),
            project_id: Some("proj-1".into()),
            session_name: Some("Main".into()),
            split_ratio: 0.5,
            root_aliases: aliases,
            collection_ids: vec!["col-modified".into()],
            rule_ids: vec![2],
            rules_enabled: true,
            app_shortcuts: vec![AppShortcut { label: "Editor".into(), app_id: "code".into(), enabled: true }],
        };
        assert!(ws.validate().is_ok());
        let preview = ws.prepare_import(&|p| p.starts_with(r"C:\Dev"));
        assert!(!preview.workspace.rules_enabled);
        assert!(preview.workspace.app_shortcuts.iter().all(|a| !a.enabled));
        assert_eq!(preview.missing_aliases, ["usb"]);
    }

    #[test]
    fn newer_workspace_schema_opens_read_only_and_save_keeps_backup() {
        let dir = std::env::temp_dir().join(format!("rf-ws-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("workspaces.json");
        let file = WorkspaceFile::default();
        file.save(&path, false).unwrap();
        file.save(&path, false).unwrap();
        assert!(dir.join("workspaces.json.bak").exists());

        std::fs::write(&path, r#"{"version": 99, "workspaces": []}"#).unwrap();
        let loaded = WorkspaceFile::load(&path).unwrap();
        assert!(loaded.read_only);
        assert!(file.save(&path, loaded.read_only).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn workspace_templates_validate_and_alias_rebind_updates_missing_root() {
        let mut ws = Workspace::template_development("ws-dev");
        ws.root_aliases.insert("repo".into(), PathBuf::from(r"E:\Missing"));
        assert!(ws.validate().is_ok());
        assert!(ws.rebind_alias("repo", PathBuf::from(r"C:\Dev\Repo")));
        let json = ws.export_portable().unwrap();
        let parsed: Workspace = serde_json::from_str(&json).unwrap();
        let preview = parsed.prepare_import(&|p| p.starts_with(r"C:\Dev"));
        assert!(preview.missing_aliases.is_empty());
        assert!(Workspace::template_university("ws-uni").validate().is_ok());
        assert!(Workspace::template_photography("ws-photo").validate().is_ok());
    }
}
