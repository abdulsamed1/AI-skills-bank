---
workflowType: architecture
project_name: skills-bank
document_status: as-built
last_verified_against_source: 2026-12-11
---

# Skills Bank — As-Built Architecture

> This document describes the architecture implemented in the current source tree, not the original implementation proposal. Where a planned or legacy component remains in the repository but is not part of the active execution path, it is identified as such.

## 1. System at a glance

Skills Bank is a Rust CLI that fetches repositories containing `SKILL.md` files, discovers and classifies those skills, generates a hub/sub-hub routing directory, and synchronizes that output to configured agent-tool directories.

The active execution path is centered on:

- `src/main.rs` — process entry point, environment loading, command dispatch, configuration, and orchestration.
- `src/components/fetcher.rs` — Git-based repository cache updates.
- `src/components/aggregator/mod.rs` — skill discovery, metadata parsing, initial deterministic rules, and exact duplicate removal.
- `src/components/native_pipeline.rs` — classification orchestration, LLM integration, overrides, exclusions, output generation, and native sync.
- `src/components/llm/` — provider abstraction, provider configuration, classification, relevance panels, caches, semantic deduplication, and cost accounting.
- `src/utils/atomicity.rs` — file writes, directory merge-copy, and link/junction helpers.

The core application is the Rust binary. The optional npm package is a launcher/distribution wrapper; it does not implement the aggregation or classification domain logic.

## 2. Runtime and entry points

### Rust executable

The binary entry point is `src/main.rs`. It uses Tokio's multi-threaded runtime through `#[tokio::main]`, loads `.env` with `dotenvy`, discovers the repository root, and dispatches commands using a manual match on the first command-line argument.

The current command surface includes:

| Command | Implemented behavior |
|---|---|
| No command / `run` | Fetch configured repositories when present, aggregate, then sync. |
| `fetch` | Fetch configured repositories into the shared cache as blobless index clones and pin their SHAs in `.skills-bank.lock.json`. |
| `aggregate` | Discover, classify, and generate routing artifacts from the pinned cache trees and local `src/`. |
| `materialize [--routing <path>] [--all] <skill_id>` | Extract skill(s) named in a routing.csv into the shared cache `materialized/` tree; `--routing` works from any directory (handled before repo-root discovery). |
| `sync` | Sync the generated output to resolved targets; `--dry-run` previews file changes. |
| `add-repo <URL>` | Add a repository, fetch it, aggregate that repository, and sync the targeted output. |
| `list [hub]` | List generated skills using sub-hub catalog files. |
| `search <query>` | Search generated catalog entries. |
| `doctor` | Run repository diagnostics. |
| `release-gate` | Run diagnostics, check the CLI parity checklist, and execute `cargo test`. |
| `cleanup-legacy` | Remove eligible legacy repository-cache directories after checking repository identity. |
| `--help` / `--version` | Print command help or the binary version. |

The interactive `setup`/`init` wizard and `tui` are not operational: the setup function returns an error stating that the wizard is archived, and the TUI command returns an error. The current `main.rs` does not use the Clap parser in `src/cli.rs`; that module and the small `src/app.rs` placeholder are not the active command-dispatch architecture.

### Optional npm launcher

The npm package exposes `bin/skills-bank.js` and declares optional platform packages for Windows x64, macOS x64/arm64, and Linux x64.

The launcher:
1. Uses `SKILL_MANAGE_BIN` when it points to an existing binary.
2. Otherwise looks for the platform-specific optional package.
3. Otherwise checks local `target/release` and `target/debug` binaries under the current working directory.
4. If an expected SHA-256 is supplied through `SKILL_MANAGE_EXPECTED_SHA256` or a `.sha256` sidecar exists, verifies it before execution.
5. Starts the native binary with inherited stdio and propagates its exit status.

The checksum check is conditional: the wrapper does not require an expected hash to exist before launching a binary. Node.js is required for this npm launcher; it is not the runtime for the Rust aggregation engine.

## 3. High-level data flow

```mermaid
flowchart TD
    Config["config.json"] --> Dispatch["Rust CLI: src/main.rs"]
    Env[".env / process environment"] --> Dispatch

    Dispatch --> Fetch["Fetcher"]
    Fetch --> Git["Git CLI"]
    Git --> Cache["shared cache: repos/<name> blobless clones<br/>+ materialized/<repo>@<sha>/"]

    Cache --> Aggregate["Aggregator"]
    Local["src/ skill files"] --> Aggregate
    Aggregate --> Parse["Parse SKILL.md metadata"]
    Parse --> Rules["Deterministic rules and exclusions"]
    Rules --> Exact["Exact duplicate removal"]

    Exact --> Pipeline["Native classification pipeline"]
    Pipeline --> Dedup["Optional semantic deduplication"]
    Dedup --> LLM["LLM provider rotation / classification"]
    LLM --> Overrides["Manual overrides, hard exclusions,
persisted routing, validation"]
    Overrides --> Output["skills-aggregated/"]
    Output --> Sync["Native sync"]
    Config --> Sync
    Sync --> Targets["Configured agent-tool directories"]

    Dispatch --> Doctor["Diagnostics / release gate"]
```

The `fetch` step is optional when no repositories are configured. The `aggregate` command enumerates the pinned trees in the shared cache plus local `src/`; it does not itself fetch remote repositories (the project-local `lib/` clones are legacy and no longer read).

## 4. Configuration and repository acquisition

### Configuration inputs

The root `config.json` supplies the repository list and sync configuration. Its configuration model includes:

- Repository name, URL, and optional branch.
- Repository root and workspace root.
- Selected tool keys and local/global/both sync scope.
- Optional explicit sync target paths.
- Category exclusions.
- Optional sync configuration.

The CLI loads `.env` from the process working directory at startup. LLM provider credentials and runtime controls are read from environment variables by the LLM configuration modules.

### Fetcher

The fetcher uses the external `git` executable through Tokio's process API. Repositories live in the shared cache resolved by `SKILLS_BANK_CACHE_DIR`, else `$XDG_CACHE_HOME/skills-bank`, else `~/.cache/skills-bank` (`src/utils/paths.rs`), as blobless index clones under `repos/<repository-name>`; nothing repository-shaped is written into the project (no project-local `lib/`).

- New repositories are cloned `--no-checkout --filter=blob:none --depth 1`, single-branch, tags disabled. If the server refuses/ignores the filter, the clone directory is removed and retried as a full (still `--no-checkout`, depth-1) clone, with the lock recording `partial=false`.
- After the fetch, the resolved HEAD (preferring `FETCH_HEAD`) is retained under `refs/skills-bank/pin/<sha>` so GC cannot prune it, and written as the repository's pin in the project's `.skills-bank.lock.json` (`src/components/pinlock.rs`). Pre-fetch pin/HEAD values decide the cloned-vs-updated reporting.
- Existing index clones are refreshed with `git fetch --depth 1`.
- Skill bodies are *not* checked out: `aggregate` lists each pinned tree (`git ls-tree`) and reads `SKILL.md` blobs on demand via a persistent `git cat-file --batch` reader (promisor lazy-fetch supplies missing blobs); `materialize` extracts a whole skill directory (aux files included) with `git archive` + `tar` into `materialized/<repo>@<sha>/<skill-dir>` with a `.skills-bank-materialized` marker.
- A semaphore limits concurrent repository fetch tasks to four.

Individual repository failures are logged as warnings inside the fetch task; the task records the failure but does not currently propagate that repository error as a top-level fetch failure. Therefore, a run can continue with an incomplete local cache. Consumers should not interpret the final progress message alone as proof that every repository was fetched successfully.

## 5. Skill discovery and metadata parsing

The aggregator's remote path (`aggregate_from_pins`) enumerates each pinned repository's tree in the shared cache index clone and reads `SKILL.md` blobs on demand (`src/components/gitcache.rs`); local `src/` skills are scanned from disk as before. Discovery order is sorted (pinned repos by name, then path-sorted results) to make traversal and deduplication deterministic.

For each skill file, it:
- Parses YAML frontmatter when possible.
- Falls back to a lightweight YAML-like key/value extractor when full YAML parsing is unavailable.
- Derives a fallback name from the containing directory when `name` is absent.
- Derives a fallback description from the first useful body heading or line when `description` is absent.
- Reads `triggers`, or `tags` when `triggers` is absent.
- Retains up to the first 1,500 characters of the body for later LLM input.

The initial deterministic rule pass runs during aggregation. Files rejected by the rule/policy function are omitted. After parsing, exact duplicate removal keeps the first encountered skill for each case-insensitive name and each non-empty, trimmed, case-insensitive description.

This exact duplicate stage is distinct from the optional semantic duplicate stage described below.

## 6. Classification and policy pipeline

The native pipeline coordinates classification and output preparation. The current high-level order is:

1. Load existing routing assignments and manual overrides.
2. Run the aggregator to discover and initially route skills.
3. If enabled, run the LLM classification path. The LLM path performs optional semantic deduplication before classifying the remaining skills.
4. Apply explicit manual overrides.
5. Apply hard-coded exclusions.
6. Reuse persisted routing for skills whose current score is below the configured decision boundary in the implementation.
7. Normalize and validate hub/sub-hub assignments.
8. Remove excluded skills, sort the remaining skills, and generate output artifacts.

### Deterministic rules

The hub registry, keyword rules, path inference, conflict handling, and routing scores are implemented in `src/components/aggregator/rules.rs`. Their detailed behavior is documented in [CLASSIFICATION.md](./CLASSIFICATION.md).

A rule score is an internal routing signal. It is not a calibrated probability and should not be interpreted as a percentage chance that an assignment is correct.

### LLM classification

LLM classification is enabled by default and can be disabled with `LLM_ENABLED=false`. Skills with a deterministic score of 100 bypass the LLM classification request. Other eligible skills can be refined by the LLM unless a usable cached result is available.

The LLM subsystem uses a provider trait and configured provider implementations. Provider configuration is resolved from `LLM_PROVIDER` or `GV_PROVIDER_PRIMARY`, credentials, and provider-specific settings. The pipeline can compose a provider rotation from configured fallbacks; proxy providers such as `freellmapi` and `custom` are treated differently from direct providers.

The current relevance-panel implementation evaluates candidate hubs and then candidate sub-hubs. It strictly parses panel results and can abstain rather than forcing an arbitrary winner. If LLM setup or classification fails, the native pipeline reapplies deterministic rules to skills whose score is below 100.

### Semantic deduplication

Semantic deduplication is a separate, optional pass inside the LLM path and runs before classification requests. It:
- Restricts candidate pairs to skills already sharing a hub and sub-hub.
- Uses token Jaccard overlap to bound the candidate set.
- Caps the number of candidate pairs.
- Requests explicit duplicate verdicts from the provider.
- Removes a later skill only when the verdict explicitly says duplicate and reaches the configured probability threshold.
- Keeps both skills on uncertainty, unsupported provider behavior, or an invalid response.

The exact and semantic deduplication mechanisms, thresholds, and environment variables are described in [CLASSIFICATION.md](./CLASSIFICATION.md).

### Manual overrides, exclusions, and persisted routing

Manual overrides are loaded from the first available file among:
- `config/manual_overrides.csv`
- `manual_overrides.csv`

Overrides can match by skill ID or normalized source path and are applied after LLM classification.

Hard-coded exclusions are applied after manual overrides. Existing routing CSVs are loaded before classification; the pipeline can reuse a previous assignment for low-scored skills. These are separate precedence mechanisms and should not be conflated with the deterministic rule engine.

## 7. Generated output model

The native pipeline writes the generated routing tree into a staging sibling of `skills-aggregated/` and publishes it by rename swap (`publish_output_dir`); a failed aggregate therefore leaves the previously published tree intact.

The generated structure includes:

- `AGENTS.md` — dynamic master router listing the generated hubs.
- `<hub>/SKILL.md` — a hub router that directs consumers to sub-hub routing files.
- `<hub>/<sub-hub>/routing.csv` — 5-column routing rows (`skill_id,description,src_path,src_url,commit`): remote rows carry a cache-relative `materialized/<repo>@<sha>/...` `src_path`, the pinned `commit`, and a raw-content `src_url` for GitHub origins (empty for other hosts); local `src/` rows keep repo-relative paths with empty `src_url`/`commit`. Skill symlinks for remote rows point into the cache `materialized/` tree and dangle until `materialize` downloads the skill.
- `skills-catalog.csv` — catalog metadata for sub-hubs where generated.
- `skills-index.json` and `skills-manifest.json` — per-sub-hub indexes and manifests.
- `subhub-index.json` — generated index of hubs, sub-hubs, counts, and paths.
- `.skill-lock.json` — generation metadata, repository information, exclusions, and review-band metadata.
- `review-band.json` — skills within the fixed implementation score band (40–80) for review.
- Skill-directory links under each sub-hub, where link creation succeeds.

Some optional/legacy outputs are not part of the standard CLI aggregate path. For example, the global `hub-manifests.csv` writer is called only when the caller requests it; the current `run_aggregate_native` path passes `write_global_csv = false`.

The generated `skills-aggregated/AGENTS.md` is a runtime output. It is distinct from the repository's checked-in root `AGENTS.md`.

## 8. Synchronization and filesystem behavior

### Target resolution

Sync targets are assembled from:
1. Explicit `sync.targets` paths in `config.json`.
2. Tool-specific default paths derived from `tools` and `sync_scope`.

The current tool map includes Claude, Hermes, the generic `.agents/skills` location, Cursor, Antigravity, Copilot, Windsurf, and OpenCode. Paths inside the Skills Bank repository are filtered out to avoid recursively syncing the generated output into itself. Duplicate target paths are removed.

### Auto sync strategy

The current CLI uses `NativeSyncMode::Auto`. For each target, the sync implementation attempts to synchronize the generated directory contents using links for directories and copies for files. If link synchronization fails, it falls back to a non-destructive merge copy.

The copy helper stages a temporary copy, then merges the staged content into the destination. Existing destination files not overwritten by matching source paths are preserved. Link and junction creation use temporary paths and rename operations where supported.

### Atomicity limits

Do not describe the whole sync or pipeline as transactional:

- Individual file writes attempt a temporary-file-and-persist operation, but fall back to direct writes if temporary creation or persistence fails.
- Directory sync uses a temporary copy followed by a merge; it does not atomically replace the entire destination tree.
- Targets are processed sequentially, one at a time.
- A failure on a later target does not roll back earlier targets.
- Aggregation stages the replacement tree as a sibling directory and swaps it into place on success; failures before publish leave the previous output intact (staging leftovers are cleaned up).

The implementation therefore provides useful per-operation staging and link-safety behavior, not a single all-or-nothing transaction across aggregation and all sync targets.

## 9. Diagnostics and release checks

The `doctor` command runs the checks registered by `src/components/diagnostics.rs`. The generated-artifact checks validate the native output under `skills-aggregated/`: per-sub-hub `routing.csv` headers and required fields (non-empty `skill_id`, `description`, and `src_path`; unique `skill_id` per file), the generated `AGENTS.md`, hub routers and their sub-hub links in both directions (links to nonexistent hubs/sub-hubs fail), generated hub/sub-hub directories against the canonical registry in `rules.rs` (plus the generator's `general` fallback sub-hub for regrouped small sub-hubs), source-path resolution, and agreement between `subhub-index.json` and the routing files. The `doctor` command exits non-zero when any check fails (health score below 100%). They do not depend on the optional legacy `hub-manifests.csv` output.

The `release-gate` command:
1. Runs diagnostics and requires every registered check to pass (health score 100%).
2. Requires `docs/cli-parity-checklist.md` to contain at least one actual Markdown task-list item and no unchecked task items.
3. Ignores task-like examples inside fenced code blocks, HTML comments, and indented code blocks, and rejects unclosed fences or comments. Counts unordered (`-`, `*`, `+`), ordered (`1.`, `2)`), blockquote-prefixed (`> - [ ]`), and tab-separated (`-\t[ ]`) task items.
4. Runs `cargo test` from the CLI package directory.
5. Reports only that these local checks passed; it does not claim production rollout readiness.

This remains a local command-level gate. It does not by itself establish cross-platform release coverage, package integrity, installation behavior, or deployment readiness.

## 10. Module map

| Area | Source location | Responsibility |
|---|---|---|
| Process entry and orchestration | `src/main.rs` | Environment loading, command dispatch, configuration, full pipeline, target resolution. |
| Repository manifest | `src/components/manifest.rs` | Deserialize, deduplicate, and validate repository definitions. |
| Repository fetching | `src/components/fetcher.rs`, `src/components/gitcache.rs`, `src/components/pinlock.rs` | Blobless index clones in the shared cache (`repos/<name>`), pinned SHAs in `.skills-bank.lock.json`, on-demand blob reads and `materialized/` extraction. |
| Skill parsing and initial rules | `src/components/aggregator/` | Discover `SKILL.md`, parse metadata, apply deterministic rules, exact dedup. |
| Pipeline orchestration | `src/components/native_pipeline.rs` | LLM integration, overrides, exclusions, persisted routing, artifact generation, sync. |
| LLM subsystem | `src/components/llm/` | Provider contract, configuration, cache, relevance panels, semantic dedup, cost accounting. |
| Legacy per-skill sync component | `src/components/syncer.rs` | Older source-`src/` discovery and per-skill sync API; not the active CLI's native-output sync path. |
| Filesystem helpers | `src/utils/atomicity.rs` | Atomic-ish file writes, merge-copy, symlink/junction creation and checks. |
| Diagnostics | `src/components/diagnostics.rs` | Repository health checks. |
| npm launcher | `bin/skills-bank.js` | Resolve and launch the Rust binary; optional SHA-256 verification. |

## 11. Build and operational constraints

- The Rust package declares Edition 2021. `Cargo.toml` does not declare a minimum supported Rust version.
- Fetching requires the external `git` executable.
- The npm launcher requires Node.js and a matching optional platform binary package, or a locally built binary.
- The checked-in `.cargo/config.toml` currently contains absolute linker and `CC` paths under the maintainer's filesystem. A different machine must adjust or replace this configuration before relying on a local Cargo build.
- LLM classification requires a usable provider configuration and credentials, unless classification is disabled or a compatible cache path avoids the request.
- LLM provider endpoints and model behavior are external dependencies; the Rust code controls request construction and fallback behavior but does not control provider availability.

## 12. Historical design decisions versus current implementation

The earlier architecture proposal described a Ratatui component-template application, Clap-driven command parsing, a fully transactional sync model, a bundled Zig toolchain, and a cross-platform release matrix.

Those statements should not be read as descriptions of the current runtime:

- The interactive TUI is archived.
- The active CLI dispatch is implemented manually in `src/main.rs`; `src/cli.rs` is not used by that entry point.
- Sync is sequential and merge-oriented, not a transaction across all destinations.
- The checked-in Cargo linker configuration references an absolute local path; the repository does not provide a portable, self-contained Zig toolchain at that configured path.
- `package.json` declares optional platform packages, but this document does not claim that a complete release workflow or every platform artifact has been validated.

For classification-specific rules and configuration, see [CLASSIFICATION.md](./CLASSIFICATION.md). For user-facing commands and setup caveats, see the [README](../README.md).
