//! End-to-end: `file://` origins -> fetch into the shared blobless cache ->
//! aggregate from pinned trees -> materialize from a copied routing.csv in
//! another directory -> doctor -> failed aggregate keeps last good output.

use assert_cmd::Command;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command as StdCommand, Stdio};

fn run_git(args: &[&str], cwd: &Path) -> String {
    let output = StdCommand::new("git")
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

struct SkillSpec {
    rel_dir: &'static str,
    name: &'static str,
    description: &'static str,
    aux_rel: &'static str,
    aux_content: &'static str,
}

/// Fixture origin repo with the given skills (frontmatter + one aux file
/// each). Returns (origin dir, file:// url, HEAD sha).
fn make_origin(root: &Path, dir_name: &str, skills: &[SkillSpec]) -> (PathBuf, String, String) {
    let origin = root.join(dir_name);
    fs::create_dir_all(&origin).unwrap();
    run_git(&["init", "-b", "main"], &origin);
    run_git(&["config", "user.name", "Test User"], &origin);
    run_git(&["config", "user.email", "test@example.com"], &origin);
    run_git(&["config", "uploadpack.allowFilter", "true"], &origin);
    for skill in skills {
        let skill_md = format!(
            "---\nname: {}\ndescription: {}\n---\n# {}\n",
            skill.name, skill.description, skill.name
        );
        write_file(&origin.join(skill.rel_dir).join("SKILL.md"), &skill_md);
        write_file(&origin.join(skill.rel_dir).join(skill.aux_rel), skill.aux_content);
    }
    run_git(&["add", "."], &origin);
    run_git(&["commit", "-m", "initial"], &origin);
    let sha = run_git(&["rev-parse", "HEAD"], &origin);
    let url = format!("file://{}", origin.display());
    (origin, url, sha)
}

/// Recursively collect entries named `name`; never recurses into symlinks.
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
        let is_link = fs::symlink_metadata(&path)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false);
        if !is_link && path.is_dir() {
            collect_named(&path, name, out);
        }
    }
}

/// Find the skill symlink for `skill_name` anywhere under `root`.
fn find_skill_symlink(root: &Path, skill_name: &str) -> PathBuf {
    let mut candidates = Vec::new();
    collect_named(root, skill_name, &mut candidates);
    candidates
        .into_iter()
        .find(|p| {
            fs::symlink_metadata(p)
                .map(|m| m.file_type().is_symlink())
                .unwrap_or(false)
        })
        .unwrap_or_else(|| panic!("no {skill_name} symlink under {}", root.display()))
}

fn binary_cmd(cwd: &Path, cache: &Path) -> Command {
    let mut cmd = Command::cargo_bin("skills-bank").expect("binary exists");
    cmd.current_dir(cwd);
    cmd.env("SKILLS_BANK_CACHE_DIR", cache);
    // Deterministic keyword classification (no provider/network needed).
    cmd.env("LLM_ENABLED", "false");
    cmd
}

#[test]
fn remote_cache_pipeline_end_to_end() {
    let root = tempfile::tempdir().unwrap();
    let base = root.path();

    // Two origins: alpha-repo has 1 skill, beta-repo has 2 skills.
    let (alpha_origin, alpha_url, alpha_sha) = make_origin(
        &base.join("origins"),
        "alpha-origin",
        &[SkillSpec {
            rel_dir: "skills/alpha",
            name: "alpha-skill",
            description: "Alpha demo skill",
            aux_rel: "scripts/run.sh",
            aux_content: "#!/bin/sh\necho alpha\n",
        }],
    );
    let (beta_origin, beta_url, beta_sha) = make_origin(
        &base.join("origins"),
        "beta-origin",
        &[
            SkillSpec {
                rel_dir: "skills/beta",
                name: "beta-skill",
                description: "Beta demo skill",
                aux_rel: "scripts/run.sh",
                aux_content: "#!/bin/sh\necho beta\n",
            },
            SkillSpec {
                rel_dir: "skills/gamma",
                name: "gamma-skill",
                description: "Gamma demo skill",
                aux_rel: "notes.txt",
                aux_content: "gamma notes\n",
            },
        ],
    );

    // Fixture project: minimal repo root (discovery needs src/ + a
    // Cargo.toml declaring skills-bank) plus a config with the 2 origins.
    let project = base.join("project");
    let cache = base.join("cache");
    fs::create_dir_all(project.join("src")).unwrap();
    write_file(
        &project.join("Cargo.toml"),
        "[package]\nname = \"skills-bank\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    let config = serde_json::json!({
        "version": 1,
        "repo_root": ".",
        "workspace_root": ".",
        "sync_scope": "local",
        "tools": [],
        "repositories": [
            { "name": "alpha-repo", "url": alpha_url, "branch": null },
            { "name": "beta-repo", "url": beta_url, "branch": null },
        ],
    });
    write_file(
        &project.join("config.json"),
        &serde_json::to_string_pretty(&config).unwrap(),
    );

    // 1. fetch -> cache clones + pin lock, and no project-local lib/.
    binary_cmd(&project, &cache)
        .arg("fetch")
        .assert()
        .success();
    for repo in ["alpha-repo", "beta-repo"] {
        let clone_dir = cache.join("repos").join(repo);
        assert!(
            clone_dir.join(".git").exists(),
            "index clone for {repo} under cache: {}",
            clone_dir.display()
        );
    }
    assert!(
        !project.join("lib").exists(),
        "fetch must not create a project-local lib/"
    );
    let lock: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(project.join(".skills-bank.lock.json")).unwrap())
            .expect("pin lock is valid JSON");
    let repos = lock.get("repos").and_then(|r| r.as_object()).expect("lock repos");
    assert_eq!(repos.len(), 2, "pin lock must hold both repos: {lock}");
    for (name, expected_sha) in [("alpha-repo", &alpha_sha), ("beta-repo", &beta_sha)] {
        let sha = repos
            .get(name)
            .and_then(|r| r.get("sha"))
            .and_then(|v| v.as_str())
            .unwrap_or_else(|| panic!("pin lock entry for {name} with a sha: {lock}"));
        assert_eq!(sha, expected_sha.as_str(), "pinned sha for {name}");
        assert_eq!(sha.len(), 40, "sha must be 40 chars: {sha}");
        assert!(
            sha.chars().all(|c| c.is_ascii_hexdigit()),
            "sha must be hex: {sha}"
        );
    }

    // 2. aggregate -> routing with materialized src_path + pinned commit,
    //    skill symlink dangling into the (not yet materialized) cache.
    binary_cmd(&project, &cache)
        .arg("aggregate")
        .assert()
        .success();
    let output = project.join("skills-aggregated");
    assert!(output.join("AGENTS.md").is_file(), "master router generated");
    assert!(!project.join("lib").exists(), "aggregate must not create lib/");

    let mut routing_files = Vec::new();
    collect_named(&output, "routing.csv", &mut routing_files);
    assert!(!routing_files.is_empty(), "routing.csv files generated");

    // (skill_id, repo, sha, routing file) rows of interest.
    let mut alpha_routing: Option<PathBuf> = None;
    let mut saw_beta_row = false;
    let mut saw_gamma_row = false;
    for file in &routing_files {
        let csv = fs::read_to_string(file).unwrap();
        let header = csv.lines().next().unwrap_or_default();
        assert_eq!(
            header, "skill_id,description,src_path,src_url,commit",
            "5-column routing schema in {}",
            file.display()
        );
        for line in csv.lines().skip(1) {
            if line.trim().is_empty() {
                continue;
            }
            let fields: Vec<&str> = line.split(',').collect();
            assert_eq!(fields.len(), 5, "routing row has 5 fields: {line}");
            match fields[0] {
                "alpha-skill" => {
                    assert!(
                        fields[2].contains(&format!("materialized/alpha-repo@{}/", alpha_sha)),
                        "alpha src_path is cache-relative materialized: {line}"
                    );
                    assert_eq!(fields[4], alpha_sha, "alpha commit column: {line}");
                    alpha_routing = Some(file.clone());
                }
                "beta-skill" => {
                    assert!(
                        fields[2].contains(&format!("materialized/beta-repo@{}/", beta_sha)),
                        "beta src_path is cache-relative materialized: {line}"
                    );
                    assert_eq!(fields[4], beta_sha, "beta commit column: {line}");
                    saw_beta_row = true;
                }
                "gamma-skill" => {
                    assert!(
                        fields[2].contains(&format!("materialized/beta-repo@{}/", beta_sha)),
                        "gamma src_path is cache-relative materialized: {line}"
                    );
                    assert_eq!(fields[4], beta_sha, "gamma commit column: {line}");
                    saw_gamma_row = true;
                }
                _ => {}
            }
        }
    }
    let alpha_routing = alpha_routing.expect("routing row for alpha-skill");
    assert!(saw_beta_row, "routing row for beta-skill");
    assert!(saw_gamma_row, "routing row for gamma-skill (beta-repo's 2nd skill)");

    let alpha_link = find_skill_symlink(&output, "alpha-skill");
    let link_target = fs::read_link(&alpha_link).unwrap();
    let target_str = link_target.to_string_lossy().replace('\\', "/");
    assert!(
        target_str.contains(&format!("materialized/alpha-repo@{}/skills/alpha", alpha_sha)),
        "symlink points into cache materialized dir: {target_str}"
    );
    assert!(
        !alpha_link.exists(),
        "skill symlink dangles before materialize: {} -> {}",
        alpha_link.display(),
        link_target.display()
    );

    // 3. Copy one routing.csv elsewhere (simulating a synced copy) and
    //    materialize from there; the step-2 symlink now resolves.
    let synced = base.join("synced-copy");
    fs::create_dir_all(&synced).unwrap();
    let copied_routing = synced.join("routing.csv");
    fs::copy(&alpha_routing, &copied_routing).unwrap();

    let mat_output = binary_cmd(&synced, &cache)
        .args(["materialize", "--routing"])
        .arg(&copied_routing)
        .arg("alpha-skill")
        .output()
        .expect("materialize runs");
    assert!(
        mat_output.status.success(),
        "materialize from copied routing succeeds: {}",
        String::from_utf8_lossy(&mat_output.stderr)
    );
    let mat_stdout = String::from_utf8_lossy(&mat_output.stdout);
    assert!(
        mat_stdout.contains(&format!("materialized/alpha-repo@{}/skills/alpha", alpha_sha)),
        "materialize prints the materialized path: {mat_stdout}"
    );

    let materialized = cache
        .join("materialized")
        .join(format!("alpha-repo@{}", alpha_sha))
        .join("skills/alpha");
    assert!(materialized.join("SKILL.md").is_file(), "materialized SKILL.md");
    assert!(
        materialized.join("scripts/run.sh").is_file(),
        "aux file materialized under cache: {}",
        materialized.display()
    );
    assert!(
        alpha_link.exists() && alpha_link.join("SKILL.md").is_file(),
        "step-2 symlink now resolves through materialize"
    );
    assert!(
        alpha_link.join("scripts/run.sh").is_file(),
        "aux file reachable through the resolved skill symlink"
    );

    // 4. doctor -> exit 0 on the freshly aggregated tree.
    binary_cmd(&project, &cache)
        .arg("doctor")
        .assert()
        .success();

    // 5. Second aggregate must fail without touching the published output.
    //    Blobs/commits already in the cache would let a plain origin
    //    deletion succeed offline, so (as in Task 5's pipeline test) the
    //    pin itself is made unfetchable and both origins are deleted:
    //    the systemic failure must abort before staged publish.
    let agents_before = fs::read_to_string(output.join("AGENTS.md")).unwrap();
    let routing_before = fs::read_to_string(&alpha_routing).unwrap();

    let mut lock_value: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(project.join(".skills-bank.lock.json")).unwrap(),
    )
    .unwrap();
    lock_value["repos"]["alpha-repo"]["sha"] = serde_json::Value::String("0".repeat(40));
    write_file(
        &project.join(".skills-bank.lock.json"),
        &serde_json::to_string_pretty(&lock_value).unwrap(),
    );
    fs::remove_dir_all(&alpha_origin).unwrap();
    fs::remove_dir_all(&beta_origin).unwrap();

    binary_cmd(&project, &cache)
        .arg("aggregate")
        .assert()
        .failure();

    assert_eq!(
        fs::read_to_string(output.join("AGENTS.md")).unwrap(),
        agents_before,
        "published output intact after failed aggregate"
    );
    assert_eq!(
        fs::read_to_string(&alpha_routing).unwrap(),
        routing_before,
        "routing.csv intact after failed aggregate"
    );
    let leftovers: Vec<PathBuf> = fs::read_dir(&project)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().contains(".stage-"))
                .unwrap_or(false)
        })
        .collect();
    assert!(leftovers.is_empty(), "no staging leftovers: {leftovers:?}");
    assert!(!project.join("lib").exists(), "failed aggregate creates no lib/");
}
