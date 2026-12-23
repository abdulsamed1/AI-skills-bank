use skills_bank::components::native_pipeline::{sync_output_to_targets, NativeSyncMode};
use skills_bank::components::syncer::Syncer;
use skills_bank::utils::paths::skills_bank_cache_dir;
use skills_bank::utils::progress::ProgressManager;
use skills_bank::utils::theme::Theme;
use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use tempfile::tempdir;

/// Serializes this test's HOME / cache-dir env mutation (process-global).
static SYNC_ENV_LOCK: Mutex<()> = Mutex::new(());

struct SyncEnvGuard {
    _lock: MutexGuard<'static, ()>,
    home: Option<OsString>,
    cache: Option<OsString>,
}

impl SyncEnvGuard {
    fn set(home: &Path, cache: &Path) -> Self {
        let lock = SYNC_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let guard = Self {
            _lock: lock,
            home: env::var_os("HOME"),
            cache: env::var_os("SKILLS_BANK_CACHE_DIR"),
        };
        env::set_var("HOME", home);
        env::set_var("SKILLS_BANK_CACHE_DIR", cache);
        guard
    }
}

impl Drop for SyncEnvGuard {
    fn drop(&mut self) {
        match &self.home {
            Some(v) => env::set_var("HOME", v),
            None => env::remove_var("HOME"),
        }
        match &self.cache {
            Some(v) => env::set_var("SKILLS_BANK_CACHE_DIR", v),
            None => env::remove_var("SKILLS_BANK_CACHE_DIR"),
        }
    }
}

#[tokio::test]
async fn test_sync_logic() -> Result<(), Box<dyn std::error::Error>> {
    let src_root = tempdir()?;
    let dest_root = tempdir()?;

    // Create a mock skill directory
    let skill_dir = src_root.path().join("my-skill");
    fs::create_dir_all(&skill_dir)?;
    fs::write(skill_dir.join("SKILL.md"), "test skill")?;

    // Create a non-skill directory
    let other_dir = src_root.path().join("other");
    fs::create_dir_all(&other_dir)?;
    fs::write(other_dir.join("README.md"), "not a skill")?;

    // Initialize Syncer
    let progress = Arc::new(ProgressManager::new(false, false, Arc::new(Theme::new()), None));
    let syncer = Syncer::new(progress);

    // Change current directory to include lib/ (we'd need to mock the path in Syncer)
    // Actually, let's modify Syncer to accept src_path if needed, or just rely on manual verification for now.
    // Wait, Syncer uses Path::new("src"). Let's try to create a "src" folder in the current dir for the test.

    let current_dir = std::env::current_dir()?;
    let test_src = current_dir.join("src");
    if !test_src.exists() {
        fs::create_dir_all(&test_src)?;
    }

    let test_skill = test_src.join("test-sync-skill");
    fs::create_dir_all(&test_skill)?;
    fs::write(test_skill.join("SKILL.md"), "test")?;

    let dest_path = dest_root.path().to_str().unwrap().to_string();
    let result = syncer.sync(Some(dest_path), false, false).await;

    assert!(result.is_ok());
    assert!(dest_root.path().join("test-sync-skill").exists());
    assert!(dest_root
        .path()
        .join("test-sync-skill")
        .join("SKILL.md")
        .exists());

    // Cleanup
    fs::remove_dir_all(test_skill)?;

    Ok(())
}

#[test]
fn sync_rewrite_accepts_materialized_and_absolute_cache_paths()
-> Result<(), Box<dyn std::error::Error>> {
    let root = tempdir()?;
    let cache = root.path().join("cache");
    fs::create_dir_all(&cache)?;
    // HOME=root makes the target a "global" target so the absolute
    // routing rewrite fires in sync_output_to_targets.
    let _guard = SyncEnvGuard::set(root.path(), &cache);
    let cache_dir = skills_bank_cache_dir();
    let root_str = root.path().to_string_lossy().replace('\\', "/");
    let cache_str = cache_dir.to_string_lossy().replace('\\', "/");
    let abs_cache_src =
        format!("{}/materialized/demo-repo@abc123/skills/demo/SKILL.md", cache_str);

    let source = root.path().join("skills-aggregated");
    let routing_dir = source.join("business").join("general");
    fs::create_dir_all(&routing_dir)?;
    let routing = format!(
        "skill_id,description,src_path,src_url,commit\n\
         demo,Demo skill,materialized/demo-repo@abc123/skills/demo/SKILL.md,https://raw.githubusercontent.com/Owner/Repo/abc123/skills/demo/SKILL.md,abc123\n\
         local1,Local skill,src/local1/SKILL.md,,\n\
         old1,Old skill,lib/old-repo/skills/old1/SKILL.md,,\n\
         abs1,Abs skill,{abs_cache_src},,abc123\n"
    );
    fs::write(routing_dir.join("routing.csv"), routing)?;

    // Legacy 3-column routing files still parse and rewrite (new columns
    // default to empty).
    let legacy_dir = source.join("business").join("legacy");
    fs::create_dir_all(&legacy_dir)?;
    fs::write(
        legacy_dir.join("routing.csv"),
        "skill_id,description,src_path\nold2,Old two,src/old2/SKILL.md\n",
    )?;

    let target = root.path().join("target").join("skills");
    sync_output_to_targets(&source, &[target.clone()], NativeSyncMode::Copy)?;

    let rewritten =
        fs::read_to_string(target.join("business").join("general").join("routing.csv"))?;
    let header = rewritten.lines().next().unwrap_or_default();
    assert_eq!(header, "skill_id,description,src_path,src_url,commit");

    // Materialized cache-relative rows rewrite to the absolute cache path;
    // src_url/commit pass through untouched.
    assert!(
        rewritten.contains(&format!(
            "{}/materialized/demo-repo@abc123/skills/demo/SKILL.md,https://raw.githubusercontent.com/Owner/Repo/abc123/skills/demo/SKILL.md,abc123",
            cache_str
        )),
        "materialized row must rewrite to absolute cache path with src_url untouched:\n{rewritten}"
    );
    assert!(
        !rewritten.contains(",materialized/demo-repo@"),
        "cache-relative materialized src_path must not remain:\n{rewritten}"
    );
    assert!(
        !rewritten.contains(&format!("{}/materialized/demo-repo@", root_str)),
        "materialized row must not be rewritten under the repo root:\n{rewritten}"
    );

    // Absolute-under-cache rows pass through unchanged.
    assert!(
        rewritten.contains(&abs_cache_src),
        "absolute-under-cache row must pass through:\n{rewritten}"
    );

    // Local src/ and legacy lib/ rows still rewrite to repo-root absolute.
    assert!(
        rewritten.contains(&format!("{}/src/local1/SKILL.md", root_str)),
        "src/ row must rewrite to repo-root absolute:\n{rewritten}"
    );
    assert!(
        rewritten.contains(&format!("{}/lib/old-repo/skills/old1/SKILL.md", root_str)),
        "lib/ row must rewrite to repo-root absolute:\n{rewritten}"
    );

    let legacy = fs::read_to_string(
        target
            .join("business")
            .join("legacy")
            .join("routing.csv"),
    )?;
    assert_eq!(
        legacy.lines().next().unwrap_or_default(),
        "skill_id,description,src_path,src_url,commit"
    );
    assert!(
        legacy.contains(&format!("{}/src/old2/SKILL.md,,", root_str)),
        "legacy row must rewrite with empty url/commit:\n{legacy}"
    );

    Ok(())
}
