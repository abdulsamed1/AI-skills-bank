use skills_bank::components::gitcache;
use skills_bank::components::manifest::Repository;
use skills_bank::components::native_pipeline::*;
use skills_bank::components::pinlock::{PinLock, PinnedRepo};
use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, MutexGuard};
use tempfile::{tempdir, TempDir};

/// Serializes tests that run `aggregate_to_output` (it changes the process
/// cwd and reads the cache dir from the environment).
static PIPELINE_ENV_LOCK: Mutex<()> = Mutex::new(());

struct PipelineEnvGuard {
    _lock: MutexGuard<'static, ()>,
    cache: Option<OsString>,
    llm: Option<OsString>,
    mutated: bool,
}

impl PipelineEnvGuard {
    fn lock_only() -> Self {
        Self {
            _lock: PIPELINE_ENV_LOCK
                .lock()
                .unwrap_or_else(|e| e.into_inner()),
            cache: None,
            llm: None,
            mutated: false,
        }
    }

    fn with_cache(cache: &Path) -> Self {
        let mut guard = Self::lock_only();
        guard.cache = env::var_os("SKILLS_BANK_CACHE_DIR");
        guard.llm = env::var_os("LLM_ENABLED");
        guard.mutated = true;
        env::set_var("SKILLS_BANK_CACHE_DIR", cache);
        env::set_var("LLM_ENABLED", "false");
        guard
    }
}

impl Drop for PipelineEnvGuard {
    fn drop(&mut self) {
        if !self.mutated {
            return;
        }
        match &self.cache {
            Some(v) => env::set_var("SKILLS_BANK_CACHE_DIR", v),
            None => env::remove_var("SKILLS_BANK_CACHE_DIR"),
        }
        match &self.llm {
            Some(v) => env::set_var("LLM_ENABLED", v),
            None => env::remove_var("LLM_ENABLED"),
        }
    }
}

fn run_git(args: &[&str], cwd: &Path) {
    let output = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .output()
        .expect("failed to run git");
    assert!(
        output.status.success(),
        "git {:?} in {} failed: {}",
        args,
        cwd.display(),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn collect_named(dir: &Path, name: &str, out: &mut Vec<PathBuf>) {
    let entries = match fs::read_dir(dir) {
        Ok(it) => it,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.file_name().map(|n| n == name).unwrap_or(false) {
            out.push(path.clone());
        }
        if path.is_dir() && !path.is_symlink() {
            collect_named(&path, name, out);
        }
    }
}

const DEMO_SKILL: &str = "---\nname: demo\ndescription: Demo skill\n---\n# Demo\n";

/// Build a project whose only skill comes from a pinned `file://` remote,
/// run the full aggregate pipeline, and return (root, output, cache, sha).
async fn run_remote_aggregate() -> (TempDir, PathBuf, PathBuf, String) {
    let root = tempdir().unwrap();
    let origin = root.path().join("origin");
    fs::create_dir_all(origin.join("skills/demo")).unwrap();
    run_git(&["init", "-b", "main"], &origin);
    run_git(&["config", "user.name", "Test User"], &origin);
    run_git(&["config", "user.email", "test@example.com"], &origin);
    run_git(&["config", "uploadpack.allowFilter", "true"], &origin);
    fs::write(origin.join("skills/demo/SKILL.md"), DEMO_SKILL).unwrap();
    run_git(&["add", "."], &origin);
    run_git(&["commit", "-m", "initial"], &origin);
    let url = format!("file://{}", origin.display());

    let cache = root.path().join("cache");
    let _guard = PipelineEnvGuard::with_cache(&cache);

    let repo = Repository {
        name: "demo-repo".to_string(),
        url: url.clone(),
        branch: None,
    };
    gitcache::ensure_index_clone(&cache, &repo).await.unwrap();
    let sha = gitcache::resolve_pin(&cache, "demo-repo").await.unwrap();

    let mut pins = PinLock::default();
    pins.upsert(PinnedRepo {
        name: "demo-repo".to_string(),
        url: url.clone(),
        branch: None,
        sha: sha.clone(),
        partial: true,
    }).unwrap();
    pins.save(root.path()).unwrap();

    let output = root.path().join("skills-aggregated");
    let configured = std::collections::HashSet::from(["demo-repo".to_string()]);
    let skills = aggregate_to_output(root.path(), &output, None, &configured, false, false)
        .await
        .unwrap();
    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].name, "demo");
    assert_eq!(skills[0].commit.as_deref(), Some(sha.as_str()));

    (root, output, cache, sha)
}

/// Origin + blobless cache clone + sha1, without aggregating (the caller
/// owns the env guard / pin lock / aggregate call). Returns
/// (root, origin, cache, sha1, url).
async fn setup_remote_project() -> (TempDir, PathBuf, PathBuf, String, String) {
    let root = tempdir().unwrap();
    let origin = root.path().join("origin");
    fs::create_dir_all(origin.join("skills/demo")).unwrap();
    run_git(&["init", "-b", "main"], &origin);
    run_git(&["config", "user.name", "Test User"], &origin);
    run_git(&["config", "user.email", "test@example.com"], &origin);
    run_git(&["config", "uploadpack.allowFilter", "true"], &origin);
    fs::write(origin.join("skills/demo/SKILL.md"), DEMO_SKILL).unwrap();
    run_git(&["add", "."], &origin);
    run_git(&["commit", "-m", "initial"], &origin);
    let url = format!("file://{}", origin.display());

    let cache = root.path().join("cache");
    let repo = Repository {
        name: "demo-repo".to_string(),
        url: url.clone(),
        branch: None,
    };
    gitcache::ensure_index_clone(&cache, &repo).await.unwrap();
    let sha = gitcache::resolve_pin(&cache, "demo-repo").await.unwrap();
    (root, origin, cache, sha, url)
}

fn git_stdout(args: &[&str], cwd: &Path) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .output()
        .expect("failed to run git");
    assert!(output.status.success(), "git {args:?} failed");
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

#[tokio::test]
async fn skill_lock_snapshot_reports_pin_not_stale_clone_head() {
    let (root, origin, cache, sha1, url) = setup_remote_project().await;
    let _guard = PipelineEnvGuard::with_cache(&cache);

    // Advance origin and fetch into the cache clone: `HEAD` stays at sha1
    // (fetch-only, --no-checkout) while the pin moves to sha2.
    fs::create_dir_all(origin.join("skills/two")).unwrap();
    fs::write(
        origin.join("skills/two/SKILL.md"),
        "---\nname: two\ndescription: Two\n---\n# Two\n",
    )
    .unwrap();
    run_git(&["add", "."], &origin);
    run_git(&["commit", "-m", "second"], &origin);
    let sha2 = git_stdout(&["rev-parse", "HEAD"], &origin);
    assert_ne!(sha1, sha2);

    let repo = Repository {
        name: "demo-repo".to_string(),
        url: url.clone(),
        branch: None,
    };
    gitcache::ensure_index_clone(&cache, &repo).await.unwrap();
    let clone_dir = gitcache::index_clone_dir(&cache, "demo-repo");
    assert_eq!(
        git_stdout(&["rev-parse", "HEAD"], &clone_dir),
        sha1,
        "fetch-only cache clone HEAD must stay at the old sha"
    );

    let mut pins = PinLock::default();
    pins.upsert(PinnedRepo {
        name: "demo-repo".to_string(),
        url,
        branch: None,
        sha: sha2.clone(),
        partial: true,
    })
    .unwrap();
    pins.save(root.path()).unwrap();

    let output = root.path().join("skills-aggregated");
    let configured = std::collections::HashSet::from(["demo-repo".to_string()]);
    let skills = aggregate_to_output(root.path(), &output, None, &configured, false, false)
        .await
        .unwrap();
    assert_eq!(skills.len(), 2, "sha2 tree has demo + two: {skills:?}");

    let lock: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(output.join(".skill-lock.json")).unwrap())
            .unwrap();
    let entry = lock["src_repositories"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e.get("name").and_then(|v| v.as_str()) == Some("demo-repo"))
        .expect("demo-repo snapshot entry");
    let git = entry.get("git").expect("git info");
    assert_eq!(git.get("head").and_then(|v| v.as_str()), Some(sha2.as_str()));
    assert_eq!(git.get("sha").and_then(|v| v.as_str()), Some(sha2.as_str()));
    assert!(git.get("porcelain").is_none(), "no porcelain for cache clones: {git}");
}

#[tokio::test]
async fn aggregate_intersects_pins_with_configured_repos() {
    let (root, _origin, cache, sha, url) = setup_remote_project().await;
    let _guard = PipelineEnvGuard::with_cache(&cache);

    // Stale pin for a repo removed from config: enumeration would fail
    // systemically on its bogus sha if it were not intersected away.
    let mut pins = PinLock::default();
    pins.upsert(PinnedRepo {
        name: "demo-repo".to_string(),
        url: url.clone(),
        branch: None,
        sha: sha.clone(),
        partial: true,
    })
    .unwrap();
    pins.upsert(PinnedRepo {
        name: "stale-repo".to_string(),
        url,
        branch: None,
        sha: "0".repeat(40),
        partial: true,
    })
    .unwrap();
    pins.save(root.path()).unwrap();

    let output = root.path().join("skills-aggregated");
    let configured = std::collections::HashSet::from(["demo-repo".to_string()]);
    let skills = aggregate_to_output(root.path(), &output, None, &configured, false, false)
        .await
        .unwrap();
    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].name, "demo");
}

#[tokio::test]
async fn missing_lock_with_configured_repos_is_fetch_error() {
    let _guard = PipelineEnvGuard::lock_only();
    let root = tempdir().unwrap();
    let src = root.path().join("src/demo");
    fs::create_dir_all(&src).unwrap();
    fs::write(src.join("SKILL.md"), DEMO_SKILL).unwrap();
    assert!(!root.path().join(".skills-bank.lock.json").exists());

    let output = root.path().join("skills-aggregated");
    let configured = std::collections::HashSet::from(["demo-repo".to_string()]);
    let result =
        aggregate_to_output(root.path(), &output, None, &configured, false, false).await;
    let err = result.expect_err("missing lock + configured repos must fail, not degrade to src-only");
    let msg = err.to_string();
    assert!(msg.contains("No pin lock found"), "clear fetch error expected: {msg}");
    assert!(msg.contains("skills-bank fetch"), "fetch hint expected: {msg}");
    assert!(!output.exists(), "no output may be published on this error");
}

#[tokio::test]
async fn routing_csv_has_url_and_commit_columns() {
    let (_root, output, _cache, sha) = run_remote_aggregate().await;

    let mut routing_files = Vec::new();
    collect_named(&output, "routing.csv", &mut routing_files);
    assert!(!routing_files.is_empty(), "no routing.csv generated");

    let mut found_csv = None;
    for file in &routing_files {
        let csv = fs::read_to_string(file).unwrap();
        if csv.contains("materialized/demo-repo@") {
            found_csv = Some(csv);
            break;
        }
    }
    let csv = found_csv.expect("routing.csv with materialized src_path for demo skill");

    let header = csv.lines().next().unwrap();
    assert_eq!(header, "skill_id,description,src_path,src_url,commit");
    assert!(
        csv.contains(&format!(
            "materialized/demo-repo@{}/skills/demo/SKILL.md",
            sha
        )),
        "src_path is cache-relative materialized path: {csv}"
    );

    let row = csv
        .lines()
        .find(|l| l.starts_with("demo,"))
        .expect("demo routing row");
    assert!(
        row.ends_with(&format!(",{}", sha)),
        "commit column carries pinned sha: {row}"
    );
    let fields: Vec<&str> = row.split(',').collect();
    assert_eq!(fields.len(), 5, "routing row fields: {row}");
    assert_eq!(fields[3], "", "file:// origin => src_url must be empty");
    assert_eq!(fields[4], sha);

    // skills-manifest.json carries the same pinned values.
    let mut manifest_files = Vec::new();
    collect_named(&output, "skills-manifest.json", &mut manifest_files);
    let mut found_entry = None;
    for file in &manifest_files {
        let value: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(file).unwrap()).unwrap();
        if let Some(skills) = value.get("skills").and_then(|s| s.as_array()) {
            if let Some(entry) = skills
                .iter()
                .find(|e| e.get("skill_id").and_then(|v| v.as_str()) == Some("demo"))
            {
                found_entry = Some(entry.clone());
                break;
            }
        }
    }
    let entry = found_entry.expect("demo entry in skills-manifest.json");
    assert_eq!(entry.get("commit").and_then(|v| v.as_str()), Some(sha.as_str()));
    assert!(
        entry.get("src_url").map(|v| v.is_null()).unwrap_or(false),
        "file:// origin => manifest src_url must be null: {entry}"
    );
    assert!(
        entry
            .get("src_path")
            .and_then(|v| v.as_str())
            .map(|p| p.contains(&format!("materialized/demo-repo@{}/", sha)))
            .unwrap_or(false),
        "manifest src_path must be the materialized path: {entry}"
    );

    // Router copy (master AGENTS.md + hub SKILL.md) uses materialize/src_url.
    let agents = fs::read_to_string(output.join("AGENTS.md")).unwrap();
    assert!(
        agents.contains(
            "skills-bank materialize --routing <path-to-this-routing.csv> <skill_id>"
        ),
        "master router must mention materialize: {agents}"
    );
    assert!(
        agents.contains(
            "ALWAYS load the actual SKILL.md (materialized cache file or src_url) before acting."
        ),
        "master router anti-hallucination line: {agents}"
    );
    let mut hub_routers = Vec::new();
    collect_named(&output, "SKILL.md", &mut hub_routers);
    assert!(
        hub_routers.iter().any(|p| {
            fs::read_to_string(p)
                .map(|c| {
                    c.contains(
                        "skills-bank materialize --routing <path-to-this-routing.csv> <skill_id>",
                    ) && c
                        .contains("ALWAYS load the actual SKILL.md (materialized cache file or src_url) before acting.")
                })
                .unwrap_or(false)
        }),
        "hub router SKILL.md must carry the new step 4/5 copy"
    );
}

#[tokio::test]
async fn skill_lock_snapshot_uses_pin_and_omits_porcelain_for_remote() {
    let (_root, output, _cache, sha) = run_remote_aggregate().await;

    let lock: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(output.join(".skill-lock.json")).unwrap()).unwrap();
    let repos = lock
        .get("src_repositories")
        .and_then(|v| v.as_array())
        .expect("src_repositories array");
    let entry = repos
        .iter()
        .find(|e| e.get("name").and_then(|v| v.as_str()) == Some("demo-repo"))
        .expect("demo-repo entry in .skill-lock.json snapshot");
    let git = entry.get("git").expect("git info for remote repo");
    assert_eq!(
        git.get("head").and_then(|v| v.as_str()),
        Some(sha.as_str()),
        "snapshot head must be the pin sha: {git}"
    );
    assert_eq!(
        git.get("sha").and_then(|v| v.as_str()),
        Some(sha.as_str()),
        "snapshot sha must be the pin sha: {git}"
    );
    assert!(
        git.get("porcelain").is_none(),
        "cache clones must not report porcelain (no-checkout lists every file deleted): {git}"
    );
}

#[tokio::test]
async fn skill_symlink_points_into_cache_materialized_dir() {
    let (_root, output, _cache, sha) = run_remote_aggregate().await;

    let mut candidates = Vec::new();
    collect_named(&output, "demo", &mut candidates);
    let mut found_target = None;
    for path in &candidates {
        if let Ok(target) = fs::read_link(path) {
            found_target = Some(target);
            break;
        }
    }
    let target = found_target.expect("demo skill symlink in aggregated output");
    let target_str = target.to_string_lossy().replace('\\', "/");
    assert!(
        target_str.contains(&format!(
            "materialized/demo-repo@{}/skills/demo",
            sha
        )),
        "symlink target must point into cache materialized dir: {target_str}"
    );
    assert!(
        !target_str.contains("lib/demo-repo"),
        "symlink must not point at the old lib/ clone path: {target_str}"
    );
}

#[tokio::test]
async fn test_native_aggregate_generates_outputs() -> Result<(), Box<dyn std::error::Error>> {
    let _guard = PipelineEnvGuard::lock_only();
    let root = tempdir()?;
    let src = root.path().join("src").join("demo-repo").join("skills").join("sample-skill");
    fs::create_dir_all(&src)?;

    let skill_md = r#"---
name: sample-skill
description: sample skill for testing
---

body
"#;
    fs::write(src.join("SKILL.md"), skill_md)?;

    let output = root.path().join("skills-aggregated");
    let configured = std::collections::HashSet::<String>::new();
    let skills = aggregate_to_output(root.path(), &output, None, &configured, true, false).await?;

    assert_eq!(skills.len(), 1);
    assert!(output.join("subhub-index.json").exists());

    // Debug: list output directory contents to help diagnose test failures.
    fn print_dir(path: &std::path::Path) {
        if let Ok(entries) = std::fs::read_dir(path) {
            for entry in entries.flatten() {
                let p = entry.path();
                println!("OUT: {}", p.display());
                if p.is_dir() {
                    if let Ok(sub) = std::fs::read_dir(&p) {
                        for s in sub.flatten() {
                            println!("  SUB: {}", s.path().display());
                        }
                    }
                }
            }
        }
    }

    print_dir(&output);

    // subhub manifest should be present for the subhub (use returned skill's hub/sub_hub)
    let hub = &skills[0].hub;
    let sub_hub = &skills[0].sub_hub;
    assert!(output.join(hub).join(sub_hub).join("skills-manifest.json").exists());
    // Local src/ rows keep their src_path and carry empty src_url/commit.
    let routing =
        fs::read_to_string(output.join(hub).join(sub_hub).join("routing.csv"))?;
    assert_eq!(
        routing.lines().next().unwrap_or_default(),
        "skill_id,description,src_path,src_url,commit"
    );
    assert!(
        routing.contains("src/demo-repo/skills/sample-skill/SKILL.md,,"),
        "local routing row must keep repo-relative src_path with empty url/commit:\n{routing}"
    );
    // SKILL.md is no longer generated by the native pipeline
    assert!(!output.join("SKILL.md").exists());

    Ok(())
}

#[test]
fn test_sync_output_copy_mode() -> Result<(), Box<dyn std::error::Error>> {
    let root = tempdir()?;
    let source = root.path().join("skills-aggregated");
    let target = root.path().join("target").join("skills");

    fs::create_dir_all(source.join("server-side").join("agents"))?;
    fs::write(
        source.join("server-side").join("agents").join("routing.csv"),
        "skill_id,triggers,score,src_path\n",
    )?;

    sync_output_to_targets(&source, &[target.clone()], NativeSyncMode::Copy)?;
    assert!(target.join("server-side").join("agents").join("routing.csv").exists());

    Ok(())
}

#[test]
fn test_sync_cleanup_removes_stale_link_temp_sibling() -> Result<(), Box<dyn std::error::Error>> {
    let root = tempdir()?;
    let source = root.path().join("skills-aggregated");
    let target = root.path().join(".github").join("skills");
    let stale_tmp = root.path().join(".github").join("skills.link.tmp");

    fs::create_dir_all(source.join("server-side").join("agents"))?;
    fs::write(
        source.join("server-side").join("agents").join("routing.csv"),
        "skill_id,triggers,score,src_path\n",
    )?;

    fs::create_dir_all(&target)?;
    fs::create_dir_all(&stale_tmp)?;
    fs::write(stale_tmp.join("leftover.txt"), "stale")?;

    sync_output_to_targets(&source, &[target.clone()], NativeSyncMode::Copy)?;

    assert!(target.join("server-side").join("agents").join("routing.csv").exists());
    assert!(!stale_tmp.exists(), "stale .link.tmp sibling should be removed");

    Ok(())
}

#[tokio::test]
async fn failed_aggregate_keeps_previous_output() {
    // Publish a good output with a sentinel file first.
    let (root, output, cache, _sha) = run_remote_aggregate().await;
    let sentinel = output.join("sentinel.txt");
    fs::write(&sentinel, "keep-me").unwrap();

    // Bogus-sha pin (Task 3 systemic case): zero sha + origin removed.
    let mut pins = PinLock::load(root.path()).unwrap();
    pins.repos.get_mut("demo-repo").unwrap().sha = "0".repeat(40);
    pins.save(root.path()).unwrap();
    fs::remove_dir_all(root.path().join("origin")).unwrap();

    let result = {
        let _guard = PipelineEnvGuard::with_cache(&cache);
        let configured = std::collections::HashSet::from(["demo-repo".to_string()]);
        aggregate_to_output(root.path(), &output, None, &configured, false, false).await
    };
    assert!(result.is_err(), "bogus-sha aggregate must fail: {result:?}");
    assert_eq!(
        fs::read_to_string(&sentinel).unwrap(),
        "keep-me",
        "previous output must survive a failed aggregate"
    );

    let leftovers: Vec<PathBuf> = fs::read_dir(root.path())
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().contains(".stage-"))
                .unwrap_or(false)
        })
        .collect();
    assert!(leftovers.is_empty(), "no .stage-* dirs may remain: {leftovers:?}");
}

#[test]
fn publish_replaces_dest_and_missing_stage_is_error() {
    let root = tempdir().unwrap();
    let dest = root.path().join("skills-aggregated");
    fs::create_dir_all(&dest).unwrap();
    fs::write(dest.join("sentinel.txt"), "old").unwrap();
    fs::write(dest.join("obsolete.txt"), "obsolete").unwrap();

    // Missing stage: Err, dest untouched.
    let missing_stage = root.path().join("skills-aggregated.stage-999999");
    assert!(
        publish_output_dir(&missing_stage, &dest).is_err(),
        "missing stage must be an error"
    );
    assert_eq!(fs::read_to_string(dest.join("sentinel.txt")).unwrap(), "old");
    assert!(dest.join("obsolete.txt").exists());

    // Real stage: dest becomes exactly the stage contents, stage is gone.
    let stage = root.path().join("skills-aggregated.stage-123");
    fs::create_dir_all(&stage).unwrap();
    fs::write(stage.join("sentinel.txt"), "new").unwrap();
    fs::write(stage.join("new.txt"), "new-file").unwrap();

    publish_output_dir(&stage, &dest).unwrap();
    assert!(!stage.exists(), "stage must be consumed by publish");
    assert_eq!(fs::read_to_string(dest.join("sentinel.txt")).unwrap(), "new");
    assert_eq!(fs::read_to_string(dest.join("new.txt")).unwrap(), "new-file");
    assert!(
        !dest.join("obsolete.txt").exists(),
        "publish must replace dest wholesale"
    );

    let trash: Vec<PathBuf> = fs::read_dir(root.path())
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().contains(".old-"))
                .unwrap_or(false)
        })
        .collect();
    assert!(trash.is_empty(), "no trash siblings may remain: {trash:?}");

    // Fresh dest: stage publishes when dest does not exist yet.
    let dest2 = root.path().join("fresh-output");
    let stage2 = root.path().join("fresh-output.stage-123");
    fs::create_dir_all(&stage2).unwrap();
    fs::write(stage2.join("a.txt"), "a").unwrap();
    publish_output_dir(&stage2, &dest2).unwrap();
    assert!(!stage2.exists());
    assert_eq!(fs::read_to_string(dest2.join("a.txt")).unwrap(), "a");
}
