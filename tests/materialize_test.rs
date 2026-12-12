use skills_bank::components::gitcache;
use skills_bank::components::manifest::Repository;
use skills_bank::components::materialize::{materialize_from_routing, materialize_skill};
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

/// Fixture origin: `skills/demo/{SKILL.md, scripts/run.sh}`, one commit.
fn make_origin(root: &Path) -> (PathBuf, String, String) {
    let origin = root.join("origin");
    std::fs::create_dir_all(&origin).unwrap();
    run_git(&["init", "-b", "main"], &origin);
    run_git(&["config", "user.name", "Test User"], &origin);
    run_git(&["config", "user.email", "test@example.com"], &origin);
    run_git(&["config", "uploadpack.allowFilter", "true"], &origin);
    write_file(&origin.join("skills/demo/SKILL.md"), DEMO_SKILL);
    write_file(&origin.join("skills/demo/scripts/run.sh"), "#!/bin/sh\necho demo\n");
    run_git(&["add", "."], &origin);
    run_git(&["commit", "-m", "initial"], &origin);
    let sha = run_git(&["rev-parse", "HEAD"], &origin);
    let url = format!("file://{}", origin.display());
    (origin, url, sha)
}

fn block_on<F, T>(fut: F) -> T
where
    F: std::future::Future<Output = T>,
{
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(fut)
}

/// Blobless cache clone of the fixture origin; returns (cache, url, pin sha).
fn setup_cache(root: &Path) -> (PathBuf, String, String) {
    let (_origin, url, _origin_sha) = make_origin(root);
    let cache = root.join("cache");
    let repo = Repository {
        name: "demo-repo".to_string(),
        url: url.clone(),
        branch: None,
    };
    let sha = block_on(async {
        gitcache::ensure_index_clone(&cache, &repo).await.unwrap();
        gitcache::resolve_pin(&cache, "demo-repo").await.unwrap()
    });
    (cache, url, sha)
}

#[test]
fn materialize_extracts_skill_with_aux_files_and_is_idempotent() {
    let root = tempfile::tempdir().unwrap();
    let (cache, _url, sha) = setup_cache(root.path());

    let dest = materialize_skill(&cache, "demo-repo", &sha, "skills/demo").unwrap();
    assert!(dest.join("SKILL.md").exists());
    assert!(dest.join("scripts/run.sh").exists());
    assert_eq!(
        std::fs::read_to_string(dest.join(".skills-bank-materialized"))
            .unwrap()
            .trim(),
        sha
    );

    let mtime = std::fs::metadata(dest.join("SKILL.md"))
        .unwrap()
        .modified()
        .unwrap();
    let dest2 = materialize_skill(&cache, "demo-repo", &sha, "skills/demo").unwrap();
    assert_eq!(dest, dest2);
    assert_eq!(
        mtime,
        std::fs::metadata(dest.join("SKILL.md"))
            .unwrap()
            .modified()
            .unwrap()
    );
}

#[test]
fn materialize_old_schema_routing_gives_migration_error() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let old_csv = root.path().join("routing.csv");
    write_file(
        &old_csv,
        "skill_id,description,src_path\ndemo,Demo skill,lib/demo-repo/skills/demo/SKILL.md\n",
    );

    let err = materialize_from_routing(&old_csv, "demo", &cache).unwrap_err();
    assert!(err.to_string().contains("old schema"), "{err}");
}

#[test]
fn materialize_from_routing_bootstraps_missing_clone_from_src_url() {
    let root = tempfile::tempdir().unwrap();
    let (_origin, url, sha) = make_origin(root.path());
    let cache = root.path().join("cache"); // no index clone yet
    let routing = root.path().join("routing.csv");
    write_file(
        &routing,
        &format!(
            "skill_id,description,src_path,src_url,commit\ndemo,Demo skill,materialized/demo-repo@{}/skills/demo/SKILL.md,{},{}\n",
            sha, url, sha
        ),
    );

    let dest = materialize_from_routing(&routing, "demo", &cache).unwrap();
    assert!(dest.join("SKILL.md").exists());
    assert!(dest.join("scripts/run.sh").exists());
    assert_eq!(
        std::fs::read_to_string(dest.join(".skills-bank-materialized"))
            .unwrap()
            .trim(),
        sha
    );
    assert!(gitcache::index_clone_dir(&cache, "demo-repo")
        .join(".git")
        .exists());
}

#[test]
fn materialize_from_routing_local_row_returns_src_parent() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let skill_file = root.path().join("src/demo/SKILL.md");
    write_file(&skill_file, DEMO_SKILL);
    let routing = root.path().join("routing.csv");
    write_file(
        &routing,
        &format!(
            "skill_id,description,src_path,src_url,commit\ndemo,Demo skill,{}/src/demo/SKILL.md,,\n",
            root.path().display()
        ),
    );

    let dest = materialize_from_routing(&routing, "demo", &cache).unwrap();
    assert_eq!(dest, root.path().join("src/demo"));
}

#[test]
fn materialize_from_routing_not_found_and_missing_clone_errors() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let fake_sha = "0".repeat(40);
    let routing = root.path().join("routing.csv");
    write_file(
        &routing,
        &format!(
            "skill_id,description,src_path,src_url,commit\ndemo,Demo skill,materialized/demo-repo@{}/skills/demo/SKILL.md,,{}\n",
            fake_sha, fake_sha
        ),
    );

    let err = materialize_from_routing(&routing, "nope", &cache).unwrap_err();
    assert!(err.to_string().contains("searched 1"), "{err}");

    // Remote row, no clone in cache, empty src_url: nothing to bootstrap from.
    let err = materialize_from_routing(&routing, "demo", &cache).unwrap_err();
    assert!(
        err.to_string()
            .contains("run 'skills-bank fetch' in the skills-bank project"),
        "{err}"
    );
}
