use skills_bank::components::pinlock::{PinLock, PinnedRepo};
use skills_bank::utils::paths::skills_bank_cache_dir;
use std::path::PathBuf;

#[test]
fn pinlock_roundtrip_and_missing_error() {
    let dir = tempfile::tempdir().unwrap();
    assert!(PinLock::load(dir.path()).is_err());
    let mut lock = PinLock::default();
    lock.upsert(PinnedRepo { name: "demo".into(), url: "https://github.com/a/demo.git".into(),
        branch: None, sha: "abc123".into(), partial: true });
    lock.save(dir.path()).unwrap();
    let loaded = PinLock::load(dir.path()).unwrap();
    assert_eq!(loaded.get("demo").unwrap().sha, "abc123");
    assert!(dir.path().join(".skills-bank.lock.json").exists());
}

#[test]
fn cache_dir_env_override_wins() {
    std::env::set_var("SKILLS_BANK_CACHE_DIR", "/tmp/sb-cache-test");
    assert_eq!(skills_bank_cache_dir(), PathBuf::from("/tmp/sb-cache-test"));
    std::env::remove_var("SKILLS_BANK_CACHE_DIR");
}
