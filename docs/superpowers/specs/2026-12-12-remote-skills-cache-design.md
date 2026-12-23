# Design: Remote Skill References with Lazy Local Cache (Option C)

Date: 2026-12-12
Status: Ready for human partner approval (builder-check questions resolved, §9–§10)
Chosen approach: **C — hybrid: pinned URL references + on-demand materialization into a shared cache outside the project**, with decisions: **pinned commit** and **materialize on demand per skill**.

---

## 1. Intent and why

`skills-bank` currently shallow-clones 122 repositories from `config.json` into a project-local `lib/` directory (measured on the maintainer machine: **2.4 GB**, of which ~751 MB is `.git` packs and ~900 MB+ is content the pipeline never uses — docs, images, tests, binaries). Every fresh setup pays the full clone time and disk cost before aggregation can even start (observed in session screenshots: single repos of 519 MB / 301 MB / 151 MB).

Measured usage of `lib/` by the current pipeline:

- `Aggregator::aggregate` (`src/components/aggregator/mod.rs`) only reads `SKILL.md` files: frontmatter (`name`, `description`, `hub`, `sub_hub`, `tags`/`triggers`) plus the first 1,500 chars of body for classification fallback. All `SKILL.md` files total **118 MB** across 11,097 files.
- `write_native_artifacts` (`src/components/native_pipeline.rs`) creates one symlink per *retained* skill dir (3,839 skills survive dedup/classification per `hub-manifests.csv`) pointing into `lib/` — these symlinks are how agents reach auxiliary files (scripts/references/assets). 4,151 of 11,097 skill dirs have auxiliary files (34,865 files); those auxiliaries are needed at **run time by the skill**, not by the pipeline.
- `sync` (hub-only mode, the default) copies only hub router `SKILL.md` files + per-sub-hub `routing.csv` to agent targets (`~/.config/opencode/skills`, `~/.claude/skills`, …). Per-skill symlinks are **not** synced. The agent then reads the real skill via the `src_path` column of `routing.csv` (relative to repo root) or via the `skills-aggregated/` symlink tree.

Why remote references, Superpowers-style: Superpowers is not vendored into user projects; OpenCode's plugin system fetches it into a cache outside the project (`~/.cache/opencode/npm/git-superpowers-…/node_modules/superpowers/skills/`) and skill discovery then reads local paths. Agent skill loaders (OpenCode, Claude, Cursor, Copilot) scan local directories only — none of them load a skill directly from a URL. So "invoke from the internet link" in practice always means: **canonical URL reference + fetch-to-local-cache on use**. This design adopts exactly that model: `lib/` inside the project disappears; a shared cache outside the project replaces it; skill folders are materialized lazily, only when actually used.

## 2. Goals / non-goals / anti-goals

**Goals**

1. Eliminate project-local `lib/` clones. Fresh setup = blobless index clones (trees only) + on-demand `SKILL.md` blobs (~118 MB worst case, cached and shared across runs/projects).
2. Cut first-run time and disk by an order of magnitude vs. today's 2.4 GB full shallow clones.
3. Keep every current consumer working unchanged: hub-router sync to OpenCode/Claude/Cursor/Copilot/Hermes/Antigravity, dedup + classification pipeline, `doctor`, `release-gate`.
4. Reproducible routing: every reference pinned to an exact commit SHA recorded at fetch time; re-running aggregate against the same pins produces identical `routing.csv`.
5. Full offline capability **after** a skill is materialized (auxiliary files included).

**Non-goals**

- Changing classification rules, dedup strategy, hub/sub-hub taxonomy, or LLM classification.
- Changing sync targets or the hub-only sync model.
- Removing support for manually vendored local skills under `src/` (aggregate currently scans `src/` + `lib/`; `src/` local scanning stays).
- Supporting non-git skill sources (tarballs, arbitrary HTTP registries).
- Eager materialization of all skills (explicitly rejected by partner decision; see §5).

**Anti-goals** (failure even if it "works")

- Silent drift: links following moving HEAD so the same `routing.csv` means different content on different days.
- Breaking the 37% of skills with auxiliary files by referencing `SKILL.md` alone over HTTP with no local materialization path.
- Re-downloading the world on every run (cache must be reused across runs and projects on the same machine).
- Making agents model-guess skill content from `description` alone (existing anti-hallucination guardrails in generated routers stay).

## 3. Constraints

- Agent skill discovery is local-filesystem only (OpenCode `~/.config/opencode/skills/*/SKILL.md`, Claude, Cursor, Copilot equivalents). A URL is data for the agent, not a loadable skill — the generated router instructions must tell the agent how to resolve URL → local file (`materialize` command or direct fetch).
- GitHub supports partial clone (`--filter=blob:none`, promisor remotes): blobs are fetched lazily on first access (`git cat-file`, `git show`, `git archive`, checkout). This avoids GitHub API rate limits entirely — enumeration and blob fetch go through the git protocol, not `api.github.com`.
- `git clone --filter` over `file://` (used by existing tests with local origins) requires server-side `uploadpack.allowFilter`; tests may need a no-filter fallback path. Builder must handle this (see §7, left to builder).
- Current code hard-codes `lib/` as cache dir (`PRIMARY_REPO_CACHE_DIR` in `src/components/fetcher.rs`), validates `src_path` values must start with `lib/` or `src/` (`native_pipeline.rs` persisted-routing normalization ~line 1300), and `doctor` checks `lib/` contents (Repository Cache check + V12 `src_path` resolution, `src/components/diagnostics.rs`). All of these change.
- Windows: symlink/junction handling already exists (`create_link_atomic`); cache paths must go through the same helpers. Materialized dirs in cache are real directories; links from `skills-aggregated/` point at them.

## 4. Approaches considered

**A. Pure URL pointers, nothing downloaded ever.** `routing.csv` `src_path` becomes a `raw.githubusercontent.com` URL; agents fetch with webfetch each time.
Rejected: OpenCode's `skill` tool never sees these skills (local scan only); auxiliary files (scripts/references, 37% of skills) break because `SKILL.md` references them by relative path; no offline use; works only for agents with a fetch tool and instructions to use it.

**B. Blobless + sparse clone kept inside project `lib/`.** Keep clones in `lib/`, but `--filter=blob:none --sparse`, then set sparse patterns to discovered skill dirs.
Viable and much smaller (~716 MB worst case all skill dirs incl. auxiliaries; trees-only until checkout). Rejected as the *final* state because `lib/` stays in the project, first aggregate still checks out every skill dir, and the cache cannot be shared across projects. Retained as a possible interim step, but partner chose C directly.

**C. Pinned URL references + lazy shared cache outside the project (CHOSEN).**
Index clones (blobless, no checkout) live in a machine-wide cache; enumeration and `SKILL.md` parsing read blobs on demand from those clones; `routing.csv` carries canonical URLs pinned to commit SHAs; individual skill folders are materialized into the cache on demand (`skills-bank materialize`), producing real local dirs (with auxiliaries) that `skills-aggregated/` symlinks target. Same shape as Superpowers-via-npm-cache.

## 5. Decisions made by the partner

1. **Pinned commit**: each repo's HEAD SHA is recorded at fetch/index time (in `.skill-lock.json`, which already stores per-repo git info via `compute_git_info`). All URLs and blob reads use that SHA. Updating pins happens only on re-running `fetch`. (Chosen over "always latest HEAD".)
2. **Materialize on demand**: skill folders are downloaded only when used, via a new `materialize` command (and as fallback the agent can fetch the `src_url` directly). Aggregate does **not** check out all 3,839 retained skill folders. (Chosen over eager materialization at aggregate time.)
3. Cache location: machine-wide, outside the project, following XDG conventions (`$XDG_CACHE_HOME/skills-bank` or `~/.cache/skills-bank`), overridable by env var and/or `config.json`. Exact env var name (`SKILLS_BANK_CACHE_DIR` proposed) and config key are builder's call (§7), defaults must work with no configuration.

## 6. The design

### 6.1 Fetch becomes indexing

- `skills-bank fetch` no longer creates working-tree clones in `lib/`. For each repository in `config.json` (dedup rules unchanged), it maintains a blobless clone at `<cache>/repos/<name>`:
  `git clone --filter=blob:none --depth 1 --single-branch --no-tags --no-checkout <url> <cache>/repos/<name>` (branch handling as today).
- Updates reuse the existing logic shape: `git fetch --depth 1 origin [<branch>]`, compare `HEAD` vs `FETCH_HEAD`; if changed, move the pin (reset/update ref) and record new SHA. The authoritative pin SHA per repo lives in the per-project lock file (§9 Q1); the generated `skills-aggregated/.skill-lock.json` snapshot is extended with the same pinned `sha` for existing consumers.
- **Remote fallback (partner decision, §10):** if a server rejects partial clone (no `uploadpack.allowFilter`) or the blobless clone fails for protocol reasons, `fetch` falls back to a full-depth clone *in the cache* for that repo (with a loud warning naming the repo and fallback). The repo then works fully via materialization. All 122 current `config.json` entries are public `github.com` remotes, so this path is for `add-repo`-added/self-hosted remotes. For such fallback or non-GitHub remotes, `src_url` is **omitted** (empty) rather than emitted as a link the agent cannot anonymously fetch — §6.3 router step (3) applies only when `src_url` is present; materialize is the resolver otherwise. Private GitHub repos cloned with credentials get the same treatment: no `src_url` emitted (a raw URL would 404 for the agent).
- Concurrency (4 parallel fetches, semaphore) and progress reporting stay as-is.
- Result: cache holds only trees/commits for 122 repos — tens of MB, not GB. No blobs until read.

### 6.2 Aggregate reads blobs on demand

- Enumeration: `git ls-tree -r --name-only <pinned_sha>` per cached repo → all `SKILL.md` paths (replaces `WalkDir` over `lib/`). Local `src/` vendored skills keep today's filesystem scan.
- Content: for each `SKILL.md` path, read the blob via `git cat-file` at the pinned SHA. Git's promisor mechanism lazily fetches exactly that blob from origin. Implementation note for builder: use a persistent `git cat-file --batch` process per repo (or batch multiple repos) instead of spawning one process per file (11k files). Parsing (frontmatter via existing `parse_skill_md` logic) then operates on the fetched string; classification, dedup, LLM passes unchanged.
- `SkillMetadata.path` (currently a real `PathBuf`) becomes a **virtual path** `lib/<repo>/<relpath>` — deliberately identical in form to today's working-tree paths (§9, Q4). Rules infer hub from the segment after `lib` (`rules.rs`), the LLM cache hashes the repo-relative path (`src/components/llm/cache.rs`), dedup tie-breaks on sorted path order, and manual-override/persisted routing matches normalized `src_path` — preserving the virtual form keeps classification, LLM cache hits, and dedup winners bit-identical to the clone-based pipeline at equal pins, with no re-billing. Only blob *reading* (§6.2) uses git; nothing downstream touches the filesystem at that virtual path. `skill_repo_name` keeps working unchanged on the virtual form; a cache clone lookup maps repo name → `<cache>/repos/<name>` separately.
- Failure modes (partner decision, §10): a blob fetch failure for one file = skip that skill with a warning (today's parse-error behavior). But **systemic failure aborts**: if enumeration or blob fetch fails for a whole repo (offline run, origin unreachable, promisor fetch erroring en masse), aggregate aborts *before* replacing `skills-aggregated/` — the previous output stays intact and the error tells the user to fix connectivity and re-run. Builder implements this by staging: write new artifacts to a temp/staging dir and swap into place only on full success (today `write_native_artifacts` deletes the output dir up front at `native_pipeline.rs:1768-1771`; that ordering must change so an abort cannot destroy the last good output). Enumeration scope is exactly `config.json` repos that are fetched and pinned in the project lock (§9 Q5) — never whatever else happens to be in the shared cache.

### 6.3 Routing artifacts carry URLs

- `routing.csv` (per sub-hub, the file agents actually consume) gains columns: `src_url` (canonical `https://raw.githubusercontent.com/<owner>/<repo>/<pinned_sha>/<path>`) and `commit` (the pinned SHA). `src_path` semantics change to the **materialized cache path**, cache-root-relative at aggregate time (e.g. `repos/<name>@<sha>/<skilldir>/SKILL.md` — exact layout builder's call, §7) and **rewritten to absolute at sync time for global targets**, extending today's `rewrite_routing_csv_to_absolute` (§9, Q3). `src_url`+`commit` are the portable resolvers on any machine; the absolute cache path is the fast path on this machine. Local `src/` rows keep their existing repo-root-relative form — the column then has two documented bases (cache rows: cache-relative→absolute-on-sync; local rows: repo-root-relative), and `doctor`/persisted-routing must know which base a row uses (distinguishable by prefix, as today). The same fields are added to `skills-manifest.json` entries; `skills-index.json`/`subhub-index.json` unchanged in shape.
- URL derivation: parse owner/repo from the `config.json` git URL (all current entries are `github.com`; handle `.git` suffix and optional branch). For a non-GitHub remote, `src_url` is empty and resolution is materialize-only — document this, do not fabricate URLs.
- Persisted-routing fallback in `native_pipeline.rs` (~line 1293-1310) currently drops rows whose `src_path` doesn't start with `lib/` or `src/`; update the allowlist to accept cache-relative paths and URL-bearing rows.
- **Generated router instructions** (hub `SKILL.md` + master `AGENTS.md` templates in `native_pipeline.rs`): step "read the full skill from `src_path`" becomes: (1) if the materialized cache file exists, read it; (2) else run `skills-bank materialize <skill_id>` then read it; (3) or fetch `src_url` directly (note: auxiliary files require materialization). Anti-hallucination guardrails unchanged in spirit.

### 6.4 Materialize on demand

- New CLI command: `skills-bank materialize <skill_id> [skill_id...]` (and `--all` for retained skills, for eager prefetch when wanted). Resolution: skill_id → row in current `routing.csv` artifacts (or hub-manifests) → repo + pinned SHA + repo-relative skill dir.
- Mechanics: extract that one directory at the pinned SHA from the blobless clone into `<cache>/materialized/<name>@<sha>/<skilldir>/`, fetching only its blobs. Recommended mechanism: `git archive <sha> -- <skilldir>` piped to extraction (deterministic, doesn't mutate the index clone's worktree), with a completion marker so re-runs are no-ops. `git sparse-checkout` in a dedicated worktree per repo@sha is an acceptable alternative; builder chooses based on test experience (§7), but the observable contract is fixed: after success, `<skilldir>/SKILL.md` + auxiliaries exist in cache, works offline thereafter.
- `skills-aggregated/<hub>/<sub_hub>/<skill_id>` symlinks (created during aggregate as today, via `create_link_atomic`) point at the materialized cache dir. Before materialization the symlink is dangling — this is expected and stated in router instructions. Aggregate must not fail when creating links to not-yet-materialized dirs.
- Idempotent and safe to re-run; concurrent materialization of the same skill is last-writer-wins via atomic rename (reuse `atomicity` helpers' staged-rename pattern from `sync_dir_atomic`).

### 6.5 Doctor, sync, migration

- `doctor`: "Repository Cache (lib/)" check → cache-dir check (exists / index clones present for pinned repos); V12 `src_path` resolution → validate `src_url` is well-formed against the repo URL + pin, and `src_path` resolves **if** materialized (missing materialization is a warning state, not corruption, since on-demand is the design). Exact severities builder's call within those bounds.
- `sync`: unchanged externally (hub routers + `routing.csv` copied; `routing.csv` now contains URLs so synced copies remain resolvable from any project/machine — a portability improvement over today's repo-root-relative `lib/...` paths, which broke when `skills-aggregated/` was copied elsewhere).
- `cleanup-legacy` / migration: `lib/` is no longer read by fetch/aggregate. Provide a one-time migration path: after first successful remote aggregate, `lib/` can be deleted; `cleanup-legacy` (or doctor warning) should flag a stale project-local `lib/` as removable. Deleting the user's existing `lib/` automatically is **not** in scope without their explicit go-ahead at implementation time.
- `src/components/syncer.rs` (legacy `src/`-based sync) is untouched; it operates on local `src/` skills only.

### 6.6 What stays identical

Dedup (exact + LLM semantic), keyword rules + conflict resolution, LLM classification with provider fallbacks, hub/sub-hub taxonomy, `--dry-run` semantics for sync, `.skill-lock.json` role (extended with pins, not replaced), hub-only sync token economics (4 routers, 16+ `routing.csv`).

## 7. Left to the builder

- Exact cache layout under the cache root (e.g. `repos/<name>@<sha>/…` vs `materialized/…`), env var + `config.json` override names/defaults, honoring `XDG_CACHE_HOME`.
- `cat-file --batch` process management per repo; parallelism tuning for blob fetches (existing rayon parse stage can stay).
- Materialize mechanism: `git archive` extraction vs sparse-checkout worktree; marker file design.
- Whether `SkillMetadata` gains an explicit repo field or path-component parsing is extended.
- `file://` test remotes: `--filter` needs `uploadpack.allowFilter=true` on the test origin (or a no-filter fallback clone in tests). Production GitHub remotes support partial clone.
- Exact column order in `routing.csv` (append `src_url,commit` at end to minimize breakage for existing CSV readers); diagnostics severities (§6.5).
- Whether `fetch --dry-run` still just reports (it should).

## 8. Verification sketch (for the plan, not built here)

- Unit/integration: fetcher against a local origin repo (blobless clone created, pin recorded, update detected); aggregator over a blobless cache repo yields same metadata as over a working-tree clone of the same SHA; materialize extracts exactly one skill dir incl. an auxiliary file and is idempotent; routing.csv rows carry `src_url` containing the pinned SHA.
- E2E smoke: on a copy of current `config.json`, `fetch && aggregate` completes with **no `lib/` created**, `skills-aggregated/` produced, one `materialize` makes a previously-dangling symlink resolve, `doctor` passes, and a synced hub router + `routing.csv` resolve a skill by URL and by materialized path.
- Regression: existing test suite (`cargo test`) updated for new `src_path` allowlist and doctor checks; local `src/` vendored-skill scanning still covered.

## 9. Builder-check resolutions

A fresh reviewer subagent checked this design against the source and raised 7 questions. Sorted into three piles:

**Answered already by the project/conversation** — pinned-at-fetch + on-demand (§5) already fixed the direction; §9 below only settles mechanics.

**Designer's calls (settled here, partner may correct):**

- **Q1 Pin authority & multi-project sharing.** Authoritative pin = a new per-project lock file at the project root (working name `.skills-bank.lock.json`; builder picks final name/path consistent with repo conventions), written by `fetch`, read by `aggregate`/`materialize`. It maps repo name → pinned SHA + branch + URL. The generated `skills-aggregated/.skill-lock.json` remains a snapshot copy (existing consumers keep working) but is **not** authoritative. Standalone `aggregate` with a missing lock, or a lock SHA for which objects cannot be obtained, fails with a clear "run `skills-bank fetch`" error — it never silently re-pins to cache HEAD. In the shared cache clone, each pin is retained as a git ref (e.g. `refs/skills-bank/pin/<sha>`) so `git gc` cannot prune another project's pinned trees; if objects are still missing, `git fetch origin <sha>` (GitHub allows fetching reachable SHAs) restores them. Two projects with different pins for the same repo therefore coexist in one clone.
- **Q2 Where `materialize` runs.** Today's root discovery (`discover_repo_root`, `main.rs`) requires cwd inside a skills-bank checkout — useless to an agent in a user project reading a synced copy. Contract: `skills-bank materialize` accepts `--routing <path/to/routing.csv>` (authoritative artifact set = that file's directory tree) and/or env `SKILLS_BANK_ROUTING_CSV`; with neither, it falls back to today's project-local discovery (cwd in checkout → `skills-aggregated/`). Root discovery is bypassed when `--routing`/env is given. On cache miss for the repo, materialize bootstraps the index clone from the row's `src_url` (GitHub owner/repo@sha) when possible; otherwise it errors clearly telling the user to run `fetch` in the skills-bank project. Router template text (§6.3) must use the `--routing` form relative to the `routing.csv` the agent is reading.
- **Q3 `src_path` base after sync.** As amended in §6.3: cache-root-relative at aggregate, rewritten absolute at sync for global targets (extending `rewrite_routing_csv_to_absolute`), `src_url`+`commit` portable everywhere; local `src/` rows unchanged. Doctor V12 validates accordingly per row kind.
- **Q4 Bit-identical behavior.** Required, not optional drift: virtual `lib/<repo>/<relpath>` identity is preserved through rules/LLM-cache/dedup/overrides (§6.2 as amended), so the §8 same-metadata oracle stands and no LLM re-billing occurs.
- **Q7 Old-schema artifacts.** Clean break with explicit migration errors: old 3-column `routing.csv` rows (no `src_url`/`commit`) encountered by `materialize`, `doctor`, or persisted-routing produce a clear "old schema — re-run `fetch && aggregate && sync`" error. No dual-read resolution semantics for rows that cannot resolve remotely anyway.

**Partner's calls (answered 2026-12-12, folded into §6.1/§6.2):**

- **Q5 Aggregate failure policy → abort, keep old output.** Single-file blob failures still skip-with-warning, but repo-level/systemic failure (offline run, origin unreachable) aborts before replacing `skills-aggregated/` (staged write + swap; §6.2). Enumeration scope settled as in §6.2 (only `config.json` ∩ fetched ∩ pinned).
- **Q6 Non-partial-clone / private remotes → full-clone fallback in cache.** Server rejecting `--filter` (or private repo) falls back to a full clone in the cache with a warning; `src_url` omitted for fallback/non-GitHub/private remotes (§6.1, §6.3).

## 10. Decision log

| Decision | Choice | Where |
|---|---|---|
| Direction | C: pinned URL refs + lazy cache outside project | §4, §5 |
| Pinning | Exact commit SHA per repo, updated only on `fetch` | §5.1 |
| Materialization | On demand per skill (`materialize` command) | §5.2, §6.4 |
| Aggregate failure | Abort on systemic failure, keep last good output (staged publish); skip single bad files | §6.2 |
| Exotic remotes | Full-clone fallback in cache; no `src_url` emitted | §6.1 |
