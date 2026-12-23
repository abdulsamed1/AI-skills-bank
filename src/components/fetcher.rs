use crate::components::gitcache;
use crate::components::manifest::{validate_repo_name, RepoManifest, Repository};
use crate::components::pinlock::{PinLock, PinnedRepo, PIN_LOCK_FILE_NAME};
use crate::components::CommandResult;
use crate::error::SkillManageError;
use crate::utils::atomicity::write_file_atomic;
use crate::utils::paths::skills_bank_cache_dir;
use crate::utils::progress::ProgressManager;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tokio::sync::Semaphore;

pub struct Fetcher {
    pub manifest: Option<RepoManifest>,
    pub progress: Arc<ProgressManager>,
    pub cache_dir: PathBuf,
    pub pin_lock_path: Option<PathBuf>,
    /// Prune pin-lock entries whose names are not in this fetch's
    /// manifest. Only safe (and only enabled by `main`) for FULL fetches
    /// driven by the complete `config.json` manifest: the `add-repo`
    /// single-repo manifest path must leave other repos' pins untouched,
    /// so it keeps this `false` (the default).
    pub prune_stale_pins: bool,
}

impl Fetcher {
    pub fn new(progress: Arc<ProgressManager>) -> Self {
        Self {
            manifest: None,
            progress,
            cache_dir: skills_bank_cache_dir(),
            pin_lock_path: None,
            prune_stale_pins: false,
        }
    }

    pub fn with_manifest(manifest: RepoManifest, progress: Arc<ProgressManager>) -> Self {
        Self {
            manifest: Some(manifest),
            progress,
            cache_dir: skills_bank_cache_dir(),
            pin_lock_path: None,
            prune_stale_pins: false,
        }
    }

    pub fn with_cache(
        progress: Arc<ProgressManager>,
        cache_dir: PathBuf,
        pin_lock_path: Option<PathBuf>,
    ) -> Self {
        Self {
            manifest: None,
            progress,
            cache_dir,
            pin_lock_path,
            prune_stale_pins: false,
        }
    }

    /// Resolve the pin-lock file path and its project-root directory.
    ///
    /// `pin_lock_path` normally points at the lock file itself
    /// (`<project_root>/.skills-bank.lock.json`); a directory or
    /// extension-less path is treated as the project root.
    fn pin_lock_root_and_file(&self) -> Option<(PathBuf, PathBuf)> {
        let path = self.pin_lock_path.as_ref()?;
        let is_file_name = path
            .file_name()
            .map(|n| n == PIN_LOCK_FILE_NAME)
            .unwrap_or(false);
        if is_file_name || (path.extension().is_some() && !path.is_dir()) {
            let root = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .map(Path::to_path_buf)
                .unwrap_or_else(|| PathBuf::from("."));
            Some((root, path.clone()))
        } else {
            Some((path.clone(), path.join(PIN_LOCK_FILE_NAME)))
        }
    }

    fn load_pin_lock(&self) -> Result<Option<PinLock>, SkillManageError> {
        let Some((root, file)) = self.pin_lock_root_and_file() else {
            return Ok(None);
        };
        if !file.exists() {
            return Ok(Some(PinLock::default()));
        }
        if file == root.join(PIN_LOCK_FILE_NAME) {
            return Ok(Some(PinLock::load(&root)?));
        }
        let content = std::fs::read_to_string(&file)?;
        let lock: PinLock = serde_json::from_str(&content).map_err(|e| {
            SkillManageError::ConfigError(format!(
                "Failed to parse pin lock at {}: {}",
                file.display(),
                e
            ))
        })?;
        Ok(Some(lock))
    }

    fn save_pin_lock(&self, lock: &PinLock) -> Result<(), SkillManageError> {
        let Some((root, file)) = self.pin_lock_root_and_file() else {
            return Ok(());
        };
        if file == root.join(PIN_LOCK_FILE_NAME) {
            if let Some(parent) = file.parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent)?;
                }
            }
            return lock.save(&root);
        }
        if let Some(parent) = file.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let data = serde_json::to_string_pretty(lock)
            .map_err(|e| SkillManageError::ConfigError(format!("Failed to serialize JSON: {}", e)))?;
        write_file_atomic(&file, data.as_bytes())
    }

    async fn run_git_command_output(args: &[&str], cwd: &Path) -> Result<String, SkillManageError> {
        let output = tokio::process::Command::new("git")
            .args(args)
            .current_dir(cwd)
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(std::process::Stdio::null())
            .output()
            .await?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(SkillManageError::GitError(stderr.trim().to_string()));
        }

        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }

    pub fn normalize_repo_url(url: &str) -> String {
        let mut normalized = url.trim().to_ascii_lowercase();
        normalized = normalized.trim_end_matches('/').to_string();
        normalized = normalized.trim_end_matches(".git").to_string();
        normalized
    }

    pub fn dedupe_manifest_repositories(manifest: &RepoManifest) -> Vec<Repository> {
        let mut seen_names = HashSet::new();
        let mut seen_urls = HashSet::new();
        let mut out = Vec::new();

        for repo in &manifest.repositories {
            let name_key = repo.name.trim().to_ascii_lowercase();
            if !seen_names.insert(name_key) {
                continue;
            }

            let url_key = Self::normalize_repo_url(&repo.url);
            if !seen_urls.insert(url_key) {
                continue;
            }

            out.push(repo.clone());
        }

        out
    }

    /// Fetch all repositories in the manifest into the shared cache and
    /// (unless `dry_run` or no `pin_lock_path` is configured) write their
    /// pinned SHAs to the pin lock.
    pub async fn fetch(&self, dry_run: bool) -> Result<CommandResult, SkillManageError> {
        let manifest = self.manifest.as_ref().ok_or_else(|| {
            SkillManageError::ConfigError("No manifest loaded for fetcher".to_string())
        })?;
        // Ingestion guard: manifests built in-memory (e.g. from
        // `config.json` via `prepare_manifest`) bypass `RepoManifest::load`,
        // so validate names here before any repo name reaches a cache path
        // or the destructive clone-cleanup in `gitcache`. Only names are
        // checked: duplicate entries are still deduped below, as before.
        for repo in &manifest.repositories {
            validate_repo_name(&repo.name)?;
        }
        let repositories = Self::dedupe_manifest_repositories(manifest);
        let manifest_repo_names: HashSet<String> =
            repositories.iter().map(|r| r.name.clone()).collect();

        // Snapshot of any existing pins, used both to decide cloned vs.
        // updated and as the base lock the new pins are upserted into.
        let existing_lock: Option<PinLock> = if dry_run {
            None
        } else {
            self.load_pin_lock()?
        };
        let existing_lock = Arc::new(existing_lock);

        let total_repos = repositories.len() as u64;
        let main_pb = self
            .progress
            .create_main_bar(total_repos, "Fetching repositories");

        let semaphore = Arc::new(Semaphore::new(4));
        let cloned = Arc::new(Mutex::new(Vec::new()));
        let updated = Arc::new(Mutex::new(Vec::new()));
        let pinned = Arc::new(Mutex::new(Vec::<PinnedRepo>::new()));
        let mut handles = Vec::new();

        for repo in repositories {
            let sem = Arc::clone(&semaphore);
            let repo_name = repo.name.clone();
            let repo_url = repo.url.clone();
            let repo_branch = repo.branch.clone();
            let progress = Arc::clone(&self.progress);
            let main_pb_clone = main_pb.clone();
            let cloned_ref = Arc::clone(&cloned);
            let updated_ref = Arc::clone(&updated);
            let pinned_ref = Arc::clone(&pinned);
            let cache_dir = self.cache_dir.clone();
            let existing_lock_ref = Arc::clone(&existing_lock);

            let handle = tokio::spawn(async move {
                let _permit = sem
                    .acquire()
                    .await
                    .map_err(|e| SkillManageError::GitError(e.to_string()))?;
                let repo_ref = Repository {
                    name: repo_name.clone(),
                    url: repo_url.clone(),
                    branch: repo_branch.clone(),
                };
                let repo_path = gitcache::index_clone_dir(&cache_dir, &repo_name);
                let existed = repo_path.join(".git").exists();
                let spinner = progress.create_spinner(&format!("Pending: {}", repo_name));

                let mut fetch_result = Ok(());

                if dry_run {
                    if existed {
                        spinner.set_message(format!("Updating {}...", repo_name));
                    } else {
                        spinner.set_message(format!("Cloning {} (shallow)...", repo_name));
                    }
                } else {
                    spinner.set_message(if existed {
                        format!("Checking for updates: {}...", repo_name)
                    } else {
                        format!("Cloning {} (blobless)...", repo_name)
                    });

                    // HEAD before the fetch, as a fallback baseline for
                    // counting `updated` when no old pin is recorded.
                    let pre_head = if existed {
                        Self::run_git_command_output(&["rev-parse", "HEAD"], &repo_path)
                            .await
                            .ok()
                    } else {
                        None
                    };

                    let outcome = async {
                        let partial =
                            gitcache::ensure_index_clone(&cache_dir, &repo_ref).await?;
                        let sha = gitcache::resolve_pin(&cache_dir, &repo_name).await?;
                        Ok::<(bool, String), SkillManageError>((partial, sha))
                    }
                    .await;

                    match outcome {
                        Ok((partial, sha)) => {
                            pinned_ref
                                .lock()
                                .expect("pinned_ref mutex not poisoned")
                                .push(PinnedRepo {
                                    name: repo_name.clone(),
                                    url: repo_url.clone(),
                                    branch: repo_branch.clone(),
                                    sha: sha.clone(),
                                    partial,
                                });

                            if !existed {
                                cloned_ref
                                    .lock()
                                    .expect("cloned_ref mutex not poisoned")
                                    .push(repo_name.clone());
                            } else {
                                let old_sha = existing_lock_ref
                                    .as_ref()
                                    .as_ref()
                                    .and_then(|lock| lock.get(&repo_name))
                                    .map(|pinned| pinned.sha.clone());
                                let is_updated = match old_sha {
                                    Some(old) => old != sha,
                                    None => match pre_head {
                                        Some(pre) => pre != sha,
                                        None => true,
                                    },
                                };
                                if is_updated {
                                    updated_ref
                                        .lock()
                                        .expect("updated_ref mutex not poisoned")
                                        .push(repo_name.clone());
                                } else {
                                    spinner.set_message(format!("Up to date: {}", repo_name));
                                }
                            }
                        }
                        Err(e) => {
                            fetch_result = Err(e);
                        }
                    }
                }

                match fetch_result {
                    Ok(()) => {
                        spinner.finish_with_message(format!("Done: {}", repo_name));
                    }
                    Err(e) => {
                        spinner.finish_with_message(format!("Failed: {} ({})", repo_name, e));
                        eprintln!("\n[WARN] Failed to fetch repository '{}': {}", repo_name, e);
                    }
                }

                main_pb_clone.inc(1);
                Ok::<(), SkillManageError>(())
            });
            handles.push(handle);
        }

        for handle in handles {
            match handle.await {
                Ok(result) => result?,
                Err(e) => return Err(SkillManageError::GitError(e.to_string())),
            }
        }

        main_pb.finish_with_message("All repositories fetched successfully.");

        // Write pins at the end (skipped on dry_run / without a lock path).
        if !dry_run && self.pin_lock_path.is_some() {
            let mut lock = (*existing_lock).clone().unwrap_or_default();
            if self.prune_stale_pins {
                // FULL fetch only (see `prune_stale_pins`): drop pins for
                // repos removed from the manifest so they do not aggregate
                // forever. Pins for repos still in the manifest are kept
                // even if this run's fetch of them failed. Single-repo
                // `add-repo` fetches never prune.
                lock.repos
                    .retain(|name, _| manifest_repo_names.contains(name));
            }
            for pinned_repo in pinned.lock().expect("pinned mutex not poisoned").iter() {
                lock.upsert(pinned_repo.clone())?;
            }
            self.save_pin_lock(&lock)?;
        }

        let cloned_data = cloned.lock().expect("cloned mutex not poisoned").clone();
        let updated_data = updated.lock().expect("updated mutex not poisoned").clone();

        Ok(CommandResult::Fetch {
            cloned: cloned_data,
            updated: updated_data,
        })
    }
}
