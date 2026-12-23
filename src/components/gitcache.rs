use crate::components::manifest::{validate_repo_name, Repository};
use crate::error::SkillManageError;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Stdio};

/// Directory of the blobless index clone for `repo_name`:
/// `<cache_dir>/repos/<repo_name>`.
pub fn index_clone_dir(cache_dir: &Path, repo_name: &str) -> PathBuf {
    cache_dir.join("repos").join(repo_name)
}

/// Normalize a skill-relative directory for use under a cache base.
///
/// `..` and `.` components are dropped so the result can never escape the
/// base it is joined onto. Callers at ingestion boundaries that must
/// *reject* traversal loudly use [`normalize_rel_dir_checked`] instead;
/// this infallible form is for path-construction helpers whose inputs are
/// already trusted (git tree paths) or already validated.
pub(crate) fn normalize_rel_dir(skill_rel_dir: &str) -> String {
    let rel = skill_rel_dir.trim().replace('\\', "/");
    let parts: Vec<&str> = rel
        .split('/')
        .filter(|part| !part.is_empty() && *part != "." && *part != "..")
        .collect();
    parts.join("/")
}

/// Checked form of [`normalize_rel_dir`]: rejects any `..` component.
pub(crate) fn normalize_rel_dir_checked(
    skill_rel_dir: &str,
) -> Result<String, SkillManageError> {
    let rel = skill_rel_dir.trim().replace('\\', "/");
    if rel.split('/').any(|part| part == "..") {
        return Err(SkillManageError::ConfigError(format!(
            "invalid skill directory '{skill_rel_dir}': must not contain a '..' component"
        )));
    }
    Ok(normalize_rel_dir(skill_rel_dir))
}

/// Directory a skill is materialized into:
/// `<cache_dir>/materialized/<repo_name>@<sha>/<skill_rel_dir>`.
pub fn materialized_dir(
    cache_dir: &Path,
    repo_name: &str,
    sha: &str,
    skill_rel_dir: &str,
) -> PathBuf {
    let base = cache_dir
        .join("materialized")
        .join(format!("{}@{}", repo_name, sha));
    let rel = normalize_rel_dir(skill_rel_dir);
    if rel.is_empty() {
        base
    } else {
        base.join(rel)
    }
}

/// Cache-relative `src_path` for a materialized skill:
/// `materialized/<repo_name>@<sha>/<skill_rel_dir>/SKILL.md`.
pub fn materialized_src_path(repo_name: &str, sha: &str, skill_rel_dir: &str) -> String {
    let rel = normalize_rel_dir(skill_rel_dir);
    if rel.is_empty() {
        format!("materialized/{}@{}/SKILL.md", repo_name, sha)
    } else {
        format!("materialized/{}@{}/{}/SKILL.md", repo_name, sha, rel)
    }
}

async fn git_output(args: &[String], cwd: &Path) -> Result<std::process::Output, SkillManageError> {
    Ok(tokio::process::Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .output()
        .await?)
}

async fn git_stdout(args: &[&str], cwd: &Path) -> Result<String, SkillManageError> {
    let str_args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let output = git_output(&str_args, cwd).await?;
    if !output.status.success() {
        return Err(SkillManageError::GitError(
            String::from_utf8_lossy(&output.stderr).trim().to_string(),
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

async fn is_partial_clone(clone_dir: &Path) -> bool {
    if let Ok(filter) = git_stdout(
        &["config", "--get", "remote.origin.partialclonefilter"],
        clone_dir,
    )
    .await
    {
        if !filter.trim().is_empty() {
            return true;
        }
    }
    if let Ok(promisor) =
        git_stdout(&["config", "--get", "remote.origin.promisor"], clone_dir).await
    {
        if promisor.trim() == "true" {
            return true;
        }
    }
    false
}

fn remove_path(path: &Path) -> Result<(), SkillManageError> {
    if path.is_dir() {
        std::fs::remove_dir_all(path)?;
    } else if path.exists() {
        std::fs::remove_file(path)?;
    }
    Ok(())
}

/// Ensure a blobless index clone exists in the shared cache and is fetched.
///
/// Returns whether the clone is partial (blobless). When the clone is absent
/// a blobless clone is attempted first; on any failure (after removing the
/// partial clone directory) it retries without `--filter` and returns
/// `partial = false` with a warning on stderr. A server that silently
/// ignores `--filter` (exit 0, no partial-clone config) is likewise
/// reported as a full clone. When the clone is already present it is
/// fetched with `git fetch --depth 1 origin [<branch>]`.
pub async fn ensure_index_clone(
    cache_dir: &Path,
    repo: &Repository,
) -> Result<bool, SkillManageError> {
    // Ingestion guard: a traversal name would make the cleanup below
    // (`remove_path` on the clone dir) delete the cache dir itself.
    validate_repo_name(&repo.name)?;
    let repos_dir = cache_dir.join("repos");
    std::fs::create_dir_all(&repos_dir)?;
    let clone_dir = index_clone_dir(cache_dir, &repo.name);
    let branch = repo
        .branch
        .as_deref()
        .map(str::trim)
        .filter(|b| !b.is_empty());

    if clone_dir.join(".git").exists() {
        let mut args = vec![
            "fetch".to_string(),
            "--depth".to_string(),
            "1".to_string(),
            "origin".to_string(),
        ];
        if let Some(b) = branch {
            args.push(b.to_string());
        }
        let output = git_output(&args, &clone_dir).await?;
        if !output.status.success() {
            return Err(SkillManageError::GitError(
                String::from_utf8_lossy(&output.stderr).trim().to_string(),
            ));
        }
        return Ok(is_partial_clone(&clone_dir).await);
    }

    // Absent (or a stale non-repo directory): clone from scratch.
    if clone_dir.exists() {
        remove_path(&clone_dir)?;
    }

    let mut blobless_args = vec![
        "clone".to_string(),
        "--filter=blob:none".to_string(),
        "--depth".to_string(),
        "1".to_string(),
        "--single-branch".to_string(),
        "--no-tags".to_string(),
        "--no-checkout".to_string(),
    ];
    if let Some(b) = branch {
        blobless_args.push("--branch".to_string());
        blobless_args.push(b.to_string());
    }
    blobless_args.push(repo.url.clone());
    blobless_args.push(clone_dir.to_string_lossy().to_string());

    // Clone with the process cwd so a relative `cache_dir` resolves the
    // target directory as given (the parent `repos_dir` already exists).
    let output = git_output(&blobless_args, Path::new(".")).await?;
    if output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stderr_lower = stderr.to_ascii_lowercase();
        if stderr_lower.contains("filtering not recognized")
            || stderr_lower.contains("allowfilter")
        {
            // The server ignored the filter ("filtering not recognized by
            // server, ignoring") yet exits 0 and still records partial-clone
            // config, so config alone cannot detect this. Fall through to a
            // clean full clone without --filter.
            eprintln!(
                "[WARN] Blobless clone for '{}' was not applied by the server ({}); falling back to full clone",
                repo.name, stderr
            );
            if clone_dir.exists() {
                remove_path(&clone_dir)?;
            }
        } else if is_partial_clone(&clone_dir).await {
            return Ok(true);
        } else {
            eprintln!(
                "[WARN] Blobless clone for '{}' was not applied by the server; using full clone (partial=false)",
                repo.name
            );
            return Ok(false);
        }
    } else {
        let first_stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        if clone_dir.exists() {
            remove_path(&clone_dir)?;
        }
        eprintln!(
            "[WARN] Blobless clone for '{}' failed ({}); falling back to full clone",
            repo.name, first_stderr
        );
    }

    let mut full_args = vec![
        "clone".to_string(),
        "--depth".to_string(),
        "1".to_string(),
        "--single-branch".to_string(),
        "--no-tags".to_string(),
        "--no-checkout".to_string(),
    ];
    if let Some(b) = branch {
        full_args.push("--branch".to_string());
        full_args.push(b.to_string());
    }
    full_args.push(repo.url.clone());
    full_args.push(clone_dir.to_string_lossy().to_string());

    let output = git_output(&full_args, Path::new(".")).await?;
    if output.status.success() {
        return Ok(false);
    }
    if clone_dir.exists() {
        let _ = remove_path(&clone_dir);
    }
    Err(SkillManageError::GitError(
        String::from_utf8_lossy(&output.stderr).trim().to_string(),
    ))
}

/// Resolve the pin SHA for a repo after a fetch and retain it under
/// `refs/skills-bank/pin/<sha>` so GC cannot prune the pinned commit.
///
/// Prefers `FETCH_HEAD` (set by the preceding `git fetch`) and falls back
/// to `HEAD` for a freshly created clone, which has no `FETCH_HEAD`.
pub async fn resolve_pin(cache_dir: &Path, repo_name: &str) -> Result<String, SkillManageError> {
    validate_repo_name(repo_name)?;
    let clone_dir = index_clone_dir(cache_dir, repo_name);
    let sha = match git_stdout(&["rev-parse", "FETCH_HEAD"], &clone_dir).await {
        Ok(s) if !s.trim().is_empty() => s.trim().to_string(),
        _ => git_stdout(&["rev-parse", "HEAD"], &clone_dir).await?,
    };
    let ref_name = format!("refs/skills-bank/pin/{}", sha);
    git_stdout(&["update-ref", &ref_name, &sha], &clone_dir).await?;
    Ok(sha)
}

/// Retain a verified/restored pin under `refs/skills-bank/pin/<sha>` so
/// `git gc` cannot prune it (spec Q1) — same retention as fetch-time pins
/// created by [`resolve_pin`].
async fn retain_pin_ref(clone_dir: &Path, sha: &str) -> Result<(), SkillManageError> {
    let ref_name = format!("refs/skills-bank/pin/{}", sha);
    git_stdout(&["update-ref", &ref_name, sha], clone_dir).await?;
    Ok(())
}

async fn verify_commit(clone_dir: &Path, verify_arg: &str) -> bool {
    git_stdout(&["rev-parse", "--verify", verify_arg], clone_dir)
        .await
        .is_ok()
}

/// Ensure the objects for a pinned SHA are present in the index clone,
/// fetching the SHA from origin if needed.
pub async fn ensure_pin_objects(
    cache_dir: &Path,
    repo_name: &str,
    url: &str,
    sha: &str,
) -> Result<(), SkillManageError> {
    validate_repo_name(repo_name)?;
    let clone_dir = index_clone_dir(cache_dir, repo_name);
    if !clone_dir.join(".git").exists() {
        return Err(SkillManageError::GitError(format!(
            "index clone for '{}' not found at {}; run 'skills-bank fetch' first",
            repo_name,
            clone_dir.display()
        )));
    }

    let verify_arg = format!("{}^{{commit}}", sha);

    if verify_commit(&clone_dir, &verify_arg).await {
        retain_pin_ref(&clone_dir, sha).await?;
        return Ok(());
    }

    let mut last_stderr = String::new();
    for args in [
        vec![
            "fetch".to_string(),
            "--depth".to_string(),
            "1".to_string(),
            "origin".to_string(),
            sha.to_string(),
        ],
        vec![
            "fetch".to_string(),
            "origin".to_string(),
            sha.to_string(),
        ],
    ] {
        match git_output(&args, &clone_dir).await {
            Ok(output) => {
                last_stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
                if output.status.success() && verify_commit(&clone_dir, &verify_arg).await {
                    retain_pin_ref(&clone_dir, sha).await?;
                    return Ok(());
                }
            }
            Err(e) => {
                last_stderr = e.to_string();
            }
        }
    }

    Err(SkillManageError::GitError(format!(
        "failed to fetch pinned objects for {}@{} from {}: {}",
        repo_name, sha, url, last_stderr
    )))
}

/// List `SKILL.md` files in the tree of `sha` in `clone_dir`, sorted.
pub fn list_skill_files(clone_dir: &Path, sha: &str) -> Result<Vec<String>, SkillManageError> {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(clone_dir)
        .args(["ls-tree", "-r", "-z", "--name-only", sha])
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .output()?;
    if !output.status.success() {
        return Err(SkillManageError::GitError(
            String::from_utf8_lossy(&output.stderr).trim().to_string(),
        ));
    }
    // `-z` output is NUL-separated with raw (unquoted) paths: non-ASCII or
    // quoted-looking names survive verbatim. Never trim segments — a path
    // may legitimately start/end with whitespace-adjacent characters.
    let mut files: Vec<String> = output
        .stdout
        .split(|b| *b == 0)
        .filter(|segment| !segment.is_empty())
        .map(|segment| String::from_utf8_lossy(segment).to_string())
        .filter(|l| l == "SKILL.md" || l.ends_with("/SKILL.md"))
        .collect();
    files.sort();
    Ok(files)
}

/// Build the raw-content URL for a file at a pinned SHA on GitHub.
///
/// Parses `https://github.com/<owner>/<repo>(.git)` and
/// `git@github.com:<owner>/<repo>(.git)`; returns
/// `https://raw.githubusercontent.com/<owner>/<repo>/<sha>/<rel_path>`.
/// Returns `None` for any other host or malformed form.
pub fn github_raw_url(repo_url: &str, sha: &str, rel_path: &str) -> Option<String> {
    let url = repo_url.trim().trim_end_matches('/');
    let rest = url
        .strip_prefix("https://github.com/")
        .or_else(|| url.strip_prefix("git@github.com:"))?;
    let mut parts = rest.split('/');
    let owner = parts.next()?;
    let repo_raw = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    let repo = repo_raw.strip_suffix(".git").unwrap_or(repo_raw);
    let rel = rel_path.trim_start_matches('/');
    if owner.is_empty()
        || repo.is_empty()
        || sha.is_empty()
        || rel.is_empty()
        || owner.chars().any(|c| c.is_whitespace())
        || repo.chars().any(|c| c.is_whitespace())
        || sha.chars().any(|c| c.is_whitespace() || c == '/')
    {
        return None;
    }
    Some(format!(
        "https://raw.githubusercontent.com/{}/{}/{}/{}",
        owner, repo, sha, rel
    ))
}

/// Classification of a `BlobReader` failure.
///
/// `Skippable` failures (object missing, non-blob type, non-UTF-8 content)
/// leave the `--batch` stream aligned — any payload was fully consumed —
/// so the caller may warn and continue with the next file. `Fatal`
/// failures (EOF, malformed header, invalid size, truncated payload, bad
/// LF separator, broken pipe, child death) leave stream alignment unknown;
/// the caller must abort the repo instead of reusing the reader.
#[derive(Debug)]
pub enum BlobReadError {
    Skippable(String),
    Fatal(SkillManageError),
}

impl std::fmt::Display for BlobReadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BlobReadError::Skippable(m) => write!(f, "{}", m),
            BlobReadError::Fatal(e) => write!(f, "{}", e),
        }
    }
}

impl std::error::Error for BlobReadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            BlobReadError::Skippable(_) => None,
            BlobReadError::Fatal(e) => Some(e),
        }
    }
}

impl From<std::io::Error> for BlobReadError {
    fn from(e: std::io::Error) -> Self {
        BlobReadError::Fatal(SkillManageError::IoError(e))
    }
}

impl From<BlobReadError> for SkillManageError {
    fn from(e: BlobReadError) -> Self {
        match e {
            BlobReadError::Skippable(m) => SkillManageError::GitError(m),
            BlobReadError::Fatal(e) => e,
        }
    }
}

/// Persistent `git cat-file --batch` reader for one index clone.
///
/// Sends `<sha>:<rel_path>` queries and reads each announced blob payload
/// (exactly `<size>` bytes plus the trailing LF). Dropping the reader kills
/// the child process, so one reader per repo never leaks a process.
pub struct BlobReader {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl BlobReader {
    pub fn spawn(cache_clone: &Path) -> Result<BlobReader, SkillManageError> {
        let mut child = std::process::Command::new("git")
            .arg("-C")
            .arg(cache_clone)
            .args(["cat-file", "--batch"])
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()?;
        let stdin = child.stdin.take().ok_or_else(|| {
            SkillManageError::GitError("failed to open git cat-file stdin".to_string())
        })?;
        let stdout = child.stdout.take().ok_or_else(|| {
            SkillManageError::GitError("failed to open git cat-file stdout".to_string())
        })?;
        Ok(Self {
            child,
            stdin,
            stdout: BufReader::new(stdout),
        })
    }

    pub fn read_skill(&mut self, sha: &str, rel_path: &str) -> Result<String, BlobReadError> {
        // IO failures here (broken pipe, child death) are stream-fatal via
        // the From<io::Error> impl.
        writeln!(self.stdin, "{}:{}", sha, rel_path)?;
        self.stdin.flush()?;

        let mut header = String::new();
        let n = self.stdout.read_line(&mut header)?;
        if n == 0 {
            return Err(BlobReadError::Fatal(SkillManageError::GitError(
                format!(
                    "git cat-file closed stdout while reading {}:{}",
                    sha, rel_path
                ),
            )));
        }
        let header = header.trim_end_matches(['\r', '\n']);
        if header.ends_with(" missing") {
            // No payload follows a missing header; the stream stays aligned.
            return Err(BlobReadError::Skippable(format!(
                "object missing for {}:{}",
                sha, rel_path
            )));
        }
        let mut parts = header.split_whitespace();
        let _oid = parts.next();
        let obj_type = parts.next();
        let size_str = parts.next();
        let (obj_type, size_str) = match (obj_type, size_str) {
            (Some(t), Some(s)) => (t, s),
            _ => {
                return Err(BlobReadError::Fatal(SkillManageError::GitError(
                    format!(
                        "unexpected git cat-file header for {}:{}: {:?}",
                        sha, rel_path, header
                    ),
                )));
            }
        };
        let size: usize = size_str.parse().map_err(|_| {
            BlobReadError::Fatal(SkillManageError::GitError(format!(
                "invalid git cat-file size {:?} for {}:{}",
                size_str, sha, rel_path
            )))
        })?;

        // Read exactly the announced payload plus its trailing LF; never
        // read unbounded. Truncation/EOF here is stream-fatal (io::Error).
        let mut buf = vec![0u8; size];
        self.stdout.read_exact(&mut buf)?;
        let mut lf = [0u8; 1];
        self.stdout.read_exact(&mut lf)?;
        if lf[0] != b'\n' {
            return Err(BlobReadError::Fatal(SkillManageError::GitError(
                format!(
                    "unexpected git cat-file separator after {}:{}",
                    sha, rel_path
                ),
            )));
        }

        // Payload fully consumed at this point, so type/content problems
        // below are safe to skip per file.
        if obj_type != "blob" {
            return Err(BlobReadError::Skippable(format!(
                "unexpected git cat-file type {:?} for {}:{} (expected blob)",
                obj_type, sha, rel_path
            )));
        }

        String::from_utf8(buf).map_err(|e| {
            BlobReadError::Skippable(format!(
                "non-UTF-8 SKILL.md at {}:{}: {}",
                sha, rel_path, e
            ))
        })
    }
}

impl Drop for BlobReader {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
