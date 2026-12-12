use skills_bank::components::aggregator::Aggregator;
use skills_bank::components::gitcache;
use skills_bank::components::manifest::Repository;
use skills_bank::components::pinlock::{PinLock, PinnedRepo};
use skills_bank::components::CommandResult;
use skills_bank::utils::progress::ProgressManager;
use skills_bank::utils::theme::Theme;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use tempfile::tempdir;

#[test]
fn parse_without_frontmatter_uses_fallbacks() -> Result<(), Box<dyn std::error::Error>> {
    let root = tempdir()?;
    let skill_dir = root.path().join("skills").join("coding-agent-router");
    fs::create_dir_all(&skill_dir)?;
    let skill_path = skill_dir.join("SKILL.md");

    fs::write(
        &skill_path,
        "# Coding Agent Router\n\nRoutes tasks to the best coding agent.\n",
    )?;

    let meta = Aggregator::parse_skill_md(&skill_path)?;
    assert_eq!(meta.name, "coding-agent-router");
    assert_eq!(meta.description, "Coding Agent Router");
    Ok(())
}

#[test]
fn parse_invalid_yaml_falls_back_to_line_extraction() -> Result<(), Box<dyn std::error::Error>> {
    let root = tempdir()?;
    let skill_dir = root.path().join("skills").join("build");
    fs::create_dir_all(&skill_dir)?;
    let skill_path = skill_dir.join("SKILL.md");

    fs::write(
        &skill_path,
        "---\nname: build\ndescription: Feature development pipeline\nargument-hint: [subcommand] [name]\n---\n\nbody\n",
    )?;

    let meta = Aggregator::parse_skill_md(&skill_path)?;
    assert_eq!(meta.name, "build");
    assert_eq!(meta.description, "Feature development pipeline");
    Ok(())
}

fn run_git(args: &[&str], cwd: &Path) -> String {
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
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn write_file(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

const DEMO_SKILL: &str = "---\nname: demo\ndescription: Demo skill\n---\n# Demo\n";

/// Origin repo with one `skills/demo/SKILL.md`, filter-capable for blobless clones.
fn make_origin_repo(root: &Path) -> (PathBuf, String) {
    let origin = root.join("origin");
    fs::create_dir_all(&origin).unwrap();
    run_git(&["init", "-b", "main"], &origin);
    run_git(&["config", "user.name", "Test User"], &origin);
    run_git(&["config", "user.email", "test@example.com"], &origin);
    run_git(&["config", "uploadpack.allowFilter", "true"], &origin);
    write_file(&origin.join("skills/demo/SKILL.md"), DEMO_SKILL);
    run_git(&["add", "."], &origin);
    run_git(&["commit", "-m", "initial"], &origin);
    let url = format!("file://{}", origin.display());
    (origin, url)
}

fn make_aggregator() -> Aggregator {
    Aggregator::new(Arc::new(ProgressManager::new(
        false,
        false,
        Arc::new(Theme::new()),
        None,
    )))
}

#[tokio::test]
async fn aggregate_from_pins_matches_working_tree_parse() {
    let root = tempdir().unwrap();
    let (origin, url) = make_origin_repo(root.path());
    let cache = root.path().join("cache");
    let repo = Repository {
        name: "demo-repo".to_string(),
        url: url.clone(),
        branch: None,
    };

    gitcache::ensure_index_clone(&cache, &repo).await.unwrap();
    let sha = gitcache::resolve_pin(&cache, "demo-repo").await.unwrap();
    assert_eq!(sha, run_git(&["rev-parse", "HEAD"], &origin));

    let mut pins = PinLock::default();
    pins.upsert(PinnedRepo {
        name: "demo-repo".to_string(),
        url: url.clone(),
        branch: None,
        sha: sha.clone(),
        partial: true,
    });

    let agg = make_aggregator();
    let result = agg.aggregate_from_pins(&cache, &pins).await.unwrap();
    let CommandResult::Aggregate { skills } = result else {
        panic!("expected Aggregate result");
    };
    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].name, "demo");
    assert_eq!(
        skills[0].path,
        PathBuf::from("lib/demo-repo/skills/demo/SKILL.md")
    );
    assert_eq!(skills[0].commit.as_deref(), Some(sha.as_str()));
    // file:// fixture origin is not a GitHub remote, so src_url is omitted.
    assert_eq!(skills[0].src_url, None);
    assert_eq!(skills[0].repo_name.as_deref(), Some("demo-repo"));
    assert_eq!(
        skills[0].rel_path.as_deref(),
        Some("skills/demo/SKILL.md")
    );
}

#[tokio::test]
async fn systemic_pin_failure_aborts() {
    let root = tempdir().unwrap();
    let (origin, url) = make_origin_repo(root.path());
    let cache = root.path().join("cache");
    let repo = Repository {
        name: "demo-repo".to_string(),
        url: url.clone(),
        branch: None,
    };

    gitcache::ensure_index_clone(&cache, &repo).await.unwrap();
    let _sha = gitcache::resolve_pin(&cache, "demo-repo").await.unwrap();
    fs::remove_dir_all(&origin).unwrap();

    let mut pins = PinLock::default();
    pins.upsert(PinnedRepo {
        name: "demo-repo".to_string(),
        url: url.clone(),
        branch: None,
        sha: "0".repeat(40),
        partial: true,
    });

    let agg = make_aggregator();
    assert!(agg.aggregate_from_pins(&cache, &pins).await.is_err());
}

#[test]
fn parse_missing_name_uses_path_slug() -> Result<(), Box<dyn std::error::Error>> {
    let root = tempdir()?;
    let skill_dir = root.path().join("skills").join("oral-health-analyzer");
    fs::create_dir_all(&skill_dir)?;
    let skill_path = skill_dir.join("SKILL.md");

    fs::write(
        &skill_path,
        "---\ndescription: Analyzer for oral health\n---\n\nbody\n",
    )?;

    let meta = Aggregator::parse_skill_md(&skill_path)?;
    assert_eq!(meta.name, "oral-health-analyzer");
    assert_eq!(meta.description, "Analyzer for oral health");
    Ok(())
}
