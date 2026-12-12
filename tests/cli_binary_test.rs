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
fn test_doctor_command_executes() {
    let mut cmd = Command::cargo_bin("skills-bank").expect("binary exists");
    cmd.current_dir(repo_root());
    cmd.arg("doctor");
    cmd.assert().success();
}
