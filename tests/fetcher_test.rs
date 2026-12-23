use skills_bank::components::fetcher::Fetcher;
use skills_bank::components::manifest::{RepoManifest, Repository};
use skills_bank::components::pinlock::{PinLock, PIN_LOCK_FILE_NAME};
use skills_bank::components::CommandResult;
use skills_bank::utils::progress::ProgressManager;
use skills_bank::utils::theme::Theme;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;

#[test]
fn test_normalize_repo_url_collapses_common_variants() {
    let a = Fetcher::normalize_repo_url("https://github.com/Org/Repo.git");
    let b = Fetcher::normalize_repo_url("https://github.com/org/repo/");
    assert_eq!(a, b);
}

#[test]
fn test_dedupe_manifest_repositories_skips_duplicate_names_and_urls() {
    let manifest = RepoManifest {
        repositories: vec![
            Repository {
                name: "repo-a".to_string(),
                url: "https://github.com/org/repo-a.git".to_string(),
                branch: None,
            },
            Repository {
                // Duplicate URL (different formatting) should be skipped.
                name: "repo-a-alt".to_string(),
                url: "https://github.com/org/repo-a/".to_string(),
                branch: None,
            },
            Repository {
                // Duplicate name should be skipped.
                name: "repo-a".to_string(),
                url: "https://github.com/org/repo-b.git".to_string(),
                branch: None,
            },
            Repository {
                name: "repo-c".to_string(),
                url: "https://github.com/org/repo-c.git".to_string(),
                branch: None,
            },
        ],
    };

    let deduped = Fetcher::dedupe_manifest_repositories(&manifest);
    let names = deduped.iter().map(|r| r.name.as_str()).collect::<Vec<_>>();

    assert_eq!(deduped.len(), 2);
    assert_eq!(names, vec!["repo-a", "repo-c"]);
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

fn make_fetcher(
    url: &str,
    cache_dir: &Path,
    pin_lock_path: &Path,
) -> Fetcher {
    let progress = Arc::new(ProgressManager::new(false, false, Arc::new(Theme::new()), None));
    let mut fetcher =
        Fetcher::with_cache(progress, cache_dir.to_path_buf(), Some(pin_lock_path.to_path_buf()));
    fetcher.manifest = Some(RepoManifest {
        repositories: vec![Repository {
            name: "demo".to_string(),
            url: url.to_string(),
            branch: None,
        }],
    });
    fetcher
}

#[tokio::test]
async fn fetch_clones_into_cache_and_writes_pins_then_updates() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    let cache = root.path().join("cache");
    std::fs::create_dir_all(&project).unwrap();

    // Local origin repo with one skill committed.
    let origin = root.path().join("origin");
    std::fs::create_dir_all(origin.join("skills/demo")).unwrap();
    run_git(&["init", "-b", "main"], &origin);
    run_git(&["config", "user.name", "Test User"], &origin);
    run_git(&["config", "user.email", "test@example.com"], &origin);
    run_git(&["config", "uploadpack.allowFilter", "true"], &origin);
    std::fs::write(
        origin.join("skills/demo/SKILL.md"),
        "---\nname: demo\ndescription: Demo\n---\n# Demo\n",
    )
    .unwrap();
    run_git(&["add", "."], &origin);
    run_git(&["commit", "-m", "initial"], &origin);
    let origin_head = run_git(&["rev-parse", "HEAD"], &origin);
    let url = format!("file://{}", origin.display());

    let pin_lock_path = project.join(PIN_LOCK_FILE_NAME);

    // First fetch: cloned into cache, no project-local lib/, pin written.
    let fetcher = make_fetcher(&url, &cache, &pin_lock_path);
    let result = fetcher.fetch(false).await.unwrap();
    let CommandResult::Fetch { cloned, updated } = result else {
        panic!("expected Fetch result");
    };
    assert_eq!(cloned, vec!["demo".to_string()]);
    assert!(updated.is_empty(), "first fetch should not count updated");

    assert!(
        cache.join("repos/demo/.git").exists(),
        "index clone must live under the shared cache, not the project"
    );
    assert!(
        !project.join("lib").exists(),
        "fetch must never create a project-local lib/"
    );

    let lock = PinLock::load(&project).unwrap();
    let pinned = lock.get("demo").expect("demo pin written");
    assert_eq!(pinned.sha, origin_head);
    assert!(pinned.partial, "blobless clone should pin partial=true");
    assert_eq!(pinned.url, url);

    // Second fetch with no origin change: neither cloned nor updated.
    let fetcher = make_fetcher(&url, &cache, &pin_lock_path);
    let result = fetcher.fetch(false).await.unwrap();
    let CommandResult::Fetch { cloned, updated } = result else {
        panic!("expected Fetch result");
    };
    assert!(cloned.is_empty(), "up-to-date fetch should not count cloned");
    assert!(updated.is_empty(), "up-to-date fetch should not count updated");

    // Advance origin; third fetch counts updated and re-pins.
    std::fs::write(
        origin.join("skills/demo/SKILL.md"),
        "---\nname: demo\ndescription: Demo v2\n---\n# Demo v2\n",
    )
    .unwrap();
    run_git(&["add", "."], &origin);
    run_git(&["commit", "-m", "second"], &origin);
    let origin_head2 = run_git(&["rev-parse", "HEAD"], &origin);

    let fetcher = make_fetcher(&url, &cache, &pin_lock_path);
    let result = fetcher.fetch(false).await.unwrap();
    let CommandResult::Fetch { cloned, updated } = result else {
        panic!("expected Fetch result");
    };
    assert!(cloned.is_empty());
    assert_eq!(updated, vec!["demo".to_string()]);

    let lock = PinLock::load(&project).unwrap();
    assert_eq!(lock.get("demo").unwrap().sha, origin_head2);
}

#[tokio::test]
async fn full_fetch_prunes_stale_pins_but_single_repo_fetch_preserves_them() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("project");
    let cache = root.path().join("cache");
    std::fs::create_dir_all(&project).unwrap();

    let origin = root.path().join("origin");
    std::fs::create_dir_all(origin.join("skills/demo")).unwrap();
    run_git(&["init", "-b", "main"], &origin);
    run_git(&["config", "user.name", "Test User"], &origin);
    run_git(&["config", "user.email", "test@example.com"], &origin);
    run_git(&["config", "uploadpack.allowFilter", "true"], &origin);
    std::fs::write(
        origin.join("skills/demo/SKILL.md"),
        "---\nname: demo\ndescription: Demo\n---\n# Demo\n",
    )
    .unwrap();
    run_git(&["add", "."], &origin);
    run_git(&["commit", "-m", "initial"], &origin);
    let url = format!("file://{}", origin.display());
    let pin_lock_path = project.join(PIN_LOCK_FILE_NAME);

    // Seed a stale pin for a repo removed from the manifest.
    let mut seed = PinLock::default();
    seed.upsert(skills_bank::components::pinlock::PinnedRepo {
        name: "stale-repo".to_string(),
        url: "https://example.com/stale.git".to_string(),
        branch: None,
        sha: "a".repeat(40),
        partial: true,
    })
    .unwrap();
    seed.save(&project).unwrap();

    // Single-repo fetch (add-repo shape, prune=false by default): the
    // stale pin for other repos must survive.
    let fetcher = make_fetcher(&url, &cache, &pin_lock_path);
    assert!(!fetcher.prune_stale_pins, "default must not prune");
    fetcher.fetch(false).await.unwrap();
    let lock = PinLock::load(&project).unwrap();
    assert!(lock.get("demo").is_some(), "demo pin written: {lock:?}");
    assert!(
        lock.get("stale-repo").is_some(),
        "single-repo fetch must not prune other pins: {lock:?}"
    );

    // Full-config fetch (prune=true): stale pin is dropped.
    let mut fetcher = make_fetcher(&url, &cache, &pin_lock_path);
    fetcher.prune_stale_pins = true;
    fetcher.fetch(false).await.unwrap();
    let lock = PinLock::load(&project).unwrap();
    assert!(lock.get("demo").is_some(), "demo pin kept: {lock:?}");
    assert!(
        lock.get("stale-repo").is_none(),
        "full fetch must prune removed repos' pins: {lock:?}"
    );
}
