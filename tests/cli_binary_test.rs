use assert_cmd::Command;
use predicates::str::contains;
use std::path::PathBuf;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

#[test]
fn test_help_includes_release_gate() {
    let mut cmd = Command::cargo_bin("skills-bank").expect("binary exists");
    cmd.current_dir(repo_root());
    cmd.arg("--help");
    let output = cmd.output().expect("help runs");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("release-gate"), "help should mention release-gate: {stdout}");
    assert!(
        !stdout.contains("production readiness"),
        "help must not claim production readiness: {stdout}"
    );
}

#[test]
fn test_unknown_command_fails() {
    let mut cmd = Command::cargo_bin("skills-bank").expect("binary exists");
    cmd.current_dir(repo_root());
    cmd.arg("definitely-not-a-command");
    cmd.assert()
        .failure()
        .stderr(contains("Unknown command"));
}

#[test]
fn test_materialize_rejects_empty_routing_value() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let mut cmd = Command::cargo_bin("skills-bank").expect("binary exists");
    cmd.current_dir(dir.path());
    cmd.env("SKILLS_BANK_CACHE_DIR", &cache);
    cmd.args(["materialize", "--routing=", "demo"]);
    let output = cmd.output().expect("materialize runs");
    assert!(!output.status.success(), "empty --routing= must fail");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Usage: skills-bank materialize"), "loud usage error expected: {stderr}");
    assert!(!cache.exists(), "parser rejection must not write to the cache");
}

#[test]
fn test_materialize_rejects_flag_like_routing_value() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let mut cmd = Command::cargo_bin("skills-bank").expect("binary exists");
    cmd.current_dir(dir.path());
    cmd.env("SKILLS_BANK_CACHE_DIR", &cache);
    cmd.args(["materialize", "--routing", "--all", "demo"]);
    let output = cmd.output().expect("materialize runs");
    assert!(!output.status.success(), "flag-like --routing value must fail");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Usage: skills-bank materialize"), "loud usage error expected: {stderr}");
    assert!(!cache.exists(), "parser rejection must not write to the cache");
}

#[test]
fn test_materialize_rejects_all_with_skill_ids() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let mut cmd = Command::cargo_bin("skills-bank").expect("binary exists");
    cmd.current_dir(dir.path());
    cmd.env("SKILLS_BANK_CACHE_DIR", &cache);
    cmd.args(["materialize", "--all", "demo"]);
    let output = cmd.output().expect("materialize runs");
    assert!(!output.status.success(), "--all with skill ids must fail");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("Usage: skills-bank materialize"), "loud usage error expected: {stderr}");
    assert!(!cache.exists(), "parser rejection must not write to the cache");
}

#[test]
fn test_doctor_exit_status_matches_health_score() {
    let mut cmd = Command::cargo_bin("skills-bank").expect("binary exists");
    cmd.current_dir(repo_root());
    cmd.arg("doctor");
    let output = cmd.output().expect("doctor runs");
    // The diagnostics report is written to stderr.
    let stderr = String::from_utf8_lossy(&output.stderr);
    let health_score: u32 = stderr
        .split("Health Score:** ")
        .nth(1)
        .and_then(|rest| rest.split('%').next())
        .and_then(|score| score.trim().parse().ok())
        .expect("doctor reports a health score");
    assert_eq!(
        output.status.success(),
        health_score == 100,
        "doctor exit status must match health score {health_score}%: {stderr}"
    );
}
