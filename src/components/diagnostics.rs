use crate::components::aggregator::rules::{SUB_HUB_DEFINITIONS, VALID_HUBS};
use crate::components::gitcache;
use crate::components::manifest::RepoManifest;
use crate::components::pinlock::{PinLock, PIN_LOCK_FILE_NAME};
use crate::components::CommandResult;
use crate::error::SkillManageError;
use crate::utils::paths::skills_bank_cache_dir;
use crossterm::style::{Color, Stylize};
use minijinja::{context, Environment};
use rayon::prelude::*;
use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use walkdir::WalkDir;

#[derive(Debug, Clone, Serialize)]
pub struct DiagnosticIssue {
    pub description: String,
    pub location: Option<String>,
    pub current: Option<String>,
    pub should_be: Option<String>,
    pub why: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "SCREAMING_SNAKE_CASE")]
pub enum DiagnosticStatus {
    Pass {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
    },
    Warn {
        issues: Vec<DiagnosticIssue>,
        fix: String,
    },
    Fail {
        issues: Vec<DiagnosticIssue>,
        fix: String,
    },
}

pub trait Check: Sync + Send {
    fn name(&self) -> &str;
    fn run(&self) -> DiagnosticStatus;
}

fn generated_root() -> &'static Path {
    Path::new("skills-aggregated")
}

/// Fallback sub-hub the native pipeline emits per hub when
/// `SKILL_MANAGE_MIN_SKILLS_PER_SUBHUB > 1` regroups under-populated
/// sub-hubs (see `native_pipeline::regroup_small_subhubs`). It is not in
/// the canonical registry in `rules.rs`, but it is legitimate generated
/// output, so validation accepts it for any registered hub.
const GENERAL_FALLBACK_SUBHUB: &str = "general";

fn routing_files(root: &Path) -> Result<Vec<PathBuf>, String> {
    if !root.is_dir() {
        return Err(format!("generated output directory is missing: {}", root.display()));
    }
    let mut files = Vec::new();
    for entry in WalkDir::new(root) {
        let entry = entry.map_err(|error| format!("failed to scan {}: {error}", root.display()))?;
        if entry.file_type().is_file() && entry.file_name() == "routing.csv" {
            files.push(entry.path().to_path_buf());
        }
    }
    files.sort();
    Ok(files)
}

fn validate_routing_csv(path: &Path) -> Result<usize, String> {
    let mut reader = csv::Reader::from_path(path)
        .map_err(|error| format!("cannot open CSV: {error}"))?;
    let headers = reader.headers()
        .map_err(|error| format!("cannot read CSV header: {error}"))?;
    let expected = ["skill_id", "description", "src_path", "src_url", "commit"];
    let actual_headers = headers.iter().collect::<Vec<_>>();
    if actual_headers.len() != expected.len()
        || expected.iter().enumerate().any(|(index, expected)| actual_headers[index] != *expected)
    {
        return Err(format!(
            "expected headers {:?}, found {:?}",
            expected,
            actual_headers
        ));
    }

    let mut rows = 0usize;
    let mut seen_skill_ids = std::collections::HashSet::new();
    for record in reader.records() {
        let record = record.map_err(|error| format!("invalid CSV record: {error}"))?;
        let skill_id = record.get(0).unwrap_or_default().trim();
        if skill_id.is_empty() {
            return Err(format!("row {} has an empty skill_id", rows + 2));
        }
        if record.get(1).unwrap_or_default().trim().is_empty() {
            return Err(format!("row {} has an empty description", rows + 2));
        }
        if !seen_skill_ids.insert(skill_id.to_string()) {
            return Err(format!(
                "row {} has a duplicate skill_id: {skill_id}",
                rows + 2
            ));
        }
        if record.get(2).unwrap_or_default().trim().is_empty() {
            return Err(format!("row {} has an empty src_path", rows + 2));
        }
        rows += 1;
    }
    Ok(rows)
}

/// Extract link targets ending in `suffix` (e.g. "/SKILL.md" or "/routing.csv")
/// from Markdown table rows, returning the path without the suffix.
fn table_link_targets(content: &str, suffix: &str) -> Vec<String> {
    let mut targets = Vec::new();
    for line in content.lines() {
        let trimmed = line.trim_start();
        if !trimmed.starts_with('|') {
            continue;
        }
        for token in trimmed.split(|ch: char| ch == '|' || ch.is_whitespace()) {
            let token = token.trim_matches(|ch: char| {
                matches!(ch, '[' | ']' | '(' | ')' | '`' | '<' | '>' | ',')
            });
            if let Some(target) = token.strip_suffix(suffix) {
                if !target.is_empty() {
                    targets.push(target.to_string());
                }
            }
        }
    }
    targets
}

fn validate_master_router(root: &Path) -> Result<(), String> {
    let path = root.join("AGENTS.md");
    let content = fs::read_to_string(&path)
        .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    for required in [
        "# Skills Bank Master Router",
        "## Skill Hubs",
        "## How To Use",
        "## Anti-Hallucination Guardrails",
    ] {
        if !content.contains(required) {
            return Err(format!("{} is missing required section: {required}", path.display()));
        }
    }

    let mut hubs = Vec::new();
    let entries = fs::read_dir(root)
        .map_err(|error| format!("cannot read {}: {error}", root.display()))?;
    for entry in entries {
        let entry = entry.map_err(|error| format!("cannot read hub entry: {error}"))?;
        if !entry.file_type().map_err(|error| error.to_string())?.is_dir() {
            continue;
        }
        let hub = entry.file_name().to_string_lossy().to_string();
        if hub.starts_with('.') {
            continue;
        }
        if !VALID_HUBS.contains(&hub.as_str()) {
            return Err(format!("generated output contains unknown hub directory: {hub}"));
        }
        let hub_router_path = entry.path().join("SKILL.md");
        if !hub_router_path.is_file() {
            return Err(format!("hub router is missing: {hub}/SKILL.md"));
        }
        let hub_router = fs::read_to_string(&hub_router_path)
            .map_err(|error| format!("cannot read {}: {error}", hub_router_path.display()))?;
        for required in [format!("# {hub} Hub"), "## Sub-Hubs".to_string(), "## How To Use".to_string()] {
            if !hub_router.contains(&required) {
                return Err(format!("{} is missing required section: {required}", hub_router_path.display()));
            }
        }

        let mut linked_subhubs = 0usize;
        let mut generated_subhubs = std::collections::HashSet::new();
        for sub_entry in fs::read_dir(entry.path())
            .map_err(|error| format!("cannot read generated hub {hub}: {error}"))? {
            let sub_entry = sub_entry.map_err(|error| format!("cannot read sub-hub entry: {error}"))?;
            if !sub_entry.file_type().map_err(|error| error.to_string())?.is_dir() {
                continue;
            }
            let subhub = sub_entry.file_name().to_string_lossy().to_string();
            if subhub.starts_with('.') || sub_entry.path().join("SKILL.md").is_file() {
                continue;
            }
            if !sub_entry.path().join("routing.csv").is_file() {
                continue;
            }
            let expected_subhub_row = format!("| {subhub} |");
            if !hub_router.lines().any(|line| line.trim_start().starts_with(&expected_subhub_row)
                && line.contains(&format!("{subhub}/routing.csv"))) {
                return Err(format!("hub router {hub}/SKILL.md does not link generated sub-hub: {subhub}"));
            }
            generated_subhubs.insert(subhub);
            linked_subhubs += 1;
        }
        if linked_subhubs == 0 {
            return Err(format!("hub router {hub}/SKILL.md does not link any generated sub-hubs"));
        }
        let mut phantom_subhubs: Vec<String> = table_link_targets(&hub_router, "/routing.csv")
            .into_iter()
            .map(|target| {
                target
                    .rsplit('/')
                    .next()
                    .unwrap_or(&target)
                    .to_string()
            })
            .filter(|subhub| !generated_subhubs.contains(subhub))
            .collect::<std::collections::HashSet<_>>()
            .into_iter()
            .collect();
        if !phantom_subhubs.is_empty() {
            phantom_subhubs.sort();
            return Err(format!(
                "hub router {hub}/SKILL.md links unknown sub-hub: {}",
                phantom_subhubs[0]
            ));
        }

        let expected_row = format!("| {hub} |");
        if !content.lines().any(|line| line.trim_start().starts_with(&expected_row)
            && line.contains(&format!("{hub}/SKILL.md"))) {
            return Err(format!("master router does not link generated hub: {hub}"));
        }
        hubs.push(hub);
    }
    if hubs.is_empty() {
        return Err("no generated hub directories were found".to_string());
    }
    let generated_hubs: std::collections::HashSet<&str> =
        hubs.iter().map(String::as_str).collect();
    let mut phantom_hubs: Vec<String> = table_link_targets(&content, "/SKILL.md")
        .into_iter()
        .filter(|hub| !hub.contains('/') && !generated_hubs.contains(hub.as_str()))
        .collect::<std::collections::HashSet<_>>()
        .into_iter()
        .collect();
    if !phantom_hubs.is_empty() {
        phantom_hubs.sort();
        return Err(format!(
            "master router links unknown hub: {}",
            phantom_hubs[0]
        ));
    }
    Ok(())
}

fn validate_routing_coverage(root: &Path) -> Result<usize, String> {
    if !root.is_dir() {
        return Err(format!("generated output directory is missing: {}", root.display()));
    }
    let mut hub_count = 0usize;
    let mut subhub_count = 0usize;
    let entries = fs::read_dir(root)
        .map_err(|error| format!("cannot read {}: {error}", root.display()))?;

    for entry in entries {
        let entry = entry.map_err(|error| format!("cannot read hub entry: {error}"))?;
        if !entry.file_type().map_err(|error| error.to_string())?.is_dir() {
            continue;
        }
        let hub = entry.file_name().to_string_lossy().to_string();
        if hub.starts_with('.') {
            continue;
        }
        let definition = SUB_HUB_DEFINITIONS.get(hub.as_str())
            .ok_or_else(|| format!("unknown generated hub: {hub}"))?;
        hub_count += 1;

        for sub_entry in fs::read_dir(entry.path())
            .map_err(|error| format!("cannot read hub {hub}: {error}"))? {
            let sub_entry = sub_entry.map_err(|error| format!("cannot read sub-hub entry: {error}"))?;
            if !sub_entry.file_type().map_err(|error| error.to_string())?.is_dir() {
                continue;
            }
            let subhub = sub_entry.file_name().to_string_lossy().to_string();
            if subhub.starts_with('.') {
                continue;
            }
            // Generated skill links can appear as directories on some filesystems.
            if sub_entry.path().join("SKILL.md").is_file() {
                continue;
            }
            if subhub != GENERAL_FALLBACK_SUBHUB
                && !definition.sub_hubs.contains_key(subhub.as_str())
            {
                return Err(format!("unknown generated sub-hub: {hub}/{subhub}"));
            }
            if !sub_entry.path().join("routing.csv").is_file() {
                return Err(format!("routing.csv is missing: {hub}/{subhub}/routing.csv"));
            }
            subhub_count += 1;
        }
    }

    if hub_count == 0 || subhub_count == 0 {
        return Err("generated output contains no hub/sub-hub routing directories".to_string());
    }
    Ok(subhub_count)
}

fn validate_subhub_index(root: &Path) -> Result<(), String> {
    let index_path = root.join("subhub-index.json");
    let content = fs::read_to_string(&index_path)
        .map_err(|error| format!("cannot read {}: {error}", index_path.display()))?;
    let value: serde_json::Value = serde_json::from_str(&content)
        .map_err(|error| format!("invalid JSON in {}: {error}", index_path.display()))?;
    let entries = value.get("subhubs").and_then(serde_json::Value::as_array)
        .ok_or_else(|| "subhub-index.json must contain a subhubs array".to_string())?;
    if entries.is_empty() {
        return Err("subhub-index.json contains no sub-hub entries".to_string());
    }

    let mut indexed = std::collections::HashSet::new();
    for entry in entries {
        let hub = entry.get("hub").and_then(serde_json::Value::as_str)
            .ok_or_else(|| "subhub-index entry is missing hub".to_string())?;
        let subhub = entry.get("sub_hub").and_then(serde_json::Value::as_str)
            .ok_or_else(|| "subhub-index entry is missing sub_hub".to_string())?;
        let path = entry.get("path").and_then(serde_json::Value::as_str)
            .ok_or_else(|| format!("subhub-index entry {hub}/{subhub} is missing path"))?;
        let count = entry.get("skills_count").and_then(serde_json::Value::as_u64)
            .ok_or_else(|| format!("subhub-index entry {hub}/{subhub} has invalid skills_count"))?;

        let definition = SUB_HUB_DEFINITIONS.get(hub)
            .ok_or_else(|| format!("subhub-index contains unknown hub: {hub}"))?;
        if subhub != GENERAL_FALLBACK_SUBHUB && !definition.sub_hubs.contains_key(subhub) {
            return Err(format!("subhub-index contains unknown sub-hub: {hub}/{subhub}"));
        }
        let expected_path = format!("{hub}/{subhub}");
        if path != expected_path {
            return Err(format!("subhub-index path mismatch for {hub}/{subhub}: {path}"));
        }
        if !indexed.insert(expected_path.clone()) {
            return Err(format!("duplicate subhub-index entry: {expected_path}"));
        }

        let routing_path = root.join(&expected_path).join("routing.csv");
        let actual_count = validate_routing_csv(&routing_path)
            .map_err(|error| format!("{expected_path}/routing.csv: {error}"))?;
        if count as usize != actual_count {
            return Err(format!(
                "skill count mismatch for {expected_path}: index says {count}, routing.csv has {actual_count}"
            ));
        }
    }

    let actual_files = routing_files(root)?.into_iter().collect::<std::collections::HashSet<_>>();
    let indexed_files = indexed.into_iter()
        .map(|path| root.join(path).join("routing.csv"))
        .collect::<std::collections::HashSet<_>>();
    if actual_files != indexed_files {
        let mut differing: Vec<String> = actual_files
            .symmetric_difference(&indexed_files)
            .map(|path| {
                path.strip_prefix(root)
                    .unwrap_or(path)
                    .display()
                    .to_string()
            })
            .collect();
        differing.sort();
        let shown = differing.iter().take(8).cloned().collect::<Vec<_>>().join(", ");
        let extra = if differing.len() > 8 {
            format!(" (and {} more)", differing.len() - 8)
        } else {
            String::new()
        };
        return Err(format!(
            "subhub-index.json does not match the generated routing.csv directory set: {shown}{extra}"
        ));
    }
    Ok(())
}


// 1. Manifest Exists Check
struct ManifestExistsCheck;
impl Check for ManifestExistsCheck {
    fn name(&self) -> &str {
        "Manifest File (config.json)"
    }
    fn run(&self) -> DiagnosticStatus {
        let path = Path::new("config.json");
        if path.exists() {
            match RepoManifest::load(path) {
                Ok(_) => DiagnosticStatus::Pass { note: None },
                Err(e) => DiagnosticStatus::Fail {
                    issues: vec![DiagnosticIssue {
                        description: format!("Found but unparseable: {}", e),
                        location: Some("config.json".to_string()),
                        current: None,
                        should_be: None,
                        why: "Manifest must be valid JSON following the RepoManifest schema"
                            .to_string(),
                    }],
                    fix: "Check for JSON syntax errors or unknown fields inconfig.json".to_string(),
                },
            }
        } else {
            DiagnosticStatus::Fail {
                issues: vec![DiagnosticIssue {
                    description: "config.json not found".to_string(),
                    location: None,
                    current: None,
                    should_be: Some("config.json in root".to_string()),
                    why: "The manifest file defines which skill repositories to manage".to_string(),
                }],
                fix: "Create aconfig.json manifest in the root".to_string(),
            }
        }
    }
}

fn pinned_sha_verifiable(clone_dir: &Path, sha: &str) -> bool {
    let sha = sha.trim();
    if sha.is_empty() {
        return false;
    }
    Command::new("git")
        .arg("-C")
        .arg(clone_dir)
        .arg("rev-parse")
        .arg("--verify")
        .arg(format!("{}^{{commit}}", sha))
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

const FETCH_FIX: &str = "Run 'skills-bank fetch'";

fn repository_cache_status(project_root: &Path, cache_dir: &Path) -> DiagnosticStatus {
    let lock_path = project_root.join(PIN_LOCK_FILE_NAME);
    if lock_path.exists() {
        let lock = match PinLock::load(project_root) {
            Ok(lock) => lock,
            Err(error) => {
                return DiagnosticStatus::Fail {
                    issues: vec![DiagnosticIssue {
                        description: format!("Failed to read pin lock {}: {error}", lock_path.display()),
                        location: Some(lock_path.display().to_string()),
                        current: None,
                        should_be: Some("A readable pin lock listing pinned repositories".to_string()),
                        why: "Pinned repositories cannot be verified against the cache without a readable pin lock".to_string(),
                    }],
                    fix: FETCH_FIX.to_string(),
                };
            }
        };
        // Cross-check config ⊆ lock: an empty/partial lock while config
        // lists repositories (e.g. an all-failed first fetch) must FAIL
        // listing the unpinned names, not pass as "no remote repos".
        // When config.json cannot be loaded there is no configured set to
        // cross-check against (the manifest check reports that separately),
        // so fall back to the lock-only verification below.
        let configured_names: Vec<String> =
            match RepoManifest::load(&project_root.join("config.json")) {
                Ok(manifest) => manifest
                    .repositories
                    .iter()
                    .map(|repo| repo.name.clone())
                    .collect(),
                Err(_) => Vec::new(),
            };
        let missing_from_lock: Vec<String> = configured_names
            .iter()
            .filter(|name| !lock.repos.contains_key(name.as_str()))
            .cloned()
            .collect();
        if !missing_from_lock.is_empty() {
            return DiagnosticStatus::Fail {
                issues: vec![DiagnosticIssue {
                    description: format!(
                        "{} configured repositories are missing from the pin lock: {}",
                        missing_from_lock.len(),
                        missing_from_lock.join(", ")
                    ),
                    location: Some(lock_path.display().to_string()),
                    current: Some(format!(
                        "Missing from pin lock: {}",
                        missing_from_lock.join(", ")
                    )),
                    should_be: Some(
                        "Every configured repository has a pin in the pin lock"
                            .to_string(),
                    ),
                    why: "Aggregate enumerates only configured repositories that are pinned; an unpinned configured repo is silently skipped otherwise"
                        .to_string(),
                }],
                fix: FETCH_FIX.to_string(),
            };
        }
        if lock.repos.is_empty() {
            return DiagnosticStatus::Pass {
                note: Some("no remote repos configured".to_string()),
            };
        }
        let missing: Vec<String> = lock
            .repos
            .values()
            .filter(|pinned| {
                let clone_dir = gitcache::index_clone_dir(cache_dir, &pinned.name);
                !clone_dir.join(".git").exists()
                    || !pinned_sha_verifiable(&clone_dir, &pinned.sha)
            })
            .map(|pinned| pinned.name.clone())
            .collect();
        if missing.is_empty() {
            DiagnosticStatus::Pass { note: None }
        } else {
            DiagnosticStatus::Fail {
                issues: vec![DiagnosticIssue {
                    description: format!(
                        "{} pinned repositories are missing from the cache: {}",
                        missing.len(),
                        missing.join(", ")
                    ),
                    location: Some(cache_dir.join("repos").display().to_string()),
                    current: Some(format!("Missing: {}", missing.join(", "))),
                    should_be: Some("Every pinned repository has a cache index clone with the pinned sha".to_string()),
                    why: "Aggregate reads skills from the shared cache index clones at the pinned shas".to_string(),
                }],
                fix: FETCH_FIX.to_string(),
            }
        }
    } else {
        match RepoManifest::load(&project_root.join("config.json")) {
            Ok(manifest) if manifest.repositories.is_empty() => DiagnosticStatus::Pass {
                note: Some("no remote repos configured".to_string()),
            },
            Ok(manifest) => {
                let names: Vec<String> = manifest
                    .repositories
                    .iter()
                    .map(|repo| repo.name.clone())
                    .collect();
                DiagnosticStatus::Fail {
                    issues: vec![DiagnosticIssue {
                        description: format!(
                            "No pin lock found at {}; configured repositories have no pinned cache clones: {}",
                            lock_path.display(),
                            names.join(", ")
                        ),
                        location: Some(lock_path.display().to_string()),
                        current: Some(format!("Missing pin lock for repositories: {}", names.join(", "))),
                        should_be: Some("A pin lock with cache index clones for every configured repository".to_string()),
                        why: "Aggregate reads skills from the shared cache index clones at the pinned shas".to_string(),
                    }],
                    fix: FETCH_FIX.to_string(),
                }
            }
            Err(error) => DiagnosticStatus::Fail {
                issues: vec![DiagnosticIssue {
                    description: format!(
                        "No pin lock found at {} and configured repositories cannot be determined: {error}",
                        lock_path.display()
                    ),
                    location: Some(lock_path.display().to_string()),
                    current: None,
                    should_be: Some("A pin lock with cache index clones for every configured repository".to_string()),
                    why: "Aggregate reads skills from the shared cache index clones at the pinned shas".to_string(),
                }],
                fix: FETCH_FIX.to_string(),
            },
        }
    }
}

// 2. Repository Cache Check
struct RepositoryCacheCheck;
impl Check for RepositoryCacheCheck {
    fn name(&self) -> &str {
        "Repository Cache"
    }
    fn run(&self) -> DiagnosticStatus {
        repository_cache_status(Path::new("."), &skills_bank_cache_dir())
    }
}

fn legacy_lib_status(project_root: &Path) -> DiagnosticStatus {
    if project_root.join("lib").is_dir() {
        DiagnosticStatus::Pass {
            note: Some(
                "lib/ is no longer used; delete it to reclaim space (aggregate now reads from the cache)"
                    .to_string(),
            ),
        }
    } else {
        DiagnosticStatus::Pass {
            note: Some("not present".to_string()),
        }
    }
}

// 2b. Legacy lib/ Directory Check (informational PASS; must not lower health)
struct LegacyLibCheck;
impl Check for LegacyLibCheck {
    fn name(&self) -> &str {
        "Legacy lib/ directory"
    }
    fn run(&self) -> DiagnosticStatus {
        legacy_lib_status(Path::new("."))
    }
}

// 3. Validate the routing.csv files emitted by the native aggregation pipeline.
struct CsvSchemaCheck;
impl Check for CsvSchemaCheck {
    fn name(&self) -> &str {
        "Generated routing.csv Schema"
    }

    fn run(&self) -> DiagnosticStatus {
        let root = generated_root();
        let files = match routing_files(root) {
            Ok(files) => files,
            Err(error) => {
                return DiagnosticStatus::Fail {
                    issues: vec![DiagnosticIssue {
                        description: error,
                        location: Some(root.display().to_string()),
                        current: None,
                        should_be: Some("Readable generated output tree".to_string()),
                        why: "Routing validation must not silently skip inaccessible output paths".to_string(),
                    }],
                    fix: "Check output directory permissions and rerun aggregate".to_string(),
                };
            }
        };
        if files.is_empty() {
            return DiagnosticStatus::Fail {
                issues: vec![DiagnosticIssue {
                    description: "No generated routing.csv files found".to_string(),
                    location: Some(root.display().to_string()),
                    current: None,
                    should_be: Some("At least one generated sub-hub routing.csv".to_string()),
                    why: "The native pipeline publishes per-sub-hub routing.csv files as its routing source of truth".to_string(),
                }],
                fix: "Run 'aggregate' and verify skills-aggregated output".to_string(),
            };
        }

        let mut issues = Vec::new();
        for path in files {
            if let Err(error) = validate_routing_csv(&path) {
                issues.push(DiagnosticIssue {
                    description: error,
                    location: Some(path.display().to_string()),
                    current: None,
                    should_be: Some("skill_id,description,src_path,src_url,commit".to_string()),
                    why: "Consumers require the generated routing schema and resolvable source identifiers".to_string(),
                });
                if issues.len() == 10 {
                    break;
                }
            }
        }

        if issues.is_empty() {
            DiagnosticStatus::Pass { note: None }
        } else {
            DiagnosticStatus::Fail {
                issues,
                fix: "Regenerate the output and repair malformed routing.csv files".to_string(),
            }
        }
    }
}

// 4. Repo Integrity Check: every configured repository has a cache index clone.
struct RepoIntegrityCheck;
impl Check for RepoIntegrityCheck {
    fn name(&self) -> &str {
        "Repository Integrity"
    }
    fn run(&self) -> DiagnosticStatus {
        let path = Path::new("config.json");
        let manifest = match RepoManifest::load(path) {
            Ok(m) => m,
            Err(_) => {
                return DiagnosticStatus::Fail {
                    issues: vec![DiagnosticIssue {
                        description: "Skipped due to manifest error".to_string(),
                        location: None,
                        current: None,
                        should_be: None,
                        why: "Integrity check requires a validconfig.json".to_string(),
                    }],
                    fix: "Fixconfig.json first".to_string(),
                }
            }
        };

        let cache_dir = skills_bank_cache_dir();
        let missing: Vec<String> = manifest
            .repositories
            .par_iter()
            .filter(|repo| {
                !gitcache::index_clone_dir(&cache_dir, &repo.name)
                    .join(".git")
                    .exists()
            })
            .map(|repo| repo.name.clone())
            .collect();

        if missing.is_empty() {
            DiagnosticStatus::Pass { note: None }
        } else {
            DiagnosticStatus::Fail {
                issues: vec![DiagnosticIssue {
                    description: format!("{} missing repositories", missing.len()),
                    location: Some(cache_dir.join("repos").display().to_string()),
                    current: Some(format!("Missing: {}", missing.join(", "))),
                    should_be: Some("All repos from manifest present in the cache (repos/<name>)".to_string()),
                    why: "Skills must be locally cached before they can be synchronized or routed"
                        .to_string(),
                }],
                fix: FETCH_FIX.to_string(),
            }
        }
    }
}

// 5. Validate the generated master router, never the repository's source AGENTS.md.
struct MasterRouterCheck;
impl Check for MasterRouterCheck {
    fn name(&self) -> &str {
        "Generated Skills Bank Master Router"
    }

    fn run(&self) -> DiagnosticStatus {
        match validate_master_router(generated_root()) {
            Ok(()) => DiagnosticStatus::Pass { note: None },
            Err(error) => DiagnosticStatus::Fail {
                issues: vec![DiagnosticIssue {
                    description: error,
                    location: Some(generated_root().join("AGENTS.md").display().to_string()),
                    current: None,
                    should_be: Some("A readable generated router linking every generated hub".to_string()),
                    why: "The generated AGENTS.md is the canonical discovery entrypoint for the generated skill tree".to_string(),
                }],
                fix: "Run 'aggregate' and verify skills-aggregated/AGENTS.md and each hub router".to_string(),
            },
        }
    }
}

// 6. Validate generated hubs/sub-hubs against the canonical registry.
struct V11SubHubRoutingCheck;
impl Check for V11SubHubRoutingCheck {
    fn name(&self) -> &str {
        "V11 Generated Hub/Sub-hub Registry Consistency"
    }

    fn run(&self) -> DiagnosticStatus {
        match validate_routing_coverage(generated_root()) {
            Ok(count) => {
                let _ = count;
                DiagnosticStatus::Pass { note: None }
            }
            Err(error) => DiagnosticStatus::Fail {
                issues: vec![DiagnosticIssue {
                    description: error,
                    location: Some(generated_root().display().to_string()),
                    current: None,
                    should_be: Some("Every generated hub/sub-hub must exist in the canonical registry and contain routing.csv".to_string()),
                    why: "Unknown or missing routing directories make generated routing inconsistent with the registry".to_string(),
                }],
                fix: "Regenerate output and correct hub/sub-hub registration or routing files".to_string(),
            },
        }
    }
}

/// Validate `src_path` values in the given routing files.
///
/// Remote rows (non-empty `commit`) must have a `materialized/` cache-relative
/// `src_path`, and a non-empty `src_url` must contain `/<commit>/`; a remote
/// row whose materialized file is not yet under `cache_dir` is counted as
/// unmaterialized rather than broken. Local rows (empty `commit`) keep
/// repo-root-relative resolution under `base`. Returns
/// `(total_paths, unmaterialized)` on success.
fn validate_routing_src_paths(
    files: &[PathBuf],
    base: &Path,
    cache_dir: &Path,
) -> Result<(usize, usize), String> {
    #[derive(serde::Deserialize)]
    struct RoutingPathRow {
        skill_id: String,
        src_path: String,
        #[serde(default)]
        src_url: String,
        #[serde(default)]
        commit: String,
    }

    let mut total_paths = 0usize;
    let mut unmaterialized = 0usize;
    let mut broken = Vec::new();
    for file in files {
        let mut reader = match csv::Reader::from_path(file) {
            Ok(reader) => reader,
            Err(error) => {
                broken.push(format!("{}: unreadable CSV ({error})", file.display()));
                continue;
            }
        };
        let headers: Vec<String> = match reader.headers() {
            Ok(headers) => headers.iter().map(|header| header.to_string()).collect(),
            Err(error) => {
                broken.push(format!("{}: unreadable CSV header ({error})", file.display()));
                continue;
            }
        };
        if !headers.iter().any(|header| header.trim() == "commit") {
            return Err(
                "routing.csv uses old schema; re-run fetch && aggregate && sync".to_string(),
            );
        }
        for row in reader.deserialize::<RoutingPathRow>() {
            let row = match row {
                Ok(row) => row,
                Err(error) => {
                    broken.push(format!("{}: invalid row ({error})", file.display()));
                    continue;
                }
            };
            total_paths += 1;
            let source = row.src_path.trim();
            if source.is_empty() {
                broken.push(format!("{}: empty src_path for {}", file.display(), row.skill_id));
                continue;
            }
            let normalized = source.replace('\\', "/");
            let commit = row.commit.trim();
            let src_url = row.src_url.trim();
            let is_remote = !commit.is_empty() || normalized.starts_with("materialized/");
            if is_remote {
                if !commit.is_empty()
                    && !src_url.is_empty()
                    && !src_url.contains(&format!("/{commit}/"))
                {
                    broken.push(format!(
                        "{} -> {}: src_url for {} does not contain /{commit}/",
                        file.display(),
                        src_url,
                        row.skill_id
                    ));
                    continue;
                }
                if !normalized.starts_with("materialized/") {
                    broken.push(format!(
                        "{} -> {}: remote row for {} must have a materialized/ src_path",
                        file.display(),
                        source,
                        row.skill_id
                    ));
                    continue;
                }
                if !cache_dir.join(&normalized).is_file() {
                    unmaterialized += 1;
                }
            } else if !base.join(source).is_file() {
                broken.push(format!("{} -> {}", row.skill_id, source));
            }
        }
    }

    if total_paths == 0 {
        broken.push("routing files contain no source-path rows".to_string());
    }
    if broken.is_empty() {
        Ok((total_paths, unmaterialized))
    } else {
        let shown = broken.iter().take(8).cloned().collect::<Vec<_>>().join(", ");
        let extra = if broken.len() > 8 {
            format!(" (and {} more)", broken.len() - 8)
        } else {
            String::new()
        };
        Err(format!(
            "{} routing source-path problems: {shown}{extra}",
            broken.len()
        ))
    }
}

// 7. Validate that every generated routing source path is present and resolves.
struct V12RoutingSrcPathCheck;
impl Check for V12RoutingSrcPathCheck {
    fn name(&self) -> &str {
        "V12 routing.csv src_path Resolution"
    }

    fn run(&self) -> DiagnosticStatus {
        let root = generated_root();
        let files = match routing_files(root) {
            Ok(files) => files,
            Err(error) => {
                return DiagnosticStatus::Fail {
                    issues: vec![DiagnosticIssue {
                        description: error,
                        location: Some(root.display().to_string()),
                        current: None,
                        should_be: Some("Readable generated output tree".to_string()),
                        why: "Source-path validation must not silently skip inaccessible output paths".to_string(),
                    }],
                    fix: "Check output directory permissions and rerun aggregate".to_string(),
                };
            }
        };
        if files.is_empty() {
            return DiagnosticStatus::Fail {
                issues: vec![DiagnosticIssue {
                    description: "No routing.csv files available for src_path validation".to_string(),
                    location: Some(root.display().to_string()),
                    current: Some("0 routing files".to_string()),
                    should_be: Some("At least one routing.csv with source paths".to_string()),
                    why: "A zero-row validation must not be reported as a successful path check".to_string(),
                }],
                fix: "Run 'aggregate' and verify generated routing files".to_string(),
            };
        }

        match validate_routing_src_paths(&files, Path::new("."), &skills_bank_cache_dir()) {
            Ok((_total, unmaterialized)) => DiagnosticStatus::Pass {
                note: if unmaterialized > 0 {
                    Some(format!(
                        "{unmaterialized} unmaterialized routing row(s) (materialized on demand via 'skills-bank materialize')"
                    ))
                } else {
                    None
                },
            },
            Err(error) => DiagnosticStatus::Fail {
                issues: vec![DiagnosticIssue {
                    description: error.clone(),
                    location: Some(root.display().to_string()),
                    current: Some(error),
                    should_be: Some("All src_path entries resolve to existing files".to_string()),
                    why: "Broken source paths cause routing to fail when an agent attempts to load a skill".to_string(),
                }],
                fix: "Rebuild routing.csv and verify every src_path points to an existing source file".to_string(),
            },
        }
    }
}

// 8. Validate the generated subhub index against routing files and canonical definitions.
struct ClassificationIntegrityCheck;
impl Check for ClassificationIntegrityCheck {
    fn name(&self) -> &str {
        "Generated Classification Index Integrity"
    }

    fn run(&self) -> DiagnosticStatus {
        match validate_subhub_index(generated_root()) {
            Ok(()) => DiagnosticStatus::Pass { note: None },
            Err(error) => DiagnosticStatus::Fail {
                issues: vec![DiagnosticIssue {
                    description: error,
                    location: Some(generated_root().join("subhub-index.json").display().to_string()),
                    current: None,
                    should_be: Some("subhub-index entries, canonical assignments, routing paths, and skill counts agree".to_string()),
                    why: "The generated index is consumed as the directory and classification inventory".to_string(),
                }],
                fix: "Regenerate output and repair subhub-index.json or its routing.csv artifacts".to_string(),
            },
        }
    }
}

pub struct Diagnostics;

impl Diagnostics {
    pub fn new() -> Self {
        Self
    }

    pub fn run_all(&self) -> Result<CommandResult, SkillManageError> {
        let checks: Vec<Box<dyn Check>> = vec![
            Box::new(ManifestExistsCheck),
            Box::new(RepositoryCacheCheck),
            Box::new(LegacyLibCheck),
            Box::new(CsvSchemaCheck),
            Box::new(MasterRouterCheck),
            Box::new(V11SubHubRoutingCheck),
            Box::new(V12RoutingSrcPathCheck),
            Box::new(RepoIntegrityCheck),
            Box::new(ClassificationIntegrityCheck),
        ];

        let results: Vec<(String, DiagnosticStatus)> = checks
            .par_iter()
            .map(|check| (check.name().to_string(), check.run()))
            .collect();

        let mut critical_count = 0;
        let mut warning_count = 0;
        for (_, status) in &results {
            match status {
                DiagnosticStatus::Fail { .. } => critical_count += 1,
                DiagnosticStatus::Warn { .. } => warning_count += 1,
                _ => {}
            }
        }
        let total_checks = results.len();
        let passed_checks = total_checks - critical_count - warning_count;
        let health_score = (passed_checks as f32 / total_checks as f32 * 100.0) as u32;

        self.print_report(
            &results,
            critical_count as u32,
            warning_count as u32,
            health_score,
        )?;

        Ok(CommandResult::Doctor {
            checks: results,
            health_score,
        })
    }

    fn print_report(
        &self,
        results: &[(String, DiagnosticStatus)],
        critical_count: u32,
        warning_count: u32,
        health_score: u32,
    ) -> Result<(), SkillManageError> {
        let mut env = Environment::new();

        let template = r#"
🔍 {{ name }} Audit

{% for check_name, status in results %}
---
### {{ check_name }}
**Status:** {% if status.type == 'PASS' %}✅ PASS{% elif status.type == 'WARN' %}⚠️ WARNING{% else %}❌ CRITICAL{% endif %}
{% if status.type == 'PASS' and status.note is defined and status.note %}**Note:** {{ status.note }}
{% endif %}
{% if status.type != 'PASS' %}
**Issues Found:**
{% for issue in status.issues %}
{{ loop.index }}. {{ issue.description }}
   - Location: {{ issue.location | default('N/A', true) }}
   {% if issue.current -%}- Current: {{ issue.current }}{% endif %}
   {% if issue.should_be -%}- Should be: {{ issue.should_be }}{% endif %}
   - Why: {{ issue.why }}
{% endfor %}

**Recommendation:**
{{ status.fix }}
{% endif %}
{% endfor %}

---
## Executive Summary
**Overall Status:** {{ summary.status }}
**Critical Issues:** {{ summary.critical_count }}
**Warnings:** {{ summary.warning_count }}
**Health Score:** {{ summary.health_score }}%

{{ summary.message }}
"#;

        env.add_template("report", template)
            .map_err(|e| SkillManageError::ConfigError(e.to_string()))?;

        let overall_status = if critical_count > 0 {
            "❌ CRITICAL ISSUES"
        } else if warning_count > 0 {
            "⚠️ NEEDS WORK"
        } else {
            "✅ PASS"
        };

        let message = if critical_count > 0 {
            "System is currently non-compliant. Please fix critical issues before proceeding."
        } else if warning_count > 0 {
            "System is functional but has warnings. Recommended to address them for full compliance."
        } else {
            "All systems normal. Skills bank is in optimal health."
        };

        let ctx = context!(
            name => "skills-bank",
            results => results,
            summary => context!(
                status => overall_status,
                critical_count => critical_count,
                warning_count => warning_count,
                health_score => health_score,
                message => message
            )
        );

        let rendered = env
            .get_template("report")
            .unwrap()
            .render(ctx)
            .map_err(|e| SkillManageError::ConfigError(e.to_string()))?;

        // Print with colors to stderr
        use std::io::Write;
        for line in rendered.lines() {
            if line.contains("✅ PASS") {
                let _ = writeln!(std::io::stderr(), "{}", line.with(Color::Green));
            } else if line.contains("⚠️ WARNING") {
                let _ = writeln!(std::io::stderr(), "{}", line.with(Color::Yellow));
            } else if line.contains("❌ CRITICAL") {
                let _ = writeln!(std::io::stderr(), "{}", line.with(Color::Red));
            } else if line.starts_with("### ") || line.starts_with("## ") {
                let _ = writeln!(std::io::stderr(), "{}", line.bold().underlined());
            } else if line.starts_with("🔍 ") {
                let _ = writeln!(std::io::stderr(), "{}", line.bold().cyan());
            } else {
                let _ = writeln!(std::io::stderr(), "{}", line);
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn write_routing(path: &Path, rows: &[(&str, &str, &str)]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut file = fs::File::create(path).unwrap();
        writeln!(file, "skill_id,description,src_path,src_url,commit").unwrap();
        for (id, description, source) in rows {
            writeln!(file, "{id},{description},{source},,").unwrap();
        }
    }

    fn write_routing_full(path: &Path, rows: &[(&str, &str, &str, &str, &str)]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut file = fs::File::create(path).unwrap();
        writeln!(file, "skill_id,description,src_path,src_url,commit").unwrap();
        for (id, description, source, url, commit) in rows {
            writeln!(file, "{id},{description},{source},{url},{commit}").unwrap();
        }
    }

    #[test]
    fn routing_csv_accepts_native_schema_and_counts_rows() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("routing.csv");
        write_routing(&path, &[("sample-skill", "sample description", "lib/sample/SKILL.md")]);
        assert_eq!(validate_routing_csv(&path).unwrap(), 1);
    }

    #[test]
    fn routing_csv_rejects_wrong_schema_and_empty_source() {
        let temp = tempfile::tempdir().unwrap();
        let wrong = temp.path().join("wrong.csv");
        fs::write(&wrong, "hub,sub_hub,skill_id,description,outputs\n").unwrap();
        assert!(validate_routing_csv(&wrong).unwrap_err().contains("expected headers"));

        let empty_source = temp.path().join("empty-source.csv");
        fs::write(&empty_source, "skill_id,description,src_path,src_url,commit\nskill,description,,,\n").unwrap();
        assert!(validate_routing_csv(&empty_source).unwrap_err().contains("empty src_path"));
    }

    #[test]
    fn master_router_requires_generated_hub_links() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::create_dir_all(root.join("frontend/ui-ux")).unwrap();
        write_routing(&root.join("frontend/ui-ux/routing.csv"), &[("ui-skill", "UI skill", "src/ui/SKILL.md")]);
        fs::write(root.join("frontend/SKILL.md"), "# frontend Hub\n\n## Sub-Hubs\n| ui-ux | 1 | ui-ux/routing.csv |\n\n## How To Use\n").unwrap();
        fs::write(root.join("AGENTS.md"), "# Skills Bank Master Router\n\n## Skill Hubs\n\n## How To Use\n\n## Anti-Hallucination Guardrails\n").unwrap();
        assert!(validate_master_router(root).unwrap_err().contains("does not link"));
        fs::write(root.join("AGENTS.md"), "# Skills Bank Master Router\n\n## Skill Hubs\n| frontend | 1 | frontend/SKILL.md |\n\n## How To Use\n\n## Anti-Hallucination Guardrails\n").unwrap();
        assert!(validate_master_router(root).is_ok());
    }

    #[test]
    fn coverage_rejects_unregistered_subhub_and_accepts_registered_route() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        write_routing(&root.join("frontend/ui-ux/routing.csv"), &[("ui-skill", "UI skill", "src/ui/SKILL.md")]);
        assert_eq!(validate_routing_coverage(root).unwrap(), 1);

        fs::create_dir_all(root.join("frontend/not-registered")).unwrap();
        assert!(validate_routing_coverage(root).unwrap_err().contains("unknown generated sub-hub"));
    }

    #[test]
    fn subhub_index_must_match_routes_and_skill_counts() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        write_routing(&root.join("frontend/ui-ux/routing.csv"), &[("ui-skill", "UI skill", "src/ui/SKILL.md")]);
        fs::write(
            root.join("subhub-index.json"),
            r#"{"subhubs":[{"hub":"frontend","sub_hub":"ui-ux","skills_count":1,"path":"frontend/ui-ux"}]}"#,
        ).unwrap();
        assert!(validate_subhub_index(root).is_ok());

        fs::write(
            root.join("subhub-index.json"),
            r#"{"subhubs":[{"hub":"frontend","sub_hub":"ui-ux","skills_count":2,"path":"frontend/ui-ux"}]}"#,
        ).unwrap();
        assert!(validate_subhub_index(root).unwrap_err().contains("skill count mismatch"));
    }

    #[test]
    fn routing_csv_rejects_empty_description_and_duplicate_skill_id() {
        let temp = tempfile::tempdir().unwrap();

        let empty_description = temp.path().join("empty-description.csv");
        fs::write(
            &empty_description,
            "skill_id,description,src_path,src_url,commit\nsample-skill,,lib/sample/SKILL.md,,\n",
        )
        .unwrap();
        assert!(validate_routing_csv(&empty_description)
            .unwrap_err()
            .contains("empty description"));

        let duplicate = temp.path().join("duplicate.csv");
        fs::write(
            &duplicate,
            "skill_id,description,src_path,src_url,commit\nsample-skill,First,lib/a/SKILL.md,,\nsample-skill,Second,lib/b/SKILL.md,,\n",
        )
        .unwrap();
        assert!(validate_routing_csv(&duplicate)
            .unwrap_err()
            .contains("duplicate skill_id"));
    }

    fn master_router_fixture(root: &Path) {
        fs::create_dir_all(root.join("frontend/ui-ux")).unwrap();
        write_routing(
            &root.join("frontend/ui-ux/routing.csv"),
            &[("ui-skill", "UI skill", "src/ui/SKILL.md")],
        );
        fs::write(
            root.join("frontend/SKILL.md"),
            "# frontend Hub\n\n## Sub-Hubs\n| ui-ux | 1 | ui-ux/routing.csv |\n\n## How To Use\n",
        )
        .unwrap();
        fs::write(
            root.join("AGENTS.md"),
            "# Skills Bank Master Router\n\n## Skill Hubs\n| frontend | 1 | frontend/SKILL.md |\n\n## How To Use\n\n## Anti-Hallucination Guardrails\n",
        )
        .unwrap();
    }

    #[test]
    fn master_router_rejects_phantom_hub_link() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        master_router_fixture(root);
        assert!(validate_master_router(root).is_ok());

        fs::write(
            root.join("AGENTS.md"),
            "# Skills Bank Master Router\n\n## Skill Hubs\n| frontend | 1 | frontend/SKILL.md |\n| nosuchhub | 9 | nosuchhub/SKILL.md |\n\n## How To Use\n\n## Anti-Hallucination Guardrails\n",
        )
        .unwrap();
        assert!(validate_master_router(root)
            .unwrap_err()
            .contains("unknown hub"));
    }

    #[test]
    fn master_router_rejects_phantom_subhub_link() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        master_router_fixture(root);
        assert!(validate_master_router(root).is_ok());

        fs::write(
            root.join("frontend/SKILL.md"),
            "# frontend Hub\n\n## Sub-Hubs\n| ui-ux | 1 | ui-ux/routing.csv |\n| ghost-sub | 9 | ghost-sub/routing.csv |\n\n## How To Use\n",
        )
        .unwrap();
        assert!(validate_master_router(root)
            .unwrap_err()
            .contains("unknown sub-hub"));
    }

    #[test]
    fn subhub_index_rejects_duplicate_unknown_hub_and_bad_path() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        write_routing(
            &root.join("frontend/ui-ux/routing.csv"),
            &[("ui-skill", "UI skill", "src/ui/SKILL.md")],
        );
        let index = root.join("subhub-index.json");

        fs::write(
            &index,
            r#"{"subhubs":[{"hub":"frontend","sub_hub":"ui-ux","skills_count":1,"path":"frontend/ui-ux"},{"hub":"frontend","sub_hub":"ui-ux","skills_count":1,"path":"frontend/ui-ux"}]}"#,
        )
        .unwrap();
        assert!(validate_subhub_index(root)
            .unwrap_err()
            .contains("duplicate"));

        fs::write(
            &index,
            r#"{"subhubs":[{"hub":"nosuchhub","sub_hub":"ui-ux","skills_count":1,"path":"nosuchhub/ui-ux"}]}"#,
        )
        .unwrap();
        assert!(validate_subhub_index(root)
            .unwrap_err()
            .contains("unknown hub"));

        fs::write(
            &index,
            r#"{"subhubs":[{"hub":"frontend","sub_hub":"ui-ux","skills_count":1,"path":"frontend/wrong"}]}"#,
        )
        .unwrap();
        assert!(validate_subhub_index(root)
            .unwrap_err()
            .contains("path mismatch"));
    }

    #[test]
    fn routing_src_paths_resolve_against_base() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path();
        let cache = base.join("cache");
        fs::create_dir_all(base.join("lib/sample")).unwrap();
        fs::write(base.join("lib/sample/SKILL.md"), "# sample\n").unwrap();
        let routing = base.join("out/routing.csv");
        write_routing(
            &routing,
            &[("sample-skill", "Sample", "lib/sample/SKILL.md")],
        );
        assert_eq!(
            validate_routing_src_paths(&[routing], base, &cache).unwrap(),
            (1, 0)
        );
    }

    #[test]
    fn routing_src_paths_report_missing_and_reject_zero_rows() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path();
        let cache = base.join("cache");
        let missing = base.join("out/routing.csv");
        write_routing(
            &missing,
            &[("ghost-skill", "Ghost", "lib/missing/SKILL.md")],
        );
        assert!(validate_routing_src_paths(&[missing], base, &cache)
            .unwrap_err()
            .contains("lib/missing/SKILL.md"));

        let empty = base.join("empty/routing.csv");
        write_routing(&empty, &[]);
        assert!(validate_routing_src_paths(&[empty], base, &cache)
            .unwrap_err()
            .contains("no source-path rows"));
    }

    #[test]
    fn routing_src_paths_unmaterialized_remote_row_does_not_fail() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path();
        let cache = base.join("cache");
        fs::create_dir_all(&cache).unwrap();
        let routing = base.join("out/routing.csv");
        write_routing_full(
            &routing,
            &[(
                "remote-skill",
                "Remote",
                "materialized/demo-repo@abc123/skills/demo/SKILL.md",
                "https://raw.githubusercontent.com/Owner/demo-repo/abc123/skills/demo/SKILL.md",
                "abc123",
            )],
        );
        // Not yet materialized: counted as unmaterialized, not a failure.
        assert_eq!(
            validate_routing_src_paths(&[routing.clone()], base, &cache).unwrap(),
            (1, 1)
        );

        // Once materialized under the cache it is fully fine.
        let materialized = cache.join("materialized/demo-repo@abc123/skills/demo");
        fs::create_dir_all(&materialized).unwrap();
        fs::write(materialized.join("SKILL.md"), "# demo\n").unwrap();
        assert_eq!(
            validate_routing_src_paths(&[routing], base, &cache).unwrap(),
            (1, 0)
        );
    }

    #[test]
    fn routing_src_paths_old_schema_fails() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path();
        let cache = base.join("cache");
        let routing = base.join("out/routing.csv");
        fs::create_dir_all(routing.parent().unwrap()).unwrap();
        fs::write(
            &routing,
            "skill_id,description,src_path\ndemo,Demo,src/demo/SKILL.md\n",
        )
        .unwrap();
        let error = validate_routing_src_paths(&[routing], base, &cache).unwrap_err();
        assert!(
            error.contains("routing.csv uses old schema; re-run fetch && aggregate && sync"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn routing_src_paths_remote_url_must_contain_commit() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path();
        let cache = base.join("cache");
        let routing = base.join("out/routing.csv");
        write_routing_full(
            &routing,
            &[(
                "remote-skill",
                "Remote",
                "materialized/demo-repo@abc123/skills/demo/SKILL.md",
                "https://raw.githubusercontent.com/Owner/demo-repo/deadbeef/skills/demo/SKILL.md",
                "abc123",
            )],
        );
        let error = validate_routing_src_paths(&[routing], base, &cache).unwrap_err();
        assert!(error.contains("remote-skill"), "unexpected error: {error}");
    }

    #[test]
    fn routing_src_paths_remote_row_must_be_materialized_path() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path();
        let cache = base.join("cache");
        let routing = base.join("out/routing.csv");
        write_routing_full(
            &routing,
            &[(
                "remote-skill",
                "Remote",
                "src/demo/SKILL.md",
                "",
                "abc123",
            )],
        );
        let error = validate_routing_src_paths(&[routing], base, &cache).unwrap_err();
        assert!(error.contains("materialized"), "unexpected error: {error}");
    }

    fn init_git_repo(path: &Path) -> String {
        fs::create_dir_all(path).unwrap();
        let git = |args: &[&str]| {
            let output = std::process::Command::new("git")
                .args(args)
                .current_dir(path)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8_lossy(&output.stdout).trim().to_string()
        };
        git(&["init", "-q"]);
        git(&["config", "user.email", "doctor-test@example.com"]);
        git(&["config", "user.name", "Doctor Test"]);
        fs::write(path.join("SKILL.md"), "# demo\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "init"]);
        git(&["rev-parse", "HEAD"])
    }

    fn write_pin_lock(project: &Path, repo_name: &str, sha: &str) {
        let mut repos = std::collections::BTreeMap::new();
        repos.insert(
            repo_name.to_string(),
            crate::components::pinlock::PinnedRepo {
                name: repo_name.to_string(),
                url: "https://example.com/demo-repo.git".to_string(),
                branch: None,
                sha: sha.to_string(),
                partial: false,
            },
        );
        PinLock { version: 1, repos }.save(project).unwrap();
    }

    #[test]
    fn repository_cache_passes_when_pinned_clone_verifiable() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project");
        let cache = temp.path().join("cache");
        fs::create_dir_all(&project).unwrap();
        let sha = init_git_repo(&cache.join("repos/demo-repo"));
        write_pin_lock(&project, "demo-repo", &sha);

        let status = repository_cache_status(&project, &cache);
        assert!(
            matches!(status, DiagnosticStatus::Pass { .. }),
            "expected PASS, got {status:?}"
        );
    }

    #[test]
    fn repository_cache_fails_when_clone_missing_and_lists_repo() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project");
        let cache = temp.path().join("cache");
        fs::create_dir_all(&project).unwrap();
        fs::create_dir_all(&cache).unwrap();
        write_pin_lock(&project, "demo-repo", &"a".repeat(40));

        let status = repository_cache_status(&project, &cache);
        match status {
            DiagnosticStatus::Fail { issues, fix } => {
                let text = issues
                    .iter()
                    .map(|issue| format!("{} {}", issue.description, issue.current.as_deref().unwrap_or_default()))
                    .collect::<Vec<_>>()
                    .join("\n");
                assert!(text.contains("demo-repo"), "missing repo not listed: {text}");
                assert!(
                    fix.contains("Run 'skills-bank fetch'"),
                    "unexpected fix hint: {fix}"
                );
            }
            other => panic!("expected FAIL, got {other:?}"),
        }
    }

    #[test]
    fn repository_cache_without_lock_fails_only_when_config_has_repos() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project");
        let cache = temp.path().join("cache");
        fs::create_dir_all(&project).unwrap();
        fs::write(
            project.join("config.json"),
            r#"{"repositories":[{"name":"demo-repo","url":"https://example.com/demo-repo.git","branch":null}]}"#,
        )
        .unwrap();

        let status = repository_cache_status(&project, &cache);
        match status {
            DiagnosticStatus::Fail { issues, fix } => {
                let text = issues
                    .iter()
                    .map(|issue| issue.description.clone())
                    .collect::<Vec<_>>()
                    .join("\n");
                assert!(text.contains("demo-repo"), "missing repo not listed: {text}");
                assert!(
                    fix.contains("Run 'skills-bank fetch'"),
                    "unexpected fix hint: {fix}"
                );
            }
            other => panic!("expected FAIL, got {other:?}"),
        }

        fs::write(project.join("config.json"), r#"{"repositories":[]}"#).unwrap();
        match repository_cache_status(&project, &cache) {
            DiagnosticStatus::Pass { note } => {
                assert_eq!(note.as_deref(), Some("no remote repos configured"));
            }
            other => panic!("expected PASS, got {other:?}"),
        }
    }

    #[test]
    fn repository_cache_fails_when_configured_repos_missing_from_lock() {
        let temp = tempfile::tempdir().unwrap();
        let project = temp.path().join("project");
        let cache = temp.path().join("cache");
        fs::create_dir_all(&project).unwrap();
        fs::create_dir_all(&cache).unwrap();
        fs::write(
            project.join("config.json"),
            r#"{"repositories":[{"name":"demo-repo","url":"https://example.com/demo-repo.git","branch":null},{"name":"other-repo","url":"https://example.com/other.git","branch":null}]}"#,
        )
        .unwrap();

        // Empty lock + configured repos => FAIL (not "no remote repos configured").
        PinLock::default().save(&project).unwrap();
        match repository_cache_status(&project, &cache) {
            DiagnosticStatus::Fail { issues, fix } => {
                let text = issues
                    .iter()
                    .map(|issue| format!("{} {}", issue.description, issue.current.as_deref().unwrap_or_default()))
                    .collect::<Vec<_>>()
                    .join("\n");
                assert!(text.contains("demo-repo"), "missing repo not listed: {text}");
                assert!(text.contains("other-repo"), "missing repo not listed: {text}");
                assert!(
                    fix.contains("Run 'skills-bank fetch'"),
                    "unexpected fix hint: {fix}"
                );
            }
            other => panic!("expected FAIL for empty lock with configured repos, got {other:?}"),
        }

        // Lock covering only one configured repo => FAIL listing the other.
        let sha = init_git_repo(&cache.join("repos/demo-repo"));
        write_pin_lock(&project, "demo-repo", &sha);
        match repository_cache_status(&project, &cache) {
            DiagnosticStatus::Fail { issues, fix } => {
                let text = issues
                    .iter()
                    .map(|issue| format!("{} {}", issue.description, issue.current.as_deref().unwrap_or_default()))
                    .collect::<Vec<_>>()
                    .join("\n");
                assert!(text.contains("other-repo"), "missing repo not listed: {text}");
                assert!(
                    fix.contains("Run 'skills-bank fetch'"),
                    "unexpected fix hint: {fix}"
                );
            }
            other => panic!("expected FAIL for partially pinned config, got {other:?}"),
        }
    }

    #[test]
    fn legacy_lib_check_passes_with_warning_text_when_present() {
        let temp = tempfile::tempdir().unwrap();
        let present = temp.path().to_path_buf();
        fs::create_dir_all(present.join("lib")).unwrap();
        match legacy_lib_status(&present) {
            DiagnosticStatus::Pass { note } => {
                assert_eq!(
                    note.as_deref(),
                    Some("lib/ is no longer used; delete it to reclaim space (aggregate now reads from the cache)")
                );
            }
            other => panic!("expected PASS-with-warning-text, got {other:?}"),
        }

        let absent = temp.path().join("absent");
        fs::create_dir_all(&absent).unwrap();
        match legacy_lib_status(&absent) {
            DiagnosticStatus::Pass { note } => {
                assert_eq!(note.as_deref(), Some("not present"));
            }
            other => panic!("expected PASS, got {other:?}"),
        }
    }

    #[test]
    fn subhub_index_set_mismatch_names_differing_path() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        write_routing(
            &root.join("frontend/ui-ux/routing.csv"),
            &[("ui-skill", "UI skill", "src/ui/SKILL.md")],
        );
        write_routing(
            &root.join("frontend/web-frameworks/routing.csv"),
            &[("web-skill", "Web skill", "src/web/SKILL.md")],
        );
        fs::write(
            root.join("subhub-index.json"),
            r#"{"subhubs":[{"hub":"frontend","sub_hub":"ui-ux","skills_count":1,"path":"frontend/ui-ux"}]}"#,
        )
        .unwrap();
        assert!(validate_subhub_index(root)
            .unwrap_err()
            .contains("frontend/web-frameworks/routing.csv"));
    }

    #[test]
    fn coverage_accepts_general_fallback_subhub() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        write_routing(
            &root.join("frontend/general/routing.csv"),
            &[("fallback-skill", "Fallback skill", "src/fallback/SKILL.md")],
        );
        assert_eq!(validate_routing_coverage(root).unwrap(), 1);
    }

    #[test]
    fn subhub_index_accepts_general_fallback_entry() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        write_routing(
            &root.join("frontend/general/routing.csv"),
            &[("fallback-skill", "Fallback skill", "src/fallback/SKILL.md")],
        );
        fs::write(
            root.join("subhub-index.json"),
            r#"{"subhubs":[{"hub":"frontend","sub_hub":"general","skills_count":1,"path":"frontend/general"}]}"#,
        )
        .unwrap();
        assert!(validate_subhub_index(root).is_ok());
    }
}

