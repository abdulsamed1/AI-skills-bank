use crate::components::gitcache::{
    ensure_index_clone, ensure_pin_objects, index_clone_dir, materialized_dir,
    normalize_rel_dir_checked,
};
use crate::components::manifest::{validate_repo_name, Repository};
use crate::components::native_pipeline::publish_output_dir;
use crate::error::SkillManageError;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Marker file written inside a materialized skill directory; its content is
/// the pinned SHA the directory was extracted from.
pub const MATERIALIZED_MARKER: &str = ".skills-bank-materialized";

fn build_runtime() -> Result<tokio::runtime::Runtime, SkillManageError> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| {
            SkillManageError::GitError(format!(
                "failed to create runtime for git cache operation: {e}"
            ))
        })
}

/// Drive one async gitcache helper (`ensure_pin_objects` /
/// `ensure_index_clone`) to completion from this synchronous API.
///
/// Outside a runtime this builds a short-lived current-thread runtime and
/// `block_on`s directly. Inside a runtime (an async caller invoked the sync
/// API directly) building/blocking on a runtime would panic, so the future
/// is instead driven on a spawned thread with its own runtime; a panicked
/// worker thread is mapped to `GitError`, never propagated as a panic.
fn run_gitcache_fut<F, T>(fut: F) -> Result<T, SkillManageError>
where
    F: std::future::Future<Output = Result<T, SkillManageError>> + Send + 'static,
    T: Send + 'static,
{
    if tokio::runtime::Handle::try_current().is_ok() {
        let handle = std::thread::spawn(move || build_runtime().and_then(|rt| rt.block_on(fut)));
        return match handle.join() {
            Ok(result) => result,
            Err(payload) => {
                let msg = payload
                    .downcast_ref::<&str>()
                    .map(|s| s.to_string())
                    .or_else(|| payload.downcast_ref::<String>().cloned())
                    .unwrap_or_else(|| "unknown panic".to_string());
                Err(SkillManageError::GitError(format!(
                    "git cache operation panicked: {msg}"
                )))
            }
        };
    }
    build_runtime()?.block_on(fut)
}

fn remove_path_best_effort(path: &Path) {
    match std::fs::symlink_metadata(path) {
        Ok(md) if md.is_dir() && !md.file_type().is_symlink() => {
            let _ = std::fs::remove_dir_all(path);
        }
        Ok(_) => {
            let _ = std::fs::remove_file(path);
        }
        Err(_) => {}
    }
}

fn origin_url(clone_dir: &Path) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(clone_dir)
        .args(["remote", "get-url", "origin"])
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .output();
    match output {
        Ok(out) if out.status.success() => {
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        }
        _ => String::new(),
    }
}

/// Materialize one skill directory from its pinned SHA into the shared cache
/// at `<cache_dir>/materialized/<repo>@<sha>/<skill_rel_dir>`.
///
/// If the destination already carries a marker with this SHA and a
/// `SKILL.md`, it is returned unchanged (no-op). Otherwise the pin objects
/// are ensured in the index clone (which must already exist — callers such
/// as [`materialize_from_routing`] bootstrap it from `src_url` when
/// needed), the skill directory is extracted with `git archive` + `tar`
/// into a staging sibling, marked with `<sha>`, and atomically swapped
/// into place.
pub fn materialize_skill(
    cache_dir: &Path,
    repo_name: &str,
    sha: &str,
    skill_rel_dir: &str,
) -> Result<PathBuf, SkillManageError> {
    if repo_name.trim().is_empty() || sha.trim().is_empty() {
        return Err(SkillManageError::ConfigError(format!(
            "materialize requires a non-empty repo name and sha (got repo={repo_name:?}, sha={sha:?})"
        )));
    }
    validate_repo_name(repo_name).map_err(|_| {
        SkillManageError::ConfigError(format!(
            "invalid repository name '{repo_name}': must be a single path segment (no '/', '\\', '.' or '..')"
        ))
    })?;
    let rel = normalize_rel_dir_checked(skill_rel_dir)?;
    let dest = materialized_dir(cache_dir, repo_name, sha, &rel);

    if dest.join("SKILL.md").exists() {
        if let Ok(marker) = std::fs::read_to_string(dest.join(MATERIALIZED_MARKER)) {
            if marker.trim() == sha {
                return Ok(dest);
            }
        }
    }

    let clone_dir = index_clone_dir(cache_dir, repo_name);
    let url = origin_url(&clone_dir);
    // Owned captures: the bridge future must be 'static so it can move to a
    // worker thread when called from inside a runtime.
    let cache_owned = cache_dir.to_path_buf();
    let repo_owned = repo_name.to_string();
    let sha_owned = sha.to_string();
    run_gitcache_fut(async move {
        ensure_pin_objects(&cache_owned, &repo_owned, &url, &sha_owned).await
    })?;

    // Capture the archive bytes for just this skill directory.
    let mut archive_cmd = Command::new("git");
    archive_cmd
        .arg("-C")
        .arg(&clone_dir)
        .arg("archive")
        .arg(sha)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null());
    if !rel.is_empty() {
        archive_cmd.arg("--").arg(&rel);
    }
    let archive = archive_cmd.output()?;
    if !archive.status.success() {
        return Err(SkillManageError::GitError(format!(
            "git archive {}@{} failed: {}",
            repo_name,
            sha,
            String::from_utf8_lossy(&archive.stderr).trim()
        )));
    }

    let Some(parent) = dest.parent() else {
        return Err(SkillManageError::ConfigError(format!(
            "materialized destination has no parent: {}",
            dest.display()
        )));
    };
    std::fs::create_dir_all(parent)?;

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let staging_root = parent.join(format!(
        ".materialize-staging-{}-{}",
        std::process::id(),
        nanos
    ));
    remove_path_best_effort(&staging_root);

    let result = extract_and_swap(&archive.stdout, &staging_root, &rel, sha, &dest);
    // The staging root (or what remains of it once the skill dir was
    // renamed out) is scaffolding only.
    remove_path_best_effort(&staging_root);
    result?;
    Ok(dest)
}

fn extract_and_swap(
    archive_bytes: &[u8],
    staging_root: &Path,
    rel: &str,
    sha: &str,
    dest: &Path,
) -> Result<(), SkillManageError> {
    std::fs::create_dir_all(staging_root)?;

    // Symlink safety: the archive comes from `git archive` of a pinned tree
    // in the (trusted) origin repo, so we extract it as-is without extra
    // sanitization in v1.
    let mut child = Command::new("tar")
        .args(["-x", "-C"])
        .arg(staging_root)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| {
            SkillManageError::GitError(format!(
                "materialize requires 'tar' on PATH (failed to spawn 'tar -x'): {e}"
            ))
        })?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(archive_bytes)?;
    }
    let output = child.wait_with_output()?;
    if !output.status.success() {
        return Err(SkillManageError::GitError(format!(
            "failed to extract git archive with tar: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }

    let staging_skill = if rel.is_empty() {
        staging_root.to_path_buf()
    } else {
        staging_root.join(rel)
    };
    if !staging_skill.is_dir() {
        return Err(SkillManageError::GitError(format!(
            "git archive did not produce skill directory {}",
            staging_skill.display()
        )));
    }
    std::fs::write(staging_skill.join(MATERIALIZED_MARKER), format!("{sha}\n"))?;
    publish_output_dir(&staging_skill, dest)
}

struct RoutingRowParsed {
    skill_id: String,
    src_path: String,
    src_url: String,
    commit: String,
}

fn read_routing_rows(routing_csv: &Path) -> Result<Vec<RoutingRowParsed>, SkillManageError> {
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(true)
        .from_path(routing_csv)
        .map_err(|e| {
            SkillManageError::ConfigError(format!(
                "failed to read routing.csv {}: {e}",
                routing_csv.display()
            ))
        })?;
    let headers = reader
        .headers()
        .map_err(|e| {
            SkillManageError::ConfigError(format!(
                "failed to read headers of {}: {e}",
                routing_csv.display()
            ))
        })?
        .clone();
    let column = |name: &str| headers.iter().position(|h| h.trim() == name);

    let commit_idx = column("commit").ok_or_else(|| {
        SkillManageError::ConfigError(format!(
            "routing.csv {} uses the old schema (no commit column). Re-run 'skills-bank fetch && skills-bank aggregate && skills-bank sync'.",
            routing_csv.display()
        ))
    })?;
    let skill_id_idx = column("skill_id").ok_or_else(|| {
        SkillManageError::ConfigError(format!(
            "routing.csv {} is missing the skill_id column",
            routing_csv.display()
        ))
    })?;
    let src_path_idx = column("src_path").ok_or_else(|| {
        SkillManageError::ConfigError(format!(
            "routing.csv {} is missing the src_path column",
            routing_csv.display()
        ))
    })?;
    let src_url_idx = column("src_url");

    let mut rows = Vec::new();
    for record in reader.records() {
        let record = record.map_err(|e| {
            SkillManageError::ConfigError(format!(
                "failed to parse routing.csv {}: {e}",
                routing_csv.display()
            ))
        })?;
        let get = |idx: Option<usize>| -> String {
            idx.and_then(|i| record.get(i)).unwrap_or("").trim().to_string()
        };
        rows.push(RoutingRowParsed {
            skill_id: get(Some(skill_id_idx)),
            src_path: get(Some(src_path_idx)),
            src_url: get(src_url_idx),
            commit: get(Some(commit_idx)),
        });
    }
    Ok(rows)
}

/// All `skill_id`s in a routing file, in file order. Applies the same
/// old-schema check as [`materialize_from_routing`].
pub fn routing_skill_ids(routing_csv: &Path) -> Result<Vec<String>, SkillManageError> {
    Ok(read_routing_rows(routing_csv)?
        .into_iter()
        .map(|r| r.skill_id)
        .collect())
}

/// First routing file (in the given order) containing `skill_id`. Parse
/// errors — in particular the old-schema `ConfigError` — are propagated
/// rather than treated as "does not contain", so a stale routing file
/// surfaces the migration message instead of a misleading not-found.
pub fn find_routing_containing<'a>(
    routing_files: &'a [PathBuf],
    skill_id: &str,
) -> Result<Option<&'a PathBuf>, SkillManageError> {
    for file in routing_files {
        if routing_skill_ids(file)?.iter().any(|id| id == skill_id) {
            return Ok(Some(file));
        }
    }
    Ok(None)
}

/// Parse `.../materialized/<repo>@<sha>/<rel_dir>/SKILL.md` into
/// `(repo, sha, skill_rel_dir)`.
fn parse_materialized_src_path(src_path: &str) -> Result<(String, String, String), SkillManageError> {
    let norm = src_path.replace('\\', "/");
    let marker = "materialized/";
    let start = norm.find(marker).filter(|&i| i == 0 || norm.as_bytes()[i - 1] == b'/');
    let Some(start) = start else {
        return Err(SkillManageError::ConfigError(format!(
            "remote routing row src_path is not a materialized path: {src_path}"
        )));
    };
    let rest = &norm[start + marker.len()..];
    let mut split = rest.splitn(2, '/');
    let repo_sha = split.next().unwrap_or("");
    let Some((repo, sha)) = repo_sha.rsplit_once('@') else {
        return Err(SkillManageError::ConfigError(format!(
            "materialized src_path segment is not '<repo>@<sha>': {src_path}"
        )));
    };
    if repo.is_empty() || sha.is_empty() {
        return Err(SkillManageError::ConfigError(format!(
            "materialized src_path segment is not '<repo>@<sha>': {src_path}"
        )));
    }
    // Ingestion guard: a crafted routing row (`materialized/..@<sha>/…`)
    // must not resolve to the cache dir itself and reach destructive
    // cleanup/bootstrap paths below.
    validate_repo_name(repo).map_err(|_| {
        SkillManageError::ConfigError(format!(
            "invalid repository name '{repo}' in materialized src_path: {src_path}"
        ))
    })?;
    if sha == "." || sha == ".." || sha.contains('/') || sha.contains('\\') {
        return Err(SkillManageError::ConfigError(format!(
            "invalid commit '{sha}' in materialized src_path: {src_path}"
        )));
    }
    let remainder = split.next().unwrap_or("");
    let rel_dir = match remainder.strip_suffix("/SKILL.md") {
        Some(dir) => dir.to_string(),
        None if remainder == "SKILL.md" => String::new(),
        None => remainder
            .rsplit_once('/')
            .map(|(dir, _)| dir.to_string())
            .unwrap_or_else(|| remainder.to_string()),
    };
    // Reject `..` components in the skill-relative dir as well.
    normalize_rel_dir_checked(&rel_dir).map_err(|_| {
        SkillManageError::ConfigError(format!(
            "invalid skill directory '{rel_dir}' in materialized src_path: {src_path}"
        ))
    })?;
    Ok((repo.to_string(), sha.to_string(), rel_dir))
}

/// Clone URL to bootstrap an index clone from a routing row's `src_url`:
/// a `raw.githubusercontent.com` URL is reduced to
/// `https://github.com/<owner>/<repo>.git`; anything else (clone URL,
/// `file://` fixture, …) is passed through unchanged.
fn derive_clone_url(src_url: &str) -> String {
    let url = src_url.trim();
    if let Some(rest) = url.strip_prefix("https://raw.githubusercontent.com/") {
        let mut parts = rest.split('/');
        if let (Some(owner), Some(repo)) = (parts.next(), parts.next()) {
            if !owner.is_empty() && !repo.is_empty() {
                return format!("https://github.com/{owner}/{repo}.git");
            }
        }
    }
    url.to_string()
}

/// Materialize the skill with `skill_id` from a routing.csv into the shared
/// cache, returning the materialized skill directory.
///
/// Local rows (empty `commit`) resolve `src_path` relative to the current
/// directory and return its parent. Remote rows parse `<repo>@<sha>` and
/// the skill-relative directory out of the cache-relative `src_path`,
/// bootstrap the blobless index clone from `src_url` when the clone is
/// absent, and delegate to [`materialize_skill`].
pub fn materialize_from_routing(
    routing_csv: &Path,
    skill_id: &str,
    cache_dir: &Path,
) -> Result<PathBuf, SkillManageError> {
    let rows = read_routing_rows(routing_csv)?;
    let row = rows.iter().find(|r| r.skill_id == skill_id).ok_or_else(|| {
        SkillManageError::ConfigError(format!(
            "skill_id '{skill_id}' not found in {}; searched {} row(s)",
            routing_csv.display(),
            rows.len()
        ))
    })?;

    if row.commit.trim().is_empty() {
        let src = Path::new(&row.src_path);
        let resolved = if src.is_absolute() {
            src.to_path_buf()
        } else {
            std::env::current_dir()?.join(src)
        };
        if !resolved.exists() {
            return Err(SkillManageError::ConfigError(format!(
                "local skill '{skill_id}' src_path '{}' resolved to {} does not exist",
                row.src_path,
                resolved.display()
            )));
        }
        return resolved.parent().map(|p| p.to_path_buf()).ok_or_else(|| {
            SkillManageError::ConfigError(format!(
                "local skill '{skill_id}' src_path '{}' has no parent directory",
                row.src_path
            ))
        });
    }

    let (repo, sha, rel_dir) = parse_materialized_src_path(&row.src_path)?;

    let clone_dir = index_clone_dir(cache_dir, &repo);
    if !clone_dir.join(".git").exists() {
        if row.src_url.trim().is_empty() {
            return Err(SkillManageError::ConfigError(format!(
                "index clone for '{repo}' not found at {}; run 'skills-bank fetch' in the skills-bank project first",
                clone_dir.display()
            )));
        }
        let bootstrap = Repository {
            name: repo.clone(),
            url: derive_clone_url(&row.src_url),
            branch: None,
        };
        let cache_owned = cache_dir.to_path_buf();
        run_gitcache_fut(async move {
            ensure_index_clone(&cache_owned, &bootstrap).await
        })?;
    }

    materialize_skill(cache_dir, &repo, &sha, &rel_dir)
}
