//! EasyFlow: one versioned rule engine with Simple Mode and Developer Mode
//! editing, segment-normalized matching, Zone.Identifier provenance parsing,
//! and zero-write manual preview (FL-01..FL-03).

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::entry::fold_case;
use crate::organize::rule::{Action, Condition, FileFact, FileKind, Join, stem_of};

pub const FLOW_VERSION: u32 = 1;
/// Hard cap on `Zone.Identifier` bytes parsed so malformed ADS streams cannot bloat memory.
pub const MAX_ZONE_BYTES: usize = 64 * 1024;
/// Hard cap on Developer Mode condition nesting depth (FL-02).
pub const MAX_EXPR_DEPTH: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FlowTrigger {
    #[default]
    Manual,
    Arrival,
    Change,
    Schedule { interval_mins: u32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictPolicy {
    #[default]
    Numbered,
    Skip,
    Ask,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiteMatch {
    pub host: String,
    pub include_subdomains: bool,
}

/// Download provenance extracted from a file's `Zone.Identifier` stream.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Provenance {
    pub zone_id: Option<u32>,
    pub host_url: Option<String>,
    pub referrer_url: Option<String>,
}

/// Parses bounded `Zone.Identifier` text, keeping HostUrl and ReferrerUrl separate.
pub fn parse_zone_identifier(raw: &str) -> Provenance {
    let slice = if raw.len() > MAX_ZONE_BYTES { &raw[..MAX_ZONE_BYTES] } else { raw };
    let mut prov = Provenance::default();
    for line in slice.lines() {
        let trimmed = line.trim();
        if let Some(v) = trimmed.strip_prefix("ZoneId=") {
            prov.zone_id = v.trim().parse::<u32>().ok();
        } else if let Some(v) = trimmed.strip_prefix("HostUrl=") {
            let v = v.trim();
            if !v.is_empty() {
                prov.host_url = Some(v.to_string());
            }
        } else if let Some(v) = trimmed.strip_prefix("ReferrerUrl=") {
            let v = v.trim();
            if !v.is_empty() {
                prov.referrer_url = Some(v.to_string());
            }
        }
    }
    prov
}

/// Extracts and normalizes the hostname from an HTTP/HTTPS/file URL.
pub fn extract_host(url: &str) -> Option<String> {
    let rest = url.trim().split_once("://").map(|(_, r)| r).unwrap_or(url.trim());
    let authority = rest.split(['/', '?', '#']).next()?;
    let host_port = authority.rsplit_once('@').map(|(_, h)| h).unwrap_or(authority);
    let host = if let Some(stripped) = host_port.strip_prefix('[') {
        stripped.split(']').next()?
    } else {
        host_port.split(':').next()?
    };
    let clean = host.trim_end_matches('.').to_ascii_lowercase();
    (!clean.is_empty()).then_some(clean)
}

/// Compares normalized hostnames exactly unless `include_subdomains` is set
/// with a strict dot boundary (so `evil-canvas.edu` never matches `canvas.edu`).
pub fn host_matches(actual_host: &str, rule: &SiteMatch) -> bool {
    let actual = actual_host.trim_end_matches('.').to_ascii_lowercase();
    let expected = rule.host.trim_end_matches('.').to_ascii_lowercase();
    if expected.is_empty() || actual.is_empty() {
        return false;
    }
    if actual == expected {
        return true;
    }
    rule.include_subdomains && actual.ends_with(&format!(".{expected}"))
}

/// Splits a file stem on runs of spaces, underscores and hyphens, case-folding
/// each segment for deterministic matching.
pub fn split_segments(stem: &str) -> Vec<String> {
    fold_case(stem)
        .split(|c: char| c.is_whitespace() || c == '_' || c == '-')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect()
}

/// Matches a required phrase against contiguous normalized segments.
pub fn matches_required_phrase(segments: &[String], phrase: &str) -> bool {
    let wanted = split_segments(phrase);
    if wanted.is_empty() {
        return false;
    }
    segments.windows(wanted.len()).any(|w| w == wanted.as_slice())
}

/// Short assignment prefix match: accepts only the exact segment OR that prefix
/// followed strictly by ASCII digits (e.g. `A` matches `A`, `A1`, `A5`, `a20`;
/// `LA` matches `LA12`; `LAB` does NOT match `LA`).
pub fn match_assignment_prefix<'a>(segments: &'a [String], prefix: &str) -> Option<&'a str> {
    let wanted = fold_case(prefix.trim());
    if wanted.is_empty() {
        return None;
    }
    segments.iter().find_map(|seg| {
        let rest = seg.strip_prefix(wanted.as_str())?;
        (rest.is_empty() || rest.bytes().all(|b| b.is_ascii_digit())).then_some(seg.as_str())
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum FlowCondition {
    Legacy(Condition),
    RequiredPhrase(String),
    SegmentPrefix(String),
    Site(SiteMatch),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", content = "items", rename_all = "snake_case")]
pub enum FlowExpr {
    All(Vec<FlowExpr>),
    Any(Vec<FlowExpr>),
    None(Vec<FlowExpr>),
    Leaf(FlowCondition),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FlowStep {
    Legacy(Action),
    MoveTo { folder: PathBuf },
    CopyTo { folder: PathBuf },
    CreateFolder { folder: PathBuf },
    Tag { label: String },
}

/// Unified rule representation used by both Simple Mode and Developer Mode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Flow {
    pub version: u32,
    pub id: u32,
    pub revision: u64,
    pub name: String,
    pub enabled: bool,
    pub folder: PathBuf,
    pub subfolders: bool,
    pub trigger: FlowTrigger,
    pub expr: FlowExpr,
    pub steps: Vec<FlowStep>,
    pub priority: i32,
    pub conflict: ConflictPolicy,
}

impl Flow {
    /// Adapts a legacy v1 `Rule` into a single-action `Flow` in memory,
    /// preserving ID, enabled state, folder scope and matching semantics.
    pub fn from_legacy(rule: &crate::organize::Rule) -> Self {
        let leaves: Vec<FlowExpr> = rule.conditions.iter().cloned().map(|c| FlowExpr::Leaf(FlowCondition::Legacy(c))).collect();
        let expr = match rule.join {
            Join::All => FlowExpr::All(leaves),
            Join::Any => FlowExpr::Any(leaves),
        };
        Self {
            version: FLOW_VERSION,
            id: rule.id,
            revision: 1,
            name: rule.name.clone(),
            enabled: rule.enabled,
            folder: rule.folder.clone(),
            subfolders: rule.subfolders,
            trigger: if rule.auto { FlowTrigger::Arrival } else { FlowTrigger::Manual },
            expr,
            steps: vec![FlowStep::Legacy(rule.action.clone())],
            priority: 0,
            conflict: ConflictPolicy::Numbered,
        }
    }

    /// Checks expression depth, non-empty name, and obvious self-move loops
    /// before saving or executing a flow (FL-02).
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.name.trim().is_empty() {
            return Err("Flow requires a name");
        }
        if expr_depth(&self.expr) > MAX_EXPR_DEPTH {
            return Err("Flow expression exceeds maximum nesting depth");
        }
        for step in &self.steps {
            if let FlowStep::MoveTo { folder } = step
                && folder == &self.folder
            {
                return Err("Move destination matches source folder");
            }
        }
        Ok(())
    }
}

fn expr_depth(expr: &FlowExpr) -> usize {
    match expr {
        FlowExpr::Leaf(_) => 1,
        FlowExpr::All(items) | FlowExpr::Any(items) | FlowExpr::None(items) => {
            1 + items.iter().map(expr_depth).max().unwrap_or(0)
        }
    }
}

/// Versioned, atomic store for EasyFlow rules with backup-before-save and
/// read-only protection for newer schemas (F0-04 / FL-01).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlowFile {
    pub version: u32,
    pub flows: Vec<Flow>,
}

impl Default for FlowFile {
    fn default() -> Self {
        Self { version: FLOW_VERSION, flows: Vec::new() }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedFlows {
    pub file: FlowFile,
    pub read_only: bool,
}

impl FlowFile {
    pub fn load(path: &std::path::Path) -> std::io::Result<LoadedFlows> {
        let text = match crate::read_config(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(LoadedFlows { file: Self::default(), read_only: false });
            }
            Err(e) => return Err(e),
        };
        let value: serde_json::Value = serde_json::from_str(&text).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        let version = value.get("version").and_then(serde_json::Value::as_u64).unwrap_or(1) as u32;
        if version > FLOW_VERSION {
            return Ok(LoadedFlows { file: FlowFile { version, flows: Vec::new() }, read_only: true });
        }
        let file: Self = serde_json::from_value(value).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        Ok(LoadedFlows { file, read_only: false })
    }

    pub fn save(&self, path: &std::path::Path, read_only: bool) -> std::io::Result<()> {
        if read_only || self.version > FLOW_VERSION {
            return Err(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "flow file is read-only (newer schema)"));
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

/// High-level Simple Mode form compiled deterministically to [`Flow`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SimpleSpec {
    pub id: u32,
    pub name: String,
    pub folder: PathBuf,
    pub subfolders: bool,
    pub required_phrases: Vec<String>,
    pub alternatives: Vec<String>,
    pub exclusions: Vec<String>,
    pub extensions: Vec<String>,
    pub kinds: Vec<FileKind>,
    pub site: Option<SiteMatch>,
    pub destination: PathBuf,
}

impl SimpleSpec {
    /// Compiles Simple Mode into `All(required phrases, Any(alternatives), None(exclusions), optional type and site)`.
    /// Empty groups are omitted.
    pub fn compile(&self) -> Flow {
        let mut all = Vec::new();
        for phrase in &self.required_phrases {
            if !phrase.trim().is_empty() {
                all.push(FlowExpr::Leaf(FlowCondition::RequiredPhrase(phrase.clone())));
            }
        }
        let alts: Vec<FlowExpr> = self
            .alternatives
            .iter()
            .filter(|s| !s.trim().is_empty())
            .map(|p| FlowExpr::Leaf(FlowCondition::SegmentPrefix(p.clone())))
            .collect();
        if !alts.is_empty() {
            all.push(FlowExpr::Any(alts));
        }
        let excls: Vec<FlowExpr> = self
            .exclusions
            .iter()
            .filter(|s| !s.trim().is_empty())
            .map(|p| FlowExpr::Leaf(FlowCondition::RequiredPhrase(p.clone())))
            .collect();
        if !excls.is_empty() {
            all.push(FlowExpr::None(excls));
        }
        if !self.extensions.is_empty() {
            all.push(FlowExpr::Leaf(FlowCondition::Legacy(Condition::Extension { list: self.extensions.clone() })));
        }
        if !self.kinds.is_empty() {
            all.push(FlowExpr::Leaf(FlowCondition::Legacy(Condition::Kind { kinds: self.kinds.clone() })));
        }
        if let Some(site) = &self.site {
            all.push(FlowExpr::Leaf(FlowCondition::Site(site.clone())));
        }
        Flow {
            version: FLOW_VERSION,
            id: self.id,
            revision: 1,
            name: self.name.clone(),
            enabled: true,
            folder: self.folder.clone(),
            subfolders: self.subfolders,
            trigger: FlowTrigger::Manual,
            expr: FlowExpr::All(all),
            steps: vec![FlowStep::MoveTo { folder: self.destination.clone() }],
            priority: 0,
            conflict: ConflictPolicy::Numbered,
        }
    }
}

/// Allows returning from Developer Mode to Simple Mode only when re-encoding
/// produces the exact same expression tree and action list.
pub fn try_decompile_simple(flow: &Flow) -> Option<SimpleSpec> {
    let [FlowStep::MoveTo { folder: destination }] = flow.steps.as_slice() else {
        return None;
    };
    let FlowExpr::All(items) = &flow.expr else {
        return None;
    };
    let mut spec = SimpleSpec {
        id: flow.id,
        name: flow.name.clone(),
        folder: flow.folder.clone(),
        subfolders: flow.subfolders,
        required_phrases: Vec::new(),
        alternatives: Vec::new(),
        exclusions: Vec::new(),
        extensions: Vec::new(),
        kinds: Vec::new(),
        site: None,
        destination: destination.clone(),
    };
    for item in items {
        match item {
            FlowExpr::Leaf(FlowCondition::RequiredPhrase(p)) => spec.required_phrases.push(p.clone()),
            FlowExpr::Any(alts) => {
                for alt in alts {
                    let FlowExpr::Leaf(FlowCondition::SegmentPrefix(p)) = alt else { return None };
                    spec.alternatives.push(p.clone());
                }
            }
            FlowExpr::None(excls) => {
                for ex in excls {
                    let FlowExpr::Leaf(FlowCondition::RequiredPhrase(p)) = ex else { return None };
                    spec.exclusions.push(p.clone());
                }
            }
            FlowExpr::Leaf(FlowCondition::Legacy(Condition::Extension { list })) if spec.extensions.is_empty() => {
                spec.extensions = list.clone();
            }
            FlowExpr::Leaf(FlowCondition::Legacy(Condition::Kind { kinds })) if spec.kinds.is_empty() => {
                spec.kinds = kinds.clone();
            }
            FlowExpr::Leaf(FlowCondition::Site(site)) if spec.site.is_none() => {
                spec.site = Some(site.clone());
            }
            _ => return None,
        }
    }
    let recompiled = spec.compile();
    (recompiled.expr == flow.expr && recompiled.steps == flow.steps).then_some(spec)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExprMatch {
    pub matched: bool,
    pub reason: String,
}

/// Evaluates `expr` against a file fact and optional provenance, returning a
/// plain-English explanation. Unknown provenance cannot satisfy a positive
/// `Site` condition.
pub fn eval_expr(expr: &FlowExpr, fact: &FileFact, prov: Option<&Provenance>, now_ms: i64) -> ExprMatch {
    let segments = split_segments(stem_of(&fact.name));
    eval_inner(expr, fact, &segments, prov, now_ms)
}

fn eval_inner(expr: &FlowExpr, fact: &FileFact, segments: &[String], prov: Option<&Provenance>, now_ms: i64) -> ExprMatch {
    match expr {
        FlowExpr::All(items) => {
            let mut matched_reasons = Vec::new();
            for item in items {
                let r = eval_inner(item, fact, segments, prov, now_ms);
                if !r.matched {
                    return r;
                }
                if !r.reason.is_empty() {
                    matched_reasons.push(r.reason);
                }
            }
            ExprMatch { matched: true, reason: matched_reasons.join("; ") }
        }
        FlowExpr::Any(items) => {
            let mut misses = Vec::new();
            for item in items {
                let r = eval_inner(item, fact, segments, prov, now_ms);
                if r.matched {
                    return r;
                }
                misses.push(r.reason);
            }
            ExprMatch { matched: false, reason: format!("No alternative matched ({})", misses.join(", ")) }
        }
        FlowExpr::None(items) => {
            for item in items {
                let r = eval_inner(item, fact, segments, prov, now_ms);
                if r.matched {
                    return ExprMatch { matched: false, reason: format!("Excluded: {}", r.reason) };
                }
            }
            ExprMatch { matched: true, reason: String::new() }
        }
        FlowExpr::Leaf(cond) => match cond {
            FlowCondition::Legacy(c) => {
                let matched = c.matches(fact, now_ms);
                ExprMatch { matched, reason: if matched { "Matched condition".into() } else { "Condition did not match".into() } }
            }
            FlowCondition::RequiredPhrase(phrase) => {
                let matched = matches_required_phrase(segments, phrase);
                ExprMatch {
                    matched,
                    reason: if matched { format!("Found {phrase}") } else { format!("Missing {phrase}") },
                }
            }
            FlowCondition::SegmentPrefix(prefix) => match match_assignment_prefix(segments, prefix) {
                Some(seg) => ExprMatch { matched: true, reason: format!("Match {}", seg.to_ascii_uppercase()) },
                None => ExprMatch { matched: false, reason: format!("No {prefix} assignment segment") },
            },
            FlowCondition::Site(site) => {
                let Some(p) = prov else {
                    return ExprMatch { matched: false, reason: "Unknown download source".into() };
                };
                let host = p.host_url.as_deref().and_then(extract_host).or_else(|| p.referrer_url.as_deref().and_then(extract_host));
                match host {
                    Some(h) if host_matches(&h, site) => ExprMatch { matched: true, reason: format!("From {h}") },
                    Some(h) => ExprMatch { matched: false, reason: format!("Source {h} does not match {}", site.host) },
                    None => ExprMatch { matched: false, reason: "Unknown download source".into() },
                }
            }
        },
    }
}

/// Zero-write preview result for a single file (including made-up filenames).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlowPreview {
    pub filename: String,
    pub matched: bool,
    pub explanation: String,
    pub simulated_dest: Option<PathBuf>,
}

/// Simulates running `flow` against `fact` without reading or writing disk.
pub fn preview_flow(flow: &Flow, fact: &FileFact, prov: Option<&Provenance>, now_ms: i64) -> FlowPreview {
    let eval = eval_expr(&flow.expr, fact, prov, now_ms);
    let simulated_dest = if eval.matched {
        let mut current = fact.path.clone();
        for step in &flow.steps {
            match step {
                FlowStep::MoveTo { folder } | FlowStep::CopyTo { folder } => {
                    let base = if folder.is_absolute() { folder.clone() } else { flow.folder.join(folder) };
                    current = base.join(&fact.name);
                }
                FlowStep::Legacy(Action::MoveTo { folder }) => {
                    let base = if folder.is_absolute() { folder.clone() } else { flow.folder.join(folder) };
                    current = base.join(&fact.name);
                }
                FlowStep::CreateFolder { .. } | FlowStep::Tag { .. } | FlowStep::Legacy(_) => {}
            }
        }
        Some(current)
    } else {
        None
    };
    FlowPreview { filename: fact.name.clone(), matched: eval.matched, explanation: eval.reason, simulated_dest }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn assignment_spec() -> SimpleSpec {
        SimpleSpec {
            id: 10,
            name: "OS Assignments".into(),
            folder: PathBuf::from(r"C:\Users\Ali\Downloads"),
            subfolders: false,
            required_phrases: vec!["FA24-BSE-094".into(), "OS".into()],
            alternatives: vec!["A".into(), "LA".into()],
            exclusions: vec![],
            extensions: vec![],
            kinds: vec![],
            site: None,
            destination: PathBuf::from(r"C:\University\OS\Assignments"),
        }
    }

    #[test]
    fn required_eight_assignment_cases_pass_in_simple_and_decompiled_developer_mode() {
        let spec = assignment_spec();
        let flow = spec.compile();
        // Round-trip Simple -> Developer -> Simple must preserve exact expression and steps.
        let back = try_decompile_simple(&flow).expect("simple spec round-trips");
        assert_eq!(back.compile().expr, flow.expr);
        assert_eq!(back.compile().steps, flow.steps);

        let cases = [
            ("FA24-BSE-094 OS A1.pdf", true, "A1"),
            ("FA24-BSE-094-OS-A5.pdf", true, "A5"),
            ("FA24-BSE-094-OS-LA12.pdf", true, "LA12"),
            ("fa24_bse_094_os_a20.pdf", true, "A20"),
            ("FA24-BSE-094-ML-A1.pdf", false, "Missing OS"),
            ("FA24-BSE-095-OS-A1.pdf", false, "Missing FA24-BSE-094"),
            ("FA24-BSE-094-OS.pdf", false, "No alternative"),
            ("FA24-BSE-094-OS-LAB.pdf", false, "No alternative"),
        ];
        for (name, expected, hint) in cases {
            let fact = FileFact::new(Path::new(r"C:\Users\Ali\Downloads").join(name), 100, 0, 0, FileKind::Document);
            let preview = preview_flow(&flow, &fact, None, 0);
            assert_eq!(preview.matched, expected, "{name}: {:?}", preview);
            assert!(preview.explanation.contains(hint), "{name}: expected '{hint}' in '{}'", preview.explanation);
            if expected {
                assert_eq!(preview.simulated_dest, Some(PathBuf::from(r"C:\University\OS\Assignments").join(name)));
            } else {
                assert_eq!(preview.simulated_dest, None);
            }
        }
    }

    #[test]
    fn site_provenance_enforces_dot_boundaries_and_rejects_unknown_source() {
        let mut spec = assignment_spec();
        spec.site = Some(SiteMatch { host: "canvas.edu".into(), include_subdomains: true });
        let flow = spec.compile();
        let fact = FileFact::new(PathBuf::from(r"C:\Users\Ali\Downloads\FA24-BSE-094-OS-A1.pdf"), 100, 0, 0, FileKind::Document);

        assert!(!preview_flow(&flow, &fact, None, 0).matched, "unknown provenance must not match");
        let spoofed = parse_zone_identifier("[ZoneTransfer]\r\nZoneId=3\r\nHostUrl=https://evil-canvas.edu/file.pdf\r\n");
        assert!(!preview_flow(&flow, &fact, Some(&spoofed), 0).matched, "suffix spoof must not match");
        let valid = parse_zone_identifier("[ZoneTransfer]\r\nZoneId=3\r\nHostUrl=https://files.canvas.edu/file.pdf\r\nReferrerUrl=https://other.example/\r\n");
        assert!(preview_flow(&flow, &fact, Some(&valid), 0).matched);
        assert_eq!(valid.referrer_url.as_deref(), Some("https://other.example/"));
    }

    #[test]
    fn developer_only_expression_refuses_return_to_simple_mode() {
        let mut flow = assignment_spec().compile();
        flow.steps.push(FlowStep::Tag { label: "Submitted".into() });
        assert!(try_decompile_simple(&flow).is_none());
    }

    #[test]
    fn flow_validation_rejects_loops_and_deep_nesting_and_store_keeps_backup() {
        let mut loop_flow = assignment_spec().compile();
        loop_flow.steps = vec![FlowStep::MoveTo { folder: loop_flow.folder.clone() }];
        assert!(loop_flow.validate().is_err());

        let mut deep = FlowExpr::Leaf(FlowCondition::RequiredPhrase("x".into()));
        for _ in 0..=MAX_EXPR_DEPTH {
            deep = FlowExpr::All(vec![deep]);
        }
        let mut deep_flow = assignment_spec().compile();
        deep_flow.expr = deep;
        assert!(deep_flow.validate().is_err());

        let dir = std::env::temp_dir().join(format!("rf-flow-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("flows.json");
        let file = FlowFile { version: FLOW_VERSION, flows: vec![assignment_spec().compile()] };
        file.save(&path, false).unwrap();
        file.save(&path, false).unwrap();
        assert!(dir.join("flows.json.bak").exists());
        std::fs::write(&path, r#"{"version": 99, "flows": []}"#).unwrap();
        let loaded = FlowFile::load(&path).unwrap();
        assert!(loaded.read_only);
        assert!(file.save(&path, loaded.read_only).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
