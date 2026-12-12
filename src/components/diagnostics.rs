use crate::components::aggregator::rules::{SUB_HUB_DEFINITIONS, VALID_HUBS};
use crate::components::manifest::RepoManifest;
use crate::components::CommandResult;
use crate::error::SkillManageError;
use crossterm::style::{Color, Stylize};
use minijinja::{context, Environment};
use rayon::prelude::*;
use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};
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
    Pass,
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
    let expected = ["skill_id", "description", "src_path"];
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
                Ok(_) => DiagnosticStatus::Pass,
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

// 2. Source Directory Check
struct SourceDirCheck;
impl Check for SourceDirCheck {
    fn name(&self) -> &str {
        "Repository Cache (lib/)"
    }
    fn run(&self) -> DiagnosticStatus {
        if Path::new("lib").is_dir() {
            DiagnosticStatus::Pass
        } else {
            DiagnosticStatus::Fail {
                issues: vec![DiagnosticIssue {
                    description: "lib/ directory not found".to_string(),
                    location: None,
                    current: None,
                    should_be: Some("lib/ directory containing git clones".to_string()),
                    why: "The source directory acts as a local cache for all skills".to_string(),
                }],
                fix: "Run 'fetch' to download skills".to_string(),
            }
        }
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
                    should_be: Some("skill_id,description,src_path".to_string()),
                    why: "Consumers require the generated routing schema and resolvable source identifiers".to_string(),
                });
                if issues.len() == 10 {
                    break;
                }
            }
        }

        if issues.is_empty() {
            DiagnosticStatus::Pass
        } else {
            DiagnosticStatus::Fail {
                issues,
                fix: "Regenerate the output and repair malformed routing.csv files".to_string(),
            }
        }
    }
}

// 4. Repo Integrity Check (Parallel)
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

        let missing: Vec<String> = manifest
            .repositories
            .par_iter()
            .filter(|repo| !Path::new("lib").join(&repo.name).exists())
            .map(|repo| repo.name.clone())
            .collect();

        if missing.is_empty() {
            DiagnosticStatus::Pass
        } else {
            DiagnosticStatus::Fail {
                issues: vec![DiagnosticIssue {
                    description: format!("{} missing repositories", missing.len()),
                    location: Some("lib/ directory".to_string()),
                    current: Some(format!("Missing: {}", missing.join(", "))),
                    should_be: Some("All repos from manifest present in lib/".to_string()),
                    why: "Skills must be locally cached before they can be synchronized or routed"
                        .to_string(),
                }],
                fix: "Run 'fetch' to download missing repos".to_string(),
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
            Ok(()) => DiagnosticStatus::Pass,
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
                DiagnosticStatus::Pass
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

/// Validate that every `src_path` in the given routing files resolves to an
/// existing file under `base`. Returns the number of validated rows.
fn validate_routing_src_paths(files: &[PathBuf], base: &Path) -> Result<usize, String> {
    #[derive(serde::Deserialize)]
    struct RoutingPathRow {
        skill_id: String,
        src_path: String,
    }

    let mut total_paths = 0usize;
    let mut broken = Vec::new();
    for file in files {
        let mut reader = match csv::Reader::from_path(file) {
            Ok(reader) => reader,
            Err(error) => {
                broken.push(format!("{}: unreadable CSV ({error})", file.display()));
                continue;
            }
        };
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
            if !base.join(source).is_file() {
                broken.push(format!("{} -> {}", row.skill_id, source));
            }
        }
    }

    if total_paths == 0 {
        broken.push("routing files contain no source-path rows".to_string());
    }
    if broken.is_empty() {
        Ok(total_paths)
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

        match validate_routing_src_paths(&files, Path::new(".")) {
            Ok(_) => DiagnosticStatus::Pass,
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
            Ok(()) => DiagnosticStatus::Pass,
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
            Box::new(SourceDirCheck),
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
        writeln!(file, "skill_id,description,src_path").unwrap();
        for (id, description, source) in rows {
            writeln!(file, "{id},{description},{source}").unwrap();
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
        fs::write(&empty_source, "skill_id,description,src_path\nskill,description,\n").unwrap();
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
            "skill_id,description,src_path\nsample-skill,,lib/sample/SKILL.md\n",
        )
        .unwrap();
        assert!(validate_routing_csv(&empty_description)
            .unwrap_err()
            .contains("empty description"));

        let duplicate = temp.path().join("duplicate.csv");
        fs::write(
            &duplicate,
            "skill_id,description,src_path\nsample-skill,First,lib/a/SKILL.md\nsample-skill,Second,lib/b/SKILL.md\n",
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
        fs::create_dir_all(base.join("lib/sample")).unwrap();
        fs::write(base.join("lib/sample/SKILL.md"), "# sample\n").unwrap();
        let routing = base.join("out/routing.csv");
        write_routing(
            &routing,
            &[("sample-skill", "Sample", "lib/sample/SKILL.md")],
        );
        assert_eq!(validate_routing_src_paths(&[routing], base).unwrap(), 1);
    }

    #[test]
    fn routing_src_paths_report_missing_and_reject_zero_rows() {
        let temp = tempfile::tempdir().unwrap();
        let base = temp.path();
        let missing = base.join("out/routing.csv");
        write_routing(
            &missing,
            &[("ghost-skill", "Ghost", "lib/missing/SKILL.md")],
        );
        assert!(validate_routing_src_paths(&[missing], base)
            .unwrap_err()
            .contains("lib/missing/SKILL.md"));

        let empty = base.join("empty/routing.csv");
        write_routing(&empty, &[]);
        assert!(validate_routing_src_paths(&[empty], base)
            .unwrap_err()
            .contains("no source-path rows"));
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

