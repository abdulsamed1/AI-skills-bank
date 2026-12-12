# Remote Skill References with Lazy Local Cache Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Replace project-local `lib/` clones (2.4 GB) with blobless index clones in a shared cache outside the project, pinned commit URLs in `routing.csv`, and on-demand per-skill materialization — keeping classification bit-identical and all agent sync targets working.

**Architecture:** `fetch` maintains blobless clones (`--filter=blob:none --no-checkout`) under a machine-wide cache and records per-repo pinned SHAs in a new per-project lock file. `aggregate` enumerates `SKILL.md` paths from git trees and reads blobs on demand via promisor fetch, presenting virtual `lib/<repo>/<relpath>` identities downstream so rules/LLM-cache/dedup are unchanged. `routing.csv` gains `src_url` (pinned raw URL) + `commit`; `src_path` becomes the cache-relative materialized path. New `materialize` command extracts one skill dir (with auxiliaries) from the cache clone on demand.

**Tech Stack:** Rust (edition 2021), tokio, git CLI (partial clone / promisor, `cat-file --batch`, `git archive`), serde/serde_json/csv (existing deps only; no new crates).

**Spec:** `docs/superpowers/specs/2026-12-12-remote-skills-cache-design.md`

## Global Constraints

- Pins are exact commit SHAs recorded at `fetch` time in the per-project lock file; they move **only** when `fetch` re-runs. Aggregate/materialize never silently re-pin to HEAD.
- Internal skill identity stays virtual `lib/<repo>/<relpath>` through rules, LLM cache keys, dedup, manual overrides, persisted routing — bit-identical classification at equal pins, **no LLM re-billing**.
- `fetch` and `aggregate` must **never create** a project-local `lib/` directory.
- `src_url` is emitted only for anonymously fetchable `github.com` remotes; omitted (empty) for non-GitHub, private, and full-clone-fallback repos. Never fabricate a URL.
- Systemic aggregate failure (a whole repo's enumeration/blob fetch fails) **aborts before replacing** `skills-aggregated/`; previous output stays intact. Single-file failures skip with a warning.
- Enumeration scope = `config.json` repos ∩ fetched ∩ pinned in the project lock. Never enumerate other projects' repos that happen to be in the shared cache.
- Hub-only sync model unchanged: sync copies hub router `SKILL.md` + `routing.csv` only; no per-skill dirs synced.
- Local vendored skills under `src/` keep working with today's filesystem scan and repo-root-relative `src_path`.
- Cache root resolution: env `SKILLS_BANK_CACHE_DIR` → `$XDG_CACHE_HOME/skills-bank` → `~/.cache/skills-bank`.
- Recoverable errors use existing `SkillManageError::{ConfigError, GitError, IoError}`; no new error variants.
- Windows: reuse `crate::utils::atomicity` link/dir helpers; no new platform branches unless a test demands one.

## Review Focus

Inputs/conditions the spec implies that are most likely to bite a user, most likely first. Each is pinned by a test in the owning task.

1. **Network dies mid-aggregate** (origin unreachable when fetching blobs): user expects the previous `skills-aggregated/` untouched and a clear error — not truncated output. → Task 3 (systemic abort) + Task 5 (staged publish keeps old output).
2. **Agent runs `materialize` from a user project** against a *synced* `routing.csv` copy under e.g. `~/.config/opencode/skills/`: expects resolution without being inside a skills-bank checkout. → Task 6 (`--routing` contract) + Task 8 (E2E outside-project run).
3. **Two projects pin different SHAs of the same repo** sharing one cache clone: project A's older pin must still be readable after project B's fetch moved things. → Task 2 (pin refs retained; fetch-by-SHA restore).
4. **Remote rejects partial clone** (`uploadpack.allowFilter` off, e.g. self-hosted): expects fetch to still succeed via full-clone fallback, with `src_url` omitted. → Task 2.
5. **Old-schema artifacts** (pre-upgrade synced `routing.csv`, 3 columns, `lib/...` paths): expects a clear "re-run fetch && aggregate && sync" error from `materialize`/`doctor`, never a panic or silent wrong path. → Task 6 + Task 7.

## File Structure

| File | Responsibility after this plan |
|---|---|
| `src/utils/paths.rs` (modify) | `skills_bank_cache_dir()` resolution only |
| `src/components/pinlock.rs` (create) | `PinLock`/`PinnedRepo` structs; load/save `.skills-bank.lock.json` atomically; `PIN_LOCK_FILE_NAME` const |
| `src/components/gitcache.rs` (create) | All git-cache primitives: index-clone paths, `list_skill_files`, `BlobReader` (`cat-file --batch`), `ensure_pin_objects`, `github_raw_url`, `clone_index_repo` (blobless + full fallback), `materialized_dir` path layout |
| `src/components/fetcher.rs` (modify) | `fetch`/`add-repo` path now drive `gitcache` clones + write `PinLock`; no `lib/` writes |
| `src/components/aggregator/mod.rs` (modify) | `parse_skill_content` split from `parse_skill_md`; `aggregate_from_pins` (tree enumeration + blob reads + virtual paths); local `src/` scan retained; `lib/` removed from scan roots |
| `src/components/aggregator/mod.rs` `SkillMetadata` (modify) | + `repo_name`, `commit`, `rel_path`, `src_url` (all `Option`, `#[serde(default)]`) |
| `src/components/native_pipeline.rs` (modify) | `RoutingRow` + `src_url`,`commit`; `src_path` = cache-relative materialized path for remote rows; staged publish in `write_native_artifacts`; symlink targets → materialized cache dirs; router template copy (3 sites); persisted-routing allowlist; sync-time absolute rewrite accepts `materialized/` |
| `src/components/materialize.rs` (create) | `materialize_from_routing` + `materialize_skill` (`git archive` extraction, marker file, idempotent) |
| `src/components/diagnostics.rs` (modify) | Cache + pin-lock checks replace `lib/` check; V12 validation learns URL/commit/materialized-optional semantics; old-schema error |
| `src/main.rs` (modify) | `fetch` writes pins; `aggregate` loads `PinLock` (clear error if missing and repos configured); new `materialize` arm parsed **before** `discover_repo_root()`; help text; `cleanup-legacy` notes `lib/` removable |
| `src/components/mod.rs` (modify) | Register `pinlock`, `gitcache`, `materialize` modules |
| `tests/` (modify/create) | `gitcache_test.rs`, `pinlock_test.rs` (new); updates to `fetcher_test`, `aggregator_test`, `pipeline_test`, `sync_test`, diagnostics tests in `tests.rs`; E2E in `tests/smoke_e2e.rs` or `remote_cache_e2e_test.rs` |
| `README.md`, `AGENTS.md` (modify) | Discovery docs: `src_path`/`src_url` semantics, `materialize`, cache location, `lib/` removal |

### Canonical cache layout (fixed by this plan — tests assert it)

```
<cache>/repos/<repo-name>                              # blobless (or fallback full) index clone
<cache>/materialized/<repo-name>@<sha>/<skill-rel-dir>/   # extracted skill folder (SKILL.md + auxiliaries)
<cache>/materialized/<repo-name>@<sha>/<skill-rel-dir>/.skills-bank-materialized   # marker, content = <sha>\n
```

`src_path` column value for remote rows = cache-relative `materialized/<repo-name>@<sha>/<skill-rel-dir>/SKILL.md` (forward slashes). Symlink target in `skills-aggregated/<hub>/<sub>/<skill_id>` = absolute `<cache>/materialized/<repo-name>@<sha>/<skill-rel-dir>`.

---

### Task 1: Cache resolution + pin lock

**Files:**
- Modify: `src/utils/paths.rs` (append), `src/components/mod.rs`
- Create: `src/components/pinlock.rs`
- Test: `tests/pinlock_test.rs`

**Interfaces:**
- Consumes: existing `SkillManageError`, `write_file_atomic` (`crate::utils::atomicity`).
- Produces:
  - `pub fn skills_bank_cache_dir() -> PathBuf` in `utils::paths` — env `SKILLS_BANK_CACHE_DIR` (expand `~`) → `$XDG_CACHE_HOME/skills-bank` → `~/.cache/skills-bank`.
  - `pub const PIN_LOCK_FILE_NAME: &str = ".skills-bank.lock.json";` in `pinlock.rs`.
  - `pub struct PinnedRepo { pub name: String, pub url: String, pub branch: Option<String>, pub sha: String, pub partial: bool }` (Serialize/Deserialize, camelCase).
  - `pub struct PinLock { pub version: u32, pub repos: BTreeMap<String, PinnedRepo> }` with `load(project_root: &Path) -> Result<PinLock, SkillManageError>` (missing file → `ConfigError("No pin lock found at <path>. Run 'skills-bank fetch' first.")`), `save(&self, project_root: &Path) -> Result<(), SkillManageError>` (atomic), `get(&self, repo: &str) -> Option<&PinnedRepo>`, `upsert(&mut self, repo: PinnedRepo)`.

- [ ] **Step 1: Write failing test**

```rust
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
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test --test pinlock_test`
Expected: FAIL (module/function does not exist).

- [ ] **Step 3: Implement**

In `src/utils/paths.rs` add `skills_bank_cache_dir()` per Interfaces. Create `src/components/pinlock.rs` with the structs above (`Default` for `PinLock` with `version: 1`), `save` via `write_file_atomic` to `project_root.join(PIN_LOCK_FILE_NAME)` with pretty JSON. Register `pub mod pinlock;` in `components/mod.rs`.

- [ ] **Step 4: Run test to verify it passes**

Run: `cargo test --test pinlock_test`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/utils/paths.rs src/components/pinlock.rs src/components/mod.rs tests/pinlock_test.rs
git commit -m "feat(cache): pin lock + cache dir resolution"
```

---

### Task 2: Blobless index clones in cache + fetch writes pins

**Files:**
- Create: `src/components/gitcache.rs`
- Modify: `src/components/fetcher.rs`, `src/main.rs` (`run_fetch` ~line 734, `prepare_manifest` ~1186)
- Test: `tests/gitcache_test.rs`, update `tests/fetcher_test.rs`

**Interfaces:**
- Consumes: Task 1 (`PinLock`, `skills_bank_cache_dir()`), existing `RepoManifest`/`Repository`, `Fetcher::dedupe_manifest_repositories`.
- Produces (in `gitcache.rs`):
  - `pub fn index_clone_dir(cache_dir: &Path, repo_name: &str) -> PathBuf` → `<cache>/repos/<repo_name>`.
  - `pub fn materialized_dir(cache_dir: &Path, repo_name: &str, sha: &str, skill_rel_dir: &str) -> PathBuf` → per layout above.
  - `pub fn materialized_src_path(repo_name: &str, sha: &str, skill_rel_dir: &str) -> String` → `materialized/<repo>@<sha>/<dir>/SKILL.md`.
  - `pub async fn ensure_index_clone(cache_dir: &Path, repo: &Repository) -> Result<bool /*partial*/, SkillManageError>` — if clone absent: try `git clone --filter=blob:none --depth 1 --single-branch --no-tags --no-checkout [--branch <b>] <url> <dir>`; on failure (stderr contains `filter`/`allowFilter`/any clone error after removing partial dir): retry without `--filter` (full clone, still `--depth 1`), return `partial=false`, print warning to stderr. If present: `git fetch --depth 1 origin [<branch>]`.
  - `pub async fn resolve_pin(cache_dir: &Path, repo_name: &str) -> Result<String, SkillManageError>` — after fetch, `rev-parse FETCH_HEAD` if a fetch just happened else `HEAD`; then create ref `refs/skills-bank/pin/<sha>` (`git update-ref`) so GC cannot prune it; return sha.
  - `pub async fn ensure_pin_objects(cache_dir: &Path, repo_name: &str, url: &str, sha: &str) -> Result<(), SkillManageError>` — `git rev-parse --verify <sha>^{commit}`; if fails, `git fetch --depth 1 origin <sha>` (fallback `git fetch origin <sha>`), retry verify once, else Err.
- `Fetcher::fetch` keeps its signature but now: clones into cache (Task 1 dir), and `main.rs::run_fetch` after `fetcher.fetch()` loads/creates `PinLock` at project root? — **No:** pin writing lives in Fetcher. Exact change: `Fetcher` gains `pub cache_dir: PathBuf` and `pub pin_lock_path: Option<PathBuf>` fields set by a new constructor `Fetcher::with_cache(progress, cache_dir, pin_lock_path)`; `fetch()` upserts each repo's `PinnedRepo` (sha from `resolve_pin`, `partial` from `ensure_index_clone`) into the lock and saves it at the end (skip save on `dry_run`). `Fetcher::new()` keeps `cache_dir = skills_bank_cache_dir()`, `pin_lock_path = None` (no lock writes — used by existing tests).
- `PRIMARY_REPO_CACHE_DIR = "lib"` removed; `clone_shallow`/`pull_repository` replaced by `gitcache` calls. `has_updates` logic folds into `ensure_index_clone`+`resolve_pin` (new sha != old pin sha ⇒ repo counted `updated`; absent clone ⇒ `cloned`).

- [ ] **Step 1: Write failing tests** (fixture: local origin repo with `skills/demo/SKILL.md` committed; set `git -C origin config uploadpack.allowFilter true`; clone URL = `file://<origin>`)

```rust
#[tokio::test]
async fn blobless_clone_has_tree_but_no_worktree_and_writes_pin() {
    // fixture origin on disk; cache = tempdir
    let partial = gitcache::ensure_index_clone(&cache, &repo).await.unwrap();
    assert!(partial);
    assert!(!index_clone_dir(&cache, "demo").join("skills/demo/SKILL.md").exists(),
        "blobless --no-checkout clone must not check out files");
    let sha = gitcache::resolve_pin(&cache, "demo").await.unwrap();
    let files = gitcache::list_skill_files(&index_clone_dir(&cache, "demo"), &sha).unwrap(); // Task 3 fn — stub here returning ls-tree output
    assert_eq!(files, vec!["skills/demo/SKILL.md"]);
}
```

Plus: fallback test (origin with `allowFilter=false` → `partial == false`, clone exists with worktree absent still `--no-checkout`), and two-pins test (Review Focus #3): pin sha1, advance origin + fetch + pin sha2, `ensure_pin_objects(sha1)` still Ok and `list_skill_files(sha1)` works.

- [ ] **Step 2: Run to verify fail** — `cargo test --test gitcache_test` → FAIL.

- [ ] **Step 3: Implement** `gitcache.rs` fns above + `list_skill_files` (shells `git -C <clone> ls-tree -r --name-only <sha>`, filters `SKILL.md` suffix, sorted). Rewrite `fetcher.rs` fetch flow to use them; wire `Fetcher::with_cache` from `main.rs::run_fetch` with `cache_dir` from Task 1 and `pin_lock_path = Some(repo_root.join(PIN_LOCK_FILE_NAME))`. Delete `"lib"` creation. Remove now-dead `clone_shallow`/`pull_repository` (their tests in `fetcher.rs` `mod tests::test_has_updates_logic` are replaced by gitcache tests).

- [ ] **Step 4: Run tests** — `cargo test --test gitcache_test --test fetcher_test` → PASS. Manual: `grep -rn '"lib"' src/components/fetcher.rs` → no cache-dir usage remains.

- [ ] **Step 5: Commit**

```bash
git add src/components/gitcache.rs src/components/fetcher.rs src/main.rs tests/gitcache_test.rs tests/fetcher_test.rs
git commit -m "feat(fetch): blobless index clones in shared cache with pinned SHAs"
```

---

### Task 3: Aggregate from pins (tree enumeration + on-demand blobs)

**Files:**
- Modify: `src/components/aggregator/mod.rs`, `src/components/gitcache.rs` (add `BlobReader`), `src/components/native_pipeline.rs` (`aggregate_to_output` call site only), `src/main.rs` (`run_aggregate_native` ~429)
- Test: `tests/aggregator_test.rs` (extend)

**Interfaces:**
- Consumes: Task 1 `PinLock::load`, Task 2 index clones.
- Produces (in `gitcache.rs`):
  - `pub struct BlobReader { /* child process handles */ }` with `pub fn spawn(cache_clone: &Path) -> Result<BlobReader, SkillManageError>` (starts `git -C <clone> cat-file --batch`, stdin/stdout piped) and `pub fn read_skill(&mut self, sha: &str, rel_path: &str) -> Result<String, SkillManageError>` — sends `<sha>:<rel_path>\n`, reads header (`<oid> blob <size>` or `missing`), reads exactly `<size>` bytes + LF, returns UTF-8 string. Batch protocol handled internally; one `BlobReader` per repo, dropped at repo end (kills child).
  - `pub fn github_raw_url(repo_url: &str, sha: &str, rel_path: &str) -> Option<String>` — parses `https://github.com/<owner>/<repo>(.git)` and `git@github.com:<owner>/<repo>(.git)`; returns `https://raw.githubusercontent.com/<owner>/<repo>/<sha>/<rel_path>`; `None` for any other host/form.
- Produces (in `aggregator/mod.rs`):
  - `pub fn parse_skill_content(content: &str, path: &Path) -> Result<SkillMetadata, SkillManageError>` — body of today's `parse_skill_md` minus file read; `parse_skill_md(path)` becomes read-file + delegate (local `src/` behavior unchanged).
  - `SkillMetadata` gains `repo_name: Option<String>, commit: Option<String>, rel_path: Option<String>, src_url: Option<String>` (all `#[serde(default)]`). **All struct literals must be updated** (`grep -rn "SkillMetadata {" src tests`) — literals in `parse_skill_content` set `repo_name/commit/rel_path/src_url = None` by default; the remote path fills them after parsing.
  - `pub async fn aggregate_from_pins(&self, cache_dir: &Path, pins: &PinLock) -> Result<CommandResult, SkillManageError>`:
    1. For each `pins.repos` values (sorted by name): `ensure_pin_objects` (Task 2) — failure ⇒ **Err abort** (systemic). `list_skill_files` — failure ⇒ Err abort.
    2. Per repo, `BlobReader::spawn`; per file: `read_skill` Ok → `parse_skill_content(content, Path::new("lib/<repo>/<rel>"))`, then set `repo_name=Some(repo)`, `commit=Some(sha)`, `rel_path=Some(rel)`, `src_url=github_raw_url(url, sha, rel)`; apply `rules::apply_rules` exactly as today. Read/parse Err → warn + skip-count++ (single-file failures never abort).
    3. Local `src/` scan: existing WalkDir over `Path::new("src")` only (drop `lib` from `source_roots`), same parse/rules path, new fields `None`.
    4. Merge + dedup exactly as today (name/description `HashSet`s over the combined, path-sorted list — sort key is the virtual path string so order matches the old WalkDir-sorted pipeline).
    5. If `pins.repos` is empty and no local skills found → today's `ConfigError("No SKILL.md files found…")`.
    6. Return `CommandResult::Aggregate { skills }`.
  - `Aggregator::aggregate(_force)` (old WalkDir-over-`lib` impl) is **deleted**; any remaining callers switch to `aggregate_from_pins`. (Check `grep -rn "\.aggregate(" src tests`.)
- `aggregate_to_output` change: replace `aggregator.aggregate(false)` with: load `PinLock::load(repo_root)` — if Err **and** `config.json` lists ≥1 repository (read via existing config helpers in `main.rs`? No — `native_pipeline` must not parse config; instead `aggregate_to_output` gains no new params: it attempts `PinLock::load`; on missing-lock error, fall back to **local-`src/`-only** aggregation by calling `aggregate_from_pins(cache_dir, &PinLock::default())` *only if* `src/` contains ≥1 `SKILL.md`, else propagate the "run fetch" error.) Cache dir = `skills_bank_cache_dir()`.
- `main.rs::run_aggregate_native`: unchanged except it now surfaces the pin-lock error verbatim (already returns `Err`).

- [ ] **Step 1: Write failing tests**

```rust
#[tokio::test]
async fn aggregate_from_pins_matches_working_tree_parse() {
    // fixture: origin with skills/demo/SKILL.md (frontmatter name/description) + pinned lock
    let result = agg.aggregate_from_pins(&cache, &pins).await.unwrap();
    let CommandResult::Aggregate { skills } = result else { panic!() };
    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].name, "demo");
    assert_eq!(skills[0].path, PathBuf::from("lib/demo-repo/skills/demo/SKILL.md"));
    assert_eq!(skills[0].commit.as_deref(), Some(sha.as_str()));
    assert_eq!(skills[0].src_url.as_deref(),
        Some("https://raw.githubusercontent.com/<owner>/<repo>/<sha>/skills/demo/SKILL.md"));
}

#[tokio::test]
async fn systemic_pin_failure_aborts() {
    // pin sha = 40 zeros, origin deleted after clone
    assert!(agg.aggregate_from_pins(&cache, &pins).await.is_err());
}
```

Use a fixture helper `make_origin_repo()` in the test file (init, config user, write `SKILL.md` with frontmatter, commit, `uploadpack.allowFilter true`) shared with Task 2 tests — copy the helper, do not add a shared test module (each `tests/*.rs` is its own crate).

- [ ] **Step 2: Run to verify fail** — `cargo test --test aggregator_test aggregate_from_pins` → FAIL.

- [ ] **Step 3: Implement** per Interfaces. `BlobReader` must handle the `--batch` protocol with buffered reads limited to the announced byte size (files ~10 KB typical; never read unbounded). On `missing` header return Err(GitError) for that file. Ensure child is killed on drop (spawn with `kill_on_drop` if using tokio process, or store `Child` and `kill()` in Drop — use `std::process` + threads or tokio; implementer's choice, must not leak/orphan on error paths).

- [ ] **Step 4: Run tests** — `cargo test --test aggregator_test` → PASS; then full suite compiles: `cargo build` (fix any remaining `.aggregate(` callers / `SkillMetadata` literals).

- [ ] **Step 5: Commit**

```bash
git add src/components/gitcache.rs src/components/aggregator/mod.rs src/components/native_pipeline.rs src/main.rs tests/aggregator_test.rs
git commit -m "feat(aggregate): enumerate git trees and read SKILL.md blobs on demand"
```

---

### Task 4: Routing artifacts carry `src_url` + `commit`; `src_path` = materialized cache path

**Files:**
- Modify: `src/components/native_pipeline.rs` (RoutingRow ~50-55, `write_native_artifacts` 1763-2096, manifest json ~1886-1894, router templates ~1669-1675 / 1993-1999 / 2086, persisted-routing normalization ~1293-1310, `normalize_src_path` 2150-2157, `resolve_repo_dir` 2118-2130), `src/components/aggregator/rules.rs` (only if a test shows path assumptions — expected none)
- Test: `tests/pipeline_test.rs` (extend), `tests/sync_test.rs` (routing rewrite assertions)

**Interfaces:**
- Consumes: Task 3 `SkillMetadata` new fields, Task 2 `materialized_dir`/`materialized_src_path`/`src_url` already on metadata.
- Produces:
  - `RoutingRow { skill_id, description, src_path, src_url, commit }` — column order exactly `skill_id,description,src_path,src_url,commit` (append-only). `src_url`/`commit` empty string when `None`. Remote rows: `src_path = materialized_src_path(repo, sha, rel_dir)` where `rel_dir` = parent dir of `rel_path`. Local `src/` rows: `src_path` unchanged (`normalize_src_path` as today), `src_url`/`commit` empty.
  - `skills-manifest.json` skill entries gain `"src_url"` and `"commit"` keys (same values; `null` when absent). `ReviewCandidate` gains `src_url`+`commit` too.
  - Symlink creation in `write_native_artifacts`: target = `materialized_dir(cache_dir, repo, sha, rel_dir)` (absolute) for remote rows; `create_link_atomic` as today — **dangling is not an error**; ignore failure only if target-parent missing is the cause? No: create parent dirs of link as today; link creation to a non-existent target is legal on Unix/Windows junctions-to-be — if `create_link_atomic` fails *because target missing*, create the empty materialized dir first (`create_dir_all`) so the link resolves to an empty dir placeholder? **Decision: do not pre-create.** If link creation fails due to missing target, log warning and continue (existing code already ignores symlink errors with `let _ =` at ~1907 — keep, add `eprintln!` warning).
  - Persisted-routing normalization (~1293): accept rows whose `src_path` starts with `materialized/` or is absolute-under-cache, in addition to `lib/`/`src/`. Old `lib/...` rows still match virtual-path `by_src` keys (Task 3) — no change there.
  - `resolve_repo_dir`: for `compute_git_info` in lock snapshot, remote repos resolve via cache clone (`index_clone_dir`); fall back to old `lib/`/`src/` paths if cache clone absent (snapshot only, non-fatal either way).
  - Router template copy — replace step 4/5 text at all three sites with exactly:

    ```
    4. Resolve the full skill: if the `src_path` file (relative to the skills-bank cache) exists, read it. Otherwise run `skills-bank materialize --routing <path-to-this-routing.csv> <skill_id>`, then read the materialized file. If `src_url` is non-empty you may fetch it directly instead (auxiliary files such as scripts still require materialize).
    5. Follow that SKILL.md as the source of truth.
    ```
    And the anti-hallucination line "ALWAYS load the actual SKILL.md from src_path before acting." becomes "ALWAYS load the actual SKILL.md (materialized cache file or src_url) before acting." Local-`src/` router text is the same generated hub routers (shared templates) — one text for all rows.

- [ ] **Step 1: Write failing tests**

```rust
#[test]
fn routing_csv_has_url_and_commit_columns() {
    // run aggregate_to_output over Task 3 fixture (file:// origin), then read a routing.csv
    let csv = std::fs::read_to_string(out.join("business/general/routing.csv"))…; // hub depends on fixture description; use glob over output instead
    let header = csv.lines().next().unwrap();
    assert_eq!(header, "skill_id,description,src_path,src_url,commit");
    assert!(csv.contains(&format!(",{},", sha)), "commit column carries pinned sha");
    assert!(csv.contains("materialized/demo-repo@"), "src_path is cache-relative materialized path");
}

#[test]
fn skill_symlink_points_into_cache_materialized_dir() {
    let link = find_skill_link(&out, "demo");
    let target = std::fs::read_link(&link).unwrap();
    assert!(target.to_string_lossy().contains("materialized/demo-repo@"));
}
```

(file:// origins ⇒ `src_url` empty per Global Constraints; the github URL format itself is unit-tested in Task 3 via `github_raw_url` direct asserts — add those asserts there if missing.)

- [ ] **Step 2: Run to verify fail** — `cargo test --test pipeline_test routing_csv` → FAIL.

- [ ] **Step 3: Implement** per Interfaces. Update every `RoutingRow {…}` construction (grep) and `ExistingRoutingRow` (add `#[serde(default)] src_url/commit` so old CSVs still *parse* for persisted assignments).

- [ ] **Step 4: Run tests** — `cargo test --test pipeline_test --test sync_test` → PASS.

- [ ] **Step 5: Commit**

```bash
git add src/components/native_pipeline.rs tests/pipeline_test.rs tests/sync_test.rs
git commit -m "feat(routing): pinned src_url+commit columns, cache-based src_path and symlinks"
```

---

### Task 5: Staged publish — abort keeps previous output

**Files:**
- Modify: `src/components/native_pipeline.rs` (`write_native_artifacts` opening ~1768-1771, plus `aggregate_to_output` call)
- Test: `tests/pipeline_test.rs` (extend)

**Interfaces:**
- Consumes: Task 4 artifacts writing.
- Produces:
  - `fn publish_output_dir(stage: &Path, dest: &Path) -> Result<(), SkillManageError>` — if `dest` exists: rename `dest` → `dest.with_extension("old-<pid>")` sibling trash; rename `stage` → `dest`; remove trash dir. If stage missing → Err, dest untouched. On rename failure mid-swap, best-effort restore trash → dest.
  - `write_native_artifacts` writes into staging sibling `<output_dir>.stage-<pid>` (create fresh, remove if stale), runs all existing writes there, then `publish_output_dir`. **No `remove_dir_all(output_dir)` at start.** Any `?` before publish removes staging dir and leaves old output intact.
  - Note: `load_existing_assignments(output_dir)` in `aggregate_to_output` reads the *old* published output before staging — unchanged, works because publish happens last.

- [ ] **Step 1: Write failing tests**

```rust
#[test]
fn failed_aggregate_keeps_previous_output() {
    // publish a good output with sentinel file; then aggregate with bogus-sha pin (Task 3 systemic case)
    // via aggregate_to_output; assert Err AND sentinel still present AND no .stage-* dirs remain
}

#[test]
fn publish_replaces_dest_and_missing_stage_is_error() {
    // publish_output_dir(missing_stage, dest) -> Err, dest intact
    // publish_output_dir(real_stage, dest) -> dest == stage contents, stage gone
}
```

- [ ] **Step 2: Run to verify fail** — FAIL (function missing / old destructive behavior).

- [ ] **Step 3: Implement** per Interfaces. Staging dir naming must be unique per process (`std::process::id()`); clean stale `.stage-*` siblings for same output name at start (best-effort `remove_dir_all`).

- [ ] **Step 4: Run tests** — `cargo test --test pipeline_test` → PASS.

- [ ] **Step 5: Commit**

```bash
git add src/components/native_pipeline.rs tests/pipeline_test.rs
git commit -m "feat(aggregate): staged publish so failures keep last good output"
```

---

### Task 6: `materialize` command

**Files:**
- Create: `src/components/materialize.rs`
- Modify: `src/components/mod.rs`, `src/main.rs` (`run()` dispatch ~191-204, `print_help` ~329)
- Test: `tests/materialize_test.rs` (new)

**Interfaces:**
- Consumes: Task 2 (`index_clone_dir`, `ensure_pin_objects`, blobless clone bootstrap), Task 4 routing schema.
- Produces:
  - `pub fn materialize_skill(cache_dir: &Path, repo_name: &str, sha: &str, skill_rel_dir: &str) -> Result<PathBuf, SkillManageError>`:
    1. `dest = <cache>/materialized/<repo>@<sha>/<skill_rel_dir>`; if `<dest>/.skills-bank-materialized` exists with content `<sha>` and `<dest>/SKILL.md` exists → return `dest` (no-op).
    2. Else `ensure_pin_objects` for the clone (clone must exist; caller bootstraps if needed), then `git -C <clone> archive <sha> -- <skill_rel_dir>` → capture stdout bytes; extract via system `tar -x -C <staging>` (spawn `tar` with stdin from archive bytes; if `tar` spawn fails → `GitError("materialize requires 'tar' on PATH…")`).
    3. Write marker `<staging>/<skill_rel_dir>/.skills-bank-materialized` = `<sha>\n` *inside the extracted skill dir* (i.e. after extraction at `<staging>/<skill_rel_dir>/`), then atomic-swap staging skill dir → `dest` (reuse pattern: rename existing dest to trash, rename in, delete trash).
    4. Return `dest`.
  - `pub fn materialize_from_routing(routing_csv: &Path, skill_id: &str, cache_dir: &Path) -> Result<PathBuf, SkillManageError>`:
    1. Parse CSV (headers must include `commit`; missing → `ConfigError("routing.csv <path> uses the old schema (no commit column). Re-run 'skills-bank fetch && skills-bank aggregate && skills-bank sync'.")` — Review Focus #5).
    2. Find row `skill_id` (not found → ConfigError listing count searched).
    3. Row with empty `commit` (local `src/` row): resolve `src_path` relative to cwd; if file exists return its parent dir; else Err.
    4. Remote row: repo name + sha parsed from `src_path` (`materialized/<repo>@<sha>/…`); `skill_rel_dir` = src_path dir minus `materialized/<repo>@<sha>/` prefix. If index clone absent: bootstrap from `src_url` when non-empty (derive `https://github.com/<owner>/<repo>.git`, blobless clone via Task 2 `ensure_index_clone` with a synthetic `Repository{branch: None}`); if `src_url` empty and clone absent → Err("run 'skills-bank fetch' in the skills-bank project…").
    5. Delegate to `materialize_skill`.
  - CLI (in `main.rs::run`, handled **before** `discover_repo_root()`):
    `skills-bank materialize [--routing <path>] <skill_id>...` — routing path from `--routing`, else env `SKILLS_BANK_ROUTING_CSV`, else `<repo_root>/skills-aggregated/**/routing.csv` search after root discovery (first match containing the skill_id wins; iterate sorted). Prints materialized path per skill; exit 1 on first error. `--all` flag: materialize every row of the given routing file (or all routing.csv under output when project-local).
    Help text gains a `materialize` line.

- [ ] **Step 1: Write failing tests**

```rust
#[test]
fn materialize_extracts_skill_with_aux_files_and_is_idempotent() {
    // fixture origin: skills/demo/{SKILL.md, scripts/run.sh}; blobless cache clone; pin sha
    let dest = materialize_skill(&cache, "demo-repo", &sha, "skills/demo").unwrap();
    assert!(dest.join("SKILL.md").exists());
    assert!(dest.join("scripts/run.sh").exists());
    let mtime = std::fs::metadata(dest.join("SKILL.md")).unwrap().modified().unwrap();
    let dest2 = materialize_skill(&cache, "demo-repo", &sha, "skills/demo").unwrap();
    assert_eq!(dest, dest2);
    assert_eq!(mtime, std::fs::metadata(dest.join("SKILL.md")).unwrap().modified().unwrap());
}

#[test]
fn materialize_old_schema_routing_gives_migration_error() {
    // write 3-column routing.csv fixture
    let err = materialize_from_routing(&old_csv, "demo", &cache).unwrap_err();
    assert!(err.to_string().contains("old schema"), "{err}");
}
```

- [ ] **Step 2: Run to verify fail** — `cargo test --test materialize_test` → FAIL.

- [ ] **Step 3: Implement** per Interfaces. Extraction: write archive bytes to child stdin of `tar -x` (no temp tar file). Symlink safety: rely on git archive output (trusted origin repo) — no extra sanitization in v1; note in code comment.

- [ ] **Step 4: Run tests** — `cargo test --test materialize_test` → PASS; manual: `cargo run -- materialize --help`-equivalent `skills-bank --help` shows materialize line.

- [ ] **Step 5: Commit**

```bash
git add src/components/materialize.rs src/components/mod.rs src/main.rs tests/materialize_test.rs
git commit -m "feat(materialize): on-demand skill extraction by skill_id with --routing support"
```

---

### Task 7: Doctor + sync rewrite + legacy `lib/` handling

**Files:**
- Modify: `src/components/diagnostics.rs` (Repository Cache check ~420-543, V12 `validate_routing_src_paths` ~604-660, plus its tests), `src/components/native_pipeline.rs` (`rewrite_routing_csv_to_absolute` 1258-1319 + call site in `sync_output_to_targets`), `src/main.rs` (`cleanup-legacy` ~754, help)
- Test: `tests/tests.rs`, `tests/sync_test.rs` (diagnostics/sync suites)

**Interfaces:**
- Consumes: Tasks 1–4 (cache layout, pin lock, new routing schema).
- Produces:
  - Doctor "Repository Cache" check: PASS when cache dir exists and every `PinnedRepo` in project lock has an index clone with the pinned sha verifiable (`git rev-parse --verify <sha>^{commit}`); FAIL listing missing repos with fix hint `Run 'skills-bank fetch'`. If no pin lock exists: check result = FAIL with same hint **only when** `config.json` has repositories; if config has zero repos, PASS ("no remote repos configured").
  - New informational check "Legacy lib/ directory": if `<project>/lib` exists → status PASS-with-warning-text `"lib/ is no longer used; delete it to reclaim space (aggregate now reads from the cache)"` (must not lower health score below 100, since `main.rs` doctor bails below 100). If absent → PASS `"not present"`.
  - V12 `validate_routing_src_paths`: per row — has `commit` (new schema): verify `src_url` empty OR contains `/<commit>/`; verify `src_path` starts with `materialized/`; if the materialized file exists under cache, fine; if not materialized, count as *unmaterialized* (reported in check description, not a failure). No `commit` column (old schema) → single FAIL `"routing.csv uses old schema; re-run fetch && aggregate && sync"`. Local rows (empty commit, `src/` prefix) keep repo-root-relative resolution as today.
  - `rewrite_routing_csv_to_absolute`: signature gains `cache_dir: &Path`; rows with `src_path` starting `materialized/` → rewritten to `<cache_dir>/<src_path>` absolute (forward-slash normalized); existing `lib/`/`src/` handling and absolute passthrough unchanged. Update its call site in `sync_output_to_targets` (pass `skills_bank_cache_dir()`).
  - `cleanup-legacy`: after existing legacy cleanup, if `lib/` exists print: `"lib/ is no longer used by fetch/aggregate (remote cache). After a successful aggregate you can delete it manually: rm -rf lib"`. **Never auto-delete.**

- [ ] **Step 1: Write failing tests** — update/add in diagnostics tests: cache-check PASS with fixture cache+lock; FAIL when lock present but clone missing (assert message contains repo name); V12 unmaterialized row does not fail; V12 old-schema fixture fails with "old schema"; legacy-lib check text when `lib/` present. Sync test: routing rewrite turns `materialized/r@sha/...` into absolute cache path, leaves `src_url` untouched.

- [ ] **Step 2: Run to verify fail** — `cargo test diagnostics sync` (adjust filter to actual test names) → FAIL.

- [ ] **Step 3: Implement** per Interfaces.

- [ ] **Step 4: Run tests** — `cargo test --test tests --test sync_test` → PASS.

- [ ] **Step 5: Commit**

```bash
git add src/components/diagnostics.rs src/components/native_pipeline.rs src/main.rs tests/tests.rs tests/sync_test.rs
git commit -m "feat(doctor/sync): cache+pin checks, materialized path rewrite, lib deprecation notice"
```

---

### Task 8: End-to-end verification + docs

**Files:**
- Create: `tests/remote_cache_e2e_test.rs`
- Modify: `README.md` (Quick Start steps 2–3, Commands table + `materialize` row, Project Structure `lib/` note), `AGENTS.md` (3-hop discovery: `src_path` cache-relative → `materialize`/`src_url`; remove "points to lib/.../SKILL.md"), `docs/architecture.md` (fetch/cache paragraph if present)

**Interfaces:**
- Consumes: Tasks 1–7 complete binary.

- [ ] **Step 1: Write failing E2E test** — fixture project in tempdir: `config.json` with 2 `file://` repos (each: one skill with frontmatter + one aux file; one repo has 2 skills), run binary via `assert_cmd` with `SKILLS_BANK_CACHE_DIR=<temp>` and cwd=fixture project:
  1. `fetch` → assert `<cache>/repos/<name>` exists for both; assert **no** `lib/` in project; assert `.skills-bank.lock.json` has 2 entries with 40-hex shas.
  2. `aggregate` → assert `skills-aggregated/AGENTS.md` exists; some `routing.csv` contains `materialized/<repo>@<sha>/` and the sha in `commit`; skill symlink exists and **dangles**; no `lib/` created.
  3. Copy one `routing.csv` to a *different* temp dir (simulating synced copy); run `materialize --routing <copied> <skill_id>` with cwd=that other dir → aux file exists under cache; symlink from step 2 now resolves (dangling check flips).
  4. `doctor` → exit 0.
  5. Second `aggregate` with origin deleted → exit non-zero, `skills-aggregated/` from step 2 still intact (Task 5 contract at binary level).

- [ ] **Step 2: Run to verify fail** — `cargo test --test remote_cache_e2e_test` → FAIL (missing pieces docs-only shouldn't fail; failures here mean earlier tasks incomplete — fix forward in the owning task, not by weakening this test).

- [ ] **Step 3: Implement** — test only + docs edits per Files. README: replace "`fetch` Clone or update configured source repositories" / "local source-repository cache in `lib/`" wording with cache description; add `materialize` to commands table. AGENTS.md hop 3: "read `src_path` (cache-relative materialized path — run `skills-bank materialize --routing <this routing.csv> <skill_id>` if not yet downloaded) or `src_url`".

- [ ] **Step 4: Run full verification**

Run: `cargo test && cargo fmt --check`
Expected: all tests PASS (note any pre-existing failures by checking `git stash` baseline only if a failure looks unrelated — do not leave red).

- [ ] **Step 5: Commit**

```bash
git add tests/remote_cache_e2e_test.rs README.md AGENTS.md docs/architecture.md
git commit -m "test(e2e): remote-cache pipeline end to end + docs for cache/materialize"
```

---

## Self-Review Notes (author, pre-handoff)

- **Spec coverage:** §6.1 fetch→indexing = Tasks 1–2 (incl. fallback §10/Q6); §6.2 aggregate from trees/blobs + systemic abort + staged publish = Tasks 3+5 (Q5); §6.3 routing schema/URLs/router copy = Task 4; §6.4 materialize = Task 6; §6.5 doctor/sync/migration = Task 7; §8 verification oracle = Task 3 same-metadata test + Task 8 E2E. §5.3 cache resolution = Task 1. Non-goals respected: classification/dedup/sync targets untouched (§6.6), `src/` local skills retained (Task 3), no auto-delete of `lib/` (Task 7).
- **Type consistency:** `PinLock/PinnedRepo` (T1) used in T2/T3/T7 with identical field names; `materialized_src_path`/`materialized_dir`/`index_clone_dir` (T2) reused in T4/T6; `SkillMetadata` fields (T3) consumed in T4; `publish_output_dir` (T5) internal to pipeline. `Fetcher::with_cache` (T2) is the only constructor change; `Fetcher::new` preserved for tests.
- **Step scan:** each step names exact signatures, file:line anchors, commands, and expected output; code bodies are given only where the test + signature do not determine the answer (cache layout, router copy, marker semantics — all in Interfaces).
- **Proportion:** plan is intentionally interface-heavy; no full function transcripts.
