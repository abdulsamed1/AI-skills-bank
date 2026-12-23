use skills_bank::components::gitcache::{
    self, index_clone_dir, materialized_dir, materialized_src_path, BlobReadError,
};
use skills_bank::components::manifest::Repository;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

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
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, content).unwrap();
}

const DEMO_SKILL: &str = "---\nname: demo\ndescription: Demo skill\n---\n# Demo\n";

fn make_origin(root: &Path, allow_filter: bool) -> (PathBuf, String) {
    let origin = root.join("origin");
    std::fs::create_dir_all(&origin).unwrap();
    run_git(&["init", "-b", "main"], &origin);
    run_git(&["config", "user.name", "Test User"], &origin);
    run_git(&["config", "user.email", "test@example.com"], &origin);
    run_git(
        &[
            "config",
            "uploadpack.allowFilter",
            if allow_filter { "true" } else { "false" },
        ],
        &origin,
    );
    write_file(&origin.join("skills/demo/SKILL.md"), DEMO_SKILL);
    run_git(&["add", "."], &origin);
    run_git(&["commit", "-m", "initial"], &origin);
    let url = format!("file://{}", origin.display());
    (origin, url)
}

fn advance_origin(origin: &Path) -> String {
    write_file(
        &origin.join("skills/two/SKILL.md"),
        "---\nname: two\ndescription: Two\n---\n# Two\n",
    );
    write_file(
        &origin.join("skills/demo/SKILL.md"),
        "---\nname: demo\ndescription: Demo skill v2\n---\n# Demo v2\n",
    );
    run_git(&["add", "."], origin);
    run_git(&["commit", "-m", "second"], origin);
    run_git(&["rev-parse", "HEAD"], origin)
}

fn demo_repo(url: &str) -> Repository {
    Repository {
        name: "demo".to_string(),
        url: url.to_string(),
        branch: None,
    }
}

#[tokio::test]
async fn blobless_clone_has_tree_but_no_worktree_and_writes_pin() {
    let root = tempfile::tempdir().unwrap();
    let (origin, url) = make_origin(root.path(), true);
    let cache = root.path().join("cache");
    let repo = demo_repo(&url);

    let partial = gitcache::ensure_index_clone(&cache, &repo).await.unwrap();
    assert!(partial, "blobless clone should report partial=true");

    let clone_dir = index_clone_dir(&cache, "demo");
    assert!(clone_dir.join(".git").exists(), "index clone should exist");
    assert!(
        !clone_dir.join("skills/demo/SKILL.md").exists(),
        "blobless --no-checkout clone must not check out files"
    );

    let sha = gitcache::resolve_pin(&cache, "demo").await.unwrap();
    assert_eq!(sha, run_git(&["rev-parse", "HEAD"], &origin));

    // Pin ref must exist so GC cannot prune the pinned commit.
    let ref_sha = run_git(
        &["rev-parse", &format!("refs/skills-bank/pin/{}", sha)],
        &clone_dir,
    );
    assert_eq!(ref_sha, sha);

    let files = gitcache::list_skill_files(&clone_dir, &sha).unwrap();
    assert_eq!(files, vec!["skills/demo/SKILL.md".to_string()]);
}

#[tokio::test]
async fn fallback_clone_when_filter_not_allowed() {
    let root = tempfile::tempdir().unwrap();
    let (origin, url) = make_origin(root.path(), false);
    let cache = root.path().join("cache");
    let repo = demo_repo(&url);

    let partial = gitcache::ensure_index_clone(&cache, &repo).await.unwrap();
    assert!(
        !partial,
        "origin without allowFilter must fall back to partial=false"
    );

    let clone_dir = index_clone_dir(&cache, "demo");
    assert!(clone_dir.join(".git").exists(), "fallback clone should exist");
    assert!(
        !clone_dir.join("skills/demo/SKILL.md").exists(),
        "fallback clone still uses --no-checkout"
    );

    let sha = gitcache::resolve_pin(&cache, "demo").await.unwrap();
    assert_eq!(sha, run_git(&["rev-parse", "HEAD"], &origin));
    let files = gitcache::list_skill_files(&clone_dir, &sha).unwrap();
    assert_eq!(files, vec!["skills/demo/SKILL.md".to_string()]);
}

#[tokio::test]
async fn two_pins_retain_old_sha_after_refetch() {
    let root = tempfile::tempdir().unwrap();
    let (origin, url) = make_origin(root.path(), true);
    let cache = root.path().join("cache");
    let repo = demo_repo(&url);

    gitcache::ensure_index_clone(&cache, &repo).await.unwrap();
    let sha1 = gitcache::resolve_pin(&cache, "demo").await.unwrap();
    let clone_dir = index_clone_dir(&cache, "demo");
    assert_eq!(
        gitcache::list_skill_files(&clone_dir, &sha1).unwrap(),
        vec!["skills/demo/SKILL.md".to_string()]
    );

    let sha2 = advance_origin(&origin);
    assert_ne!(sha1, sha2);

    let partial = gitcache::ensure_index_clone(&cache, &repo).await.unwrap();
    assert!(partial, "existing blobless clone remains partial after fetch");
    let sha2_pin = gitcache::resolve_pin(&cache, "demo").await.unwrap();
    assert_eq!(sha2_pin, sha2);

    // Older pin must still be resolvable and enumerable.
    gitcache::ensure_pin_objects(&cache, "demo", &url, &sha1)
        .await
        .unwrap();
    assert_eq!(
        gitcache::list_skill_files(&clone_dir, &sha1).unwrap(),
        vec!["skills/demo/SKILL.md".to_string()]
    );
    assert_eq!(
        gitcache::list_skill_files(&clone_dir, &sha2).unwrap(),
        vec![
            "skills/demo/SKILL.md".to_string(),
            "skills/two/SKILL.md".to_string()
        ]
    );
}

#[tokio::test]
async fn ensure_pin_objects_fetches_missing_tip_sha() {
    let root = tempfile::tempdir().unwrap();
    let (origin, url) = make_origin(root.path(), true);
    let cache = root.path().join("cache");
    let repo = demo_repo(&url);

    gitcache::ensure_index_clone(&cache, &repo).await.unwrap();
    let _sha1 = gitcache::resolve_pin(&cache, "demo").await.unwrap();

    let sha2 = advance_origin(&origin);
    // No fetch yet: ensure_pin_objects must fetch the missing sha itself.
    gitcache::ensure_pin_objects(&cache, "demo", &url, &sha2)
        .await
        .unwrap();
    let clone_dir = index_clone_dir(&cache, "demo");
    assert_eq!(
        gitcache::list_skill_files(&clone_dir, &sha2).unwrap(),
        vec![
            "skills/demo/SKILL.md".to_string(),
            "skills/two/SKILL.md".to_string()
        ]
    );
    // Restored pins are GC-retained like fetch-time pins (spec Q1).
    let ref_sha = run_git(
        &["rev-parse", &format!("refs/skills-bank/pin/{}", sha2)],
        &clone_dir,
    );
    assert_eq!(ref_sha, sha2, "ensure_pin_objects must create the pin ref");

    // Verify-fast path (objects already present): after dropping the ref,
    // a second call must retain it again without fetching anything.
    run_git(
        &["update-ref", "-d", &format!("refs/skills-bank/pin/{}", sha2)],
        &clone_dir,
    );
    gitcache::ensure_pin_objects(&cache, "demo", &url, &sha2)
        .await
        .unwrap();
    let ref_sha = run_git(
        &["rev-parse", &format!("refs/skills-bank/pin/{}", sha2)],
        &clone_dir,
    );
    assert_eq!(ref_sha, sha2, "verify path must retain the pin ref too");
}

#[tokio::test]
async fn list_skill_files_enumerates_and_parses_non_ascii_paths() {
    let root = tempfile::tempdir().unwrap();
    let origin = root.path().join("origin-cafe");
    std::fs::create_dir_all(&origin).unwrap();
    run_git(&["init", "-b", "main"], &origin);
    run_git(&["config", "user.name", "Test User"], &origin);
    run_git(&["config", "user.email", "test@example.com"], &origin);
    run_git(&["config", "uploadpack.allowFilter", "true"], &origin);
    write_file(
        &origin.join("skills/café/SKILL.md"),
        "---\nname: cafe\ndescription: Café skill\n---\n# Café\n",
    );
    run_git(&["add", "."], &origin);
    run_git(&["commit", "-m", "initial"], &origin);
    let url = format!("file://{}", origin.display());

    let cache = root.path().join("cache");
    let repo = Repository {
        name: "cafe-repo".to_string(),
        url,
        branch: None,
    };
    gitcache::ensure_index_clone(&cache, &repo).await.unwrap();
    let sha = gitcache::resolve_pin(&cache, "cafe-repo").await.unwrap();
    let clone_dir = index_clone_dir(&cache, "cafe-repo");

    let files = gitcache::list_skill_files(&clone_dir, &sha).unwrap();
    assert_eq!(files, vec!["skills/café/SKILL.md".to_string()]);

    let mut reader = gitcache::BlobReader::spawn(&clone_dir).unwrap();
    let content = reader.read_skill(&sha, "skills/café/SKILL.md").unwrap();
    let meta = skills_bank::components::aggregator::Aggregator::parse_skill_content(
        &content,
        Path::new("lib/cafe-repo/skills/café/SKILL.md"),
    )
    .unwrap();
    assert_eq!(meta.name, "cafe");
}

#[tokio::test]
async fn blob_reader_skip_errors_keep_stream_aligned() {
    let root = tempfile::tempdir().unwrap();
    let (_origin, url) = make_origin(root.path(), true);
    let cache = root.path().join("cache");
    let repo = demo_repo(&url);

    gitcache::ensure_index_clone(&cache, &repo).await.unwrap();
    let sha = gitcache::resolve_pin(&cache, "demo").await.unwrap();
    let clone_dir = index_clone_dir(&cache, "demo");

    let mut reader = gitcache::BlobReader::spawn(&clone_dir).unwrap();

    // Missing object: skippable, no payload follows the header.
    let err = reader
        .read_skill(&sha, "skills/nope/SKILL.md")
        .unwrap_err();
    assert!(
        matches!(err, BlobReadError::Skippable(_)),
        "missing object should be Skippable, got {err:?}"
    );

    // Non-blob (tree): skippable, payload consumed before the error.
    let err = reader.read_skill(&sha, "skills/demo").unwrap_err();
    assert!(
        matches!(err, BlobReadError::Skippable(_)),
        "non-blob should be Skippable, got {err:?}"
    );

    // Stream stayed aligned across both skips: the real blob still reads.
    let content = reader.read_skill(&sha, "skills/demo/SKILL.md").unwrap();
    assert!(
        content.contains("name: demo"),
        "unexpected blob content: {content:?}"
    );
}

#[test]
fn github_raw_url_formats_https_and_ssh_urls() {
    let sha = "abc123";
    let rel = "skills/demo/SKILL.md";
    let expected = Some(
        "https://raw.githubusercontent.com/Owner/Repo/abc123/skills/demo/SKILL.md".to_string(),
    );
    assert_eq!(
        gitcache::github_raw_url("https://github.com/Owner/Repo.git", sha, rel),
        expected
    );
    assert_eq!(
        gitcache::github_raw_url("https://github.com/Owner/Repo", sha, rel),
        expected
    );
    assert_eq!(
        gitcache::github_raw_url("git@github.com:Owner/Repo.git", sha, rel),
        expected
    );
    assert_eq!(
        gitcache::github_raw_url("git@github.com:Owner/Repo", sha, rel),
        expected
    );
}

#[test]
fn github_raw_url_rejects_non_github_and_malformed() {
    let sha = "abc123";
    let rel = "skills/demo/SKILL.md";
    assert_eq!(
        gitcache::github_raw_url("https://gitlab.com/Owner/Repo.git", sha, rel),
        None
    );
    assert_eq!(
        gitcache::github_raw_url("file:///tmp/origin", sha, rel),
        None
    );
    assert_eq!(gitcache::github_raw_url("not-a-url", sha, rel), None);
    assert_eq!(
        gitcache::github_raw_url("https://github.com/OnlyOwner", sha, rel),
        None
    );
    assert_eq!(
        gitcache::github_raw_url("https://github.com/", sha, rel),
        None
    );
    assert_eq!(
        gitcache::github_raw_url("git@github.com:Owner", sha, rel),
        None
    );
    assert_eq!(gitcache::github_raw_url("", sha, rel), None);
    assert_eq!(
        gitcache::github_raw_url("https://github.com/Owner/Repo/extra", sha, rel),
        None
    );
}

#[test]
fn cache_path_layout_helpers() {
    let cache = Path::new("/tmp/sb-cache");
    assert_eq!(
        index_clone_dir(cache, "demo"),
        PathBuf::from("/tmp/sb-cache/repos/demo")
    );
    assert_eq!(
        materialized_dir(cache, "demo", "abc123", "skills/demo"),
        PathBuf::from("/tmp/sb-cache/materialized/demo@abc123/skills/demo")
    );
    assert_eq!(
        materialized_src_path("demo", "abc123", "skills/demo"),
        "materialized/demo@abc123/skills/demo/SKILL.md"
    );
    assert_eq!(
        materialized_src_path("demo", "abc123", ""),
        "materialized/demo@abc123/SKILL.md"
    );
}
