use skills_bank::components::pinlock::{PinLock, PinnedRepo, PIN_LOCK_FILE_NAME};
use skills_bank::error::SkillManageError;
use skills_bank::utils::paths::skills_bank_cache_dir;
use std::path::PathBuf;

#[test]
fn pinlock_roundtrip_and_missing_error() {
    let dir = tempfile::tempdir().unwrap();
    assert!(PinLock::load(dir.path()).is_err());
    let mut lock = PinLock::default();
    lock.upsert(PinnedRepo { name: "demo".into(), url: "https://github.com/a/demo.git".into(),
        branch: None, sha: "abc123".into(), partial: true }).unwrap();
    lock.save(dir.path()).unwrap();
    let loaded = PinLock::load(dir.path()).unwrap();
    assert_eq!(loaded.get("demo").unwrap().sha, "abc123");
    assert!(dir.path().join(".skills-bank.lock.json").exists());
}

#[test]
fn pinlock_corrupt_file_is_config_error() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(PIN_LOCK_FILE_NAME), "{not valid json").unwrap();
    match PinLock::load(dir.path()).unwrap_err() {
        SkillManageError::ConfigError(msg) => {
            assert!(msg.contains("Failed to parse pin lock"), "unexpected message: {msg}");
        }
        other => panic!("expected ConfigError, got {other:?}"),
    }
}

#[test]
fn pinlock_rejects_traversal_repo_names() {
    let dir = tempfile::tempdir().unwrap();
    // Tampered lock file with a traversal key must fail to load.
    std::fs::write(
        dir.path().join(PIN_LOCK_FILE_NAME),
        r#"{"version":1,"repos":{"../x":{"name":"../x","url":"https://example.com/x.git","branch":null,"sha":"abc123","partial":true}}}"#,
    )
    .unwrap();
    assert!(PinLock::load(dir.path()).is_err());

    // Upsert of a traversal name is rejected and not inserted.
    let mut lock = PinLock::default();
    assert!(lock
        .upsert(PinnedRepo {
            name: "../x".into(),
            url: "https://example.com/x.git".into(),
            branch: None,
            sha: "abc123".into(),
            partial: true,
        })
        .is_err());
    assert!(lock.get("../x").is_none());
}

#[test]
fn cache_dir_env_override_wins() {
    std::env::set_var("SKILLS_BANK_CACHE_DIR", "/tmp/sb-cache-test");
    assert_eq!(skills_bank_cache_dir(), PathBuf::from("/tmp/sb-cache-test"));
    std::env::remove_var("SKILLS_BANK_CACHE_DIR");
}
