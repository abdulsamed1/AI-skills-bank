<div align="center">

# 🏦 skills-bank

**High-performance skill aggregation, classification & routing platform for AI agents.**

[![Rust Edition](https://img.shields.io/badge/rust-edition%202021-ce422b?style=flat-square&logo=rust)](https://www.rust-lang.org/)
[![License: MIT](https://img.shields.io/badge/license-MIT-1f6feb?style=flat-square)](./LICENSE)

[![Multi-agent Support](https://img.shields.io/badge/agents-multi--agent-0066cc?style=flat-square)]()

**Aggregate configured skill repositories → Deduplicate skills → Classify semantically → Route to AI agents**

[Features](#-features) • [Quick Start](#-quick-start) • [Documentation](#-documentation) • [FreeLLMAPI Integration](#-freellmapi-integration) • [Troubleshooting](#-troubleshooting)

</div>

---

## 📚 Table of Contents

1. [Overview](#-overview)
2. [Features](#-features)
3. [Prerequisites](#-prerequisites)
4. [Quick Start](#-quick-start)
5. [FreeLLMAPI Integration](#-freellmapi-integration)
6. [Commands Reference](#-commands-reference)
7. [Classification Architecture](#-classification-architecture)
8. [Project Structure](#-project-structure)
9. [Environment Variables](#-environment-variables)
10. [Supported AI Agents](#-supported-ai-agents)
11. [Troubleshooting](#-troubleshooting)
12. [Contributing](#-contributing)
13. [License](#-license)

---

## 🎯 Overview

**skills-bank** is a unified skill aggregation platform designed to solve the "skill discovery bottleneck" for AI agents. Instead of agents searching 100+ distributed GitHub repositories for workflows, skills-bank:

1. **Aggregates** `SKILL.md` files from the repositories listed in `config.json`.
2. **Deduplicates** exact name/description matches and can run an additional LLM-based semantic duplicate check.
3. **Classifies** skills into 4 domain hubs and 16 sub-hubs using keyword rules and LLM classification.
4. **Routes** generated skills to configured AI-agent directories.
5. **Maintains** a shared blobless repository cache outside the project (`~/.cache/skills-bank`, or `$SKILLS_BANK_CACHE_DIR`); `fetch` pins each repository's SHA in `.skills-bank.lock.json`, and `aggregate` reads skills from the pinned trees instead of project-local clones.

The number of collected and retained skills depends on the repositories configured by the user.

### Core Design Principles

- **Source References**: Generated routing metadata points to source `SKILL.md` files, allowing agents and tools to locate the canonical skill content without loading every skill up front.
- **Hybrid Classification**: Combines fast keyword rules (Step A) with optional LLM semantic classification (Step B).
- **Smart Deduplication**: Two-key strategy catches both exact collisions and renamed cross-repo clones.
- **Multi-Tool Support**: Syncs to GitHub Copilot, Claude, Cursor, Hermes, Windsurf, Antigravity, and more.
- **Token Efficiency**: Load minimal metadata first, then source files on-demand.

---

## ✨ Features

### Aggregation & Deduplication
- **Parallel Fetch**: Blobless-clones repositories into the shared cache (`repos/<name>`) with up to four fetch tasks running concurrently, and pins each HEAD SHA in `.skills-bank.lock.json`.
- **Smart Deduplication**: Removes exact case-insensitive name/description duplicates; an additional LLM semantic-deduplication pass evaluates candidate pairs selected by token overlap.
- **Incremental Updates**: Checks for remote updates with `git fetch --depth 1` in the shared cache and moves the pinned SHA in `.skills-bank.lock.json` when the remote advanced.
- **Legacy Migration**: Provides an explicit `cleanup-legacy` command for cleaning legacy repository directories.

### Classification & Routing
- **Hybrid Pipeline**: Keyword rules provide deterministic routing signals; eligible skills can receive an additional LLM classification.
- **Domain Hubs (4)**: `business`, `code-quality`, `frontend`, and `server-side`.
- **Sub-Hubs (16)**: the curated sub-hub registry documented in [`docs/CLASSIFICATION.md`](./docs/CLASSIFICATION.md).
- **Conflict Resolution**: Special conflict table ensures domain specialists (e.g., security, testing-qa) always win over generic programming language hubs.
- **Routing Scores**: Rule and model scores are ranking/decision signals, not calibrated probabilities. A score of `95` does not mean a 95% chance that a classification is correct.

### Sync & Distribution
- **Multi-Target Sync**: Distribution to configured targets for Claude, GitHub Copilot, Hermes, Cursor, Windsurf, Antigravity, OpenCode, and the generic `.agents` directory.
- **Staged Sync Operations**: Directory contents are staged before merging into configured targets, while file writes and link creation use atomic helpers where supported. This is not a transaction across all sync targets.
- **Junction management**: Safe symlink and junction manipulation on Windows, macOS, and Linux.

---

## 🔧 Prerequisites

- **Rust toolchain** ([Install](https://www.rust-lang.org/tools/install)); `Cargo.toml` uses Edition 2021 and does not declare a minimum Rust version.
- **Git** (for repository cloning)
- **Disk space** depends on the repositories configured and the resulting local cache.
- **Node.js 18+** (optional, only if running the FreeLLMAPI setup script locally)


---

## 🚄 Optional [FreeLLMAPI](https://github.com/tashfeenahmed/freellmapi) Integration

skills-bank can use FreeLLMAPI as an LLM proxy provider. This is optional; the default provider configuration is defined by `GV_PROVIDER_PRIMARY` in `.env`.

### Configure the integration

The repository includes [`setup-freellmapi.sh`](./setup-freellmapi.sh), which:

1. Checks for Node.js and Git.
2. Clones FreeLLMAPI if it is not already present in the expected locations.
3. Installs the proxy project's dependencies and initializes its database.
4. Configures the skills-bank `.env` to use the `freellmapi` provider and its local endpoint.

After setup, start the proxy from its directory:

```bash
cd freellmapi
npm run dev
```

Then add provider API keys through the FreeLLMAPI dashboard. The setup script configures the proxy connection; it does not start the proxy server for you.

### Runtime behavior

When `freellmapi` or `custom` is selected as the primary provider, skills-bank treats it as a proxy provider and skips adding its own direct-provider fallback list. The proxy must therefore be running and configured to handle provider routing. See [`src/components/native_pipeline.rs`](./src/components/native_pipeline.rs) for the provider selection and fallback behavior.

---

## 🚀 Quick Start

### 1. Build from Source

```bash
git clone https://github.com/abdulsamed1/AI-skills-bank.git
cd AI-skills-bank
```

**Build configuration note:** The checked-in `.cargo/config.toml` and `cc-wrapper` currently reference an absolute Zig toolchain path from the maintainer's machine. On another machine, update those paths to a valid local toolchain or replace the custom linker configuration before building.

```bash
cargo build --release
```

### 2. Review the Configuration

The repository includes a `config.json` file. Review its repository list and sync settings before running the pipeline. The interactive `setup` command is currently archived and is not a working setup wizard.

Repositories are no longer cloned into a project-local `lib/` directory. `fetch` downloads them into the shared skills-bank cache (`$SKILLS_BANK_CACHE_DIR`, else `$XDG_CACHE_HOME/skills-bank`, else `~/.cache/skills-bank`) and records each pinned SHA in `.skills-bank.lock.json`. Any existing `lib/` is legacy and can be deleted manually once a fresh `aggregate` succeeds.

### 3. Fetch and Aggregate Skills

```bash
./target/release/skills-bank fetch
./target/release/skills-bank aggregate
```

`fetch` creates blobless index clones under `<cache>/repos/<name>` (full clone fallback when the server refuses filters) and writes the pin lock. `aggregate` enumerates the pinned trees, reads `SKILL.md` blobs on demand, and emits 5-column routing rows (`skill_id,description,src_path,src_url,commit`): remote rows use a cache-relative `materialized/<repo>@<sha>/...` `src_path` plus the pinned `commit` (and a raw `src_url` for GitHub origins), while local `src/` skills keep repo-relative paths. `src_url` is best-effort (private repos may 404 for the agent); `materialize` is the authoritative resolver.

Generated skill symlinks point into the cache's `materialized/` directory, which does not exist until the skill is downloaded on demand — so links dangle by design right after `aggregate`. Materialize a skill (works from any directory given a routing file, e.g. a synced copy of `skills-aggregated/`):

```bash
./target/release/skills-bank materialize --routing skills-aggregated/<hub>/<sub-hub>/routing.csv <skill_id>
./target/release/skills-bank doctor
```

### 4. Preview and Apply Sync

Always inspect the proposed changes before syncing:

```bash
./target/release/skills-bank sync --dry-run
```

If the preview is correct, run:

```bash
./target/release/skills-bank sync
```

`sync` applies changes to the configured target directories. Review `config.json` before running it.

---

## 🎮 Commands Reference

| Command | Purpose | When to Use |
|---------|---------|-------------|
| `run` | Fetch configured repositories, aggregate skills, then sync them | Run the complete pipeline |
| `fetch` | Fetch configured repositories into the shared cache (blobless clones under `$SKILLS_BANK_CACHE_DIR/repos/`, default `~/.cache/skills-bank`) and pin their SHAs in `.skills-bank.lock.json` | Refresh the shared repository cache |
| `aggregate` | Process pinned cached skills (and local `src/`) and generate the aggregated output | After fetching repositories |
| `materialize [--routing <path>] [--all] <skill_id>` | Extract skill(s) named in a routing.csv into the shared cache (`materialized/<repo>@<sha>/...`), including auxiliary files; works from any directory with `--routing` | When a routed skill is not yet downloaded; follow up with the dangling skill symlinks |
| `sync` | Distribute aggregated skills to configured AI tool directories; supports `--dry-run` | Preview first, then apply changes |
| `add-repo <URL>` | Add a repository to the configuration and run its targeted pipeline | Onboarding a source repository |
| `list [hub]` | List aggregated skills, optionally filtered by hub | Browse generated output |
| `search <query>` | Search aggregated skills by name or description | Find a skill in generated output |
| `doctor` | Run repository diagnostics | Troubleshooting |
| `release-gate` | Validate aggregation output integrity | Before a release or production sync |
| `cleanup-legacy` | Remove legacy repository folders | Migration from older layouts |

The `setup`/`init` and `tui` commands are archived; the current implementation does not provide the interactive setup wizard or TUI. There is no `watch` command in the current CLI.

---

## 🏗️ Classification Architecture

### Multi-Stage Pipeline

```
SKILL.md discovery and YAML parsing
        │
        ▼
Initial keyword rules and policy filtering
        │
        ▼
Exact duplicate removal (name or description)
        │
        ▼
Optional LLM semantic duplicate check
        │
        ▼
LLM classification (enabled by default)
        │  On LLM failure or when disabled:
        │  keyword rules provide the fallback
        ▼
Manual overrides (take precedence over LLM results)
        │
        ▼
Hard-coded exclusions, persisted-routing fallback,
and hub/sub-hub validation
        │
        ▼
Generated routing files, hub manifests,
and subhub-index.json
```

---

```mermaid
flowchart TD
    CLI["CLI entry point<br/>src/main.rs"]
    Config["config.json<br/>repository list and sync targets"]
    Env[".env<br/>LLM provider settings and credentials"]

    Fetch["fetch<br/>blobless clone/update in shared cache"]
    Cache["shared cache<br/>repos/ index clones + materialized/"]
    Scan["Aggregator<br/>scan pinned cache trees and src/ for SKILL.md"]
    Parse["Parse metadata<br/>apply keyword rules and policy exclusions"]
    ExactDedup["Exact duplicate removal<br/>name and description"]
    SemanticDedup["Optional LLM semantic deduplication"]
    Classify["LLM classification<br/>enabled by default"]
    Overrides["Manual overrides<br/>hard exclusions and persisted routing"]
    Artifacts["skills-aggregated/<br/>routing and hub artifacts"]
    Sync["sync<br/>copy or link generated skills"]
    Targets["Configured agent directories"]
    Doctor["doctor<br/>repository diagnostics"]

    CLI --> Fetch
    Config --> Fetch
    Fetch --> Cache
    Cache --> Scan
    Scan --> Parse
    Parse --> ExactDedup
    ExactDedup --> SemanticDedup
    SemanticDedup --> Classify
    Env --> SemanticDedup
    Env --> Classify
    Classify --> Overrides
    Overrides --> Artifacts
    Artifacts --> Sync
    Config --> Sync
    Sync --> Targets
    CLI --> Doctor
```

### Classification Improvements (v2.0+)

1. **Repository Name Substring Matching**:
   Repository directory names are analyzed using substring matching (e.g., `anthropic-cybersecurity-skills` -> matches `security` -> routes to `code-quality/security`). This runs early in the rule pipeline and receives a high routing score. The score is a heuristic, not a calibrated probability of correctness.
2. **Sub-Hub Conflict Resolution**:
   Precedence rules resolve overlap (e.g., `security` wins over programming languages like `python` or `rust`).
3. **Robust Object Response Support**:
   The LLM parser supports both standard JSON strings and direct JSON objects in `choices[0].message.content` responses, avoiding parsing crashes.

---

## 📁 Project Structure

```
skills-bank/
├── src/                              # Rust source code
│   ├── components/
│   │   ├── llm/                     # LLM classification & provider logic
│   │   │   ├── providers/           # Provider implementations (custom, groq, etc.)
│   │   │   │   └── custom.rs        # FreeLLMAPI provider
│   │   ├── aggregator/              # Aggregation engine
│   │   │   ├── mod.rs               # Aggregator lifecycle
│   │   │   └── rules.rs             # Keyword & conflict resolution rules
│   │   ├── native_pipeline.rs       # Core pipeline orchestration
│   │   ├── syncer.rs                # Sync files to AI tools
│   │   └── diagnostics.rs           # Health checks
│   ├── main.rs                      # CLI entry point
│   └── lib.rs                       # Library root
├── Cargo.toml                       # Cargo manifest
├── config.json     # User config (repos, sync targets)
├── lib/                              # Legacy clones (no longer used; delete manually — repos live in the shared cache)
├── skills-aggregated/               # Output directory (generated)
│   ├── routing.csv                 # Master routing table
│   ├── hub-manifests.csv           # Hub manifests registry
│   └── subhub-index.json           # Sub-hub index
└── README.md                        # Project documentation
```

---

## ⚙️ Environment Variables

The CLI loads environment variables from a `.env` file in its working directory. Use the tracked [`.env.example`](./.env.example) as the configuration template:

```bash
cp .env.example .env
```

Add credentials for the provider you intend to use, and do not commit the populated `.env` file. The template documents the supported provider credentials and the current LLM pipeline settings.

### Core LLM Pipeline Settings

```bash
LLM_ENABLED=true
LLM_BATCH_SIZE=10
LLM_CONCURRENCY=5
LLM_MAX_RETRIES=3
LLM_INITIAL_BACKOFF_MS=500
LLM_MAX_BACKOFF_MS=10000
LLM_TIMEOUT_SECS=30
```

### Provider Selection and Credentials

```bash
GV_PROVIDER_PRIMARY=groq
GV_PROVIDER_FALLBACKS=mistral,sambanova,cerebras,hyperbolic,cloudflare,memos,ollama
GROQ_API_KEY=your_groq_api_key_here
```

`GV_PROVIDER_PRIMARY` selects the primary provider and `GV_PROVIDER_FALLBACKS` lists fallback providers. Configure the corresponding API keys in `.env`; the full list is maintained in [`.env.example`](./.env.example).

---

## 🌐 Supported AI Agents

| Agent | Project Local Path | User Global Path |
|-------|--------------------|------------------|
| **Claude** | `.claude/skills/` | `~/.claude/skills/` |
| **Hermes** | `.hermes/skills/` | `~/.hermes/skills/` |
| **GitHub Copilot** | `.github/skills/` | `~/.agents/skills/` (configured target) |
| **OpenCode** | `.opencode/skills/` | `~/.config/opencode/skills/` |
| **Cursor** | `.cursor/skills/` | `~/.cursor/skills/` |
| **Windsurf** | `.windsurf/skills/` | `~/.codeium/windsurf/skills/` |
| **Antigravity** | `.agent/skills/` | `~/.agent/skills/` |

---

## 🔧 Troubleshooting

### Issue: Rate Limit Errors (429 Too Many Requests)
- **Solution**: Configure `LLM_PROVIDER=freellmapi` and add multiple provider keys via the FreeLLMAPI dashboard.

### Issue: "Connection refused" to http://localhost:3001
- **Solution**: Verify FreeLLMAPI is running via `npm run dev` and port `3001` is open.

### Issue: Sync Failing with Symlink/Junction Errors
- **Solution**: The tool handles junctions atomically. If conflicting locks occur, manually clean target directories:
  ```bash
  rm -rf ~/.claude/skills/*  # Linux/macOS
  ```

### Issue: Antigravity (AGY) not discovering skills in sub-projects
- **Problem**: When using a centralized `.agent/skills/` folder outside your current workspace root (where your `.git` is), AGY stops searching at the `.git` root of the active workspace and won't discover the skills.
- **Solution**: Create a global machine-local configuration file at `~/.gemini/config/skills.json` that explicitly points to your shared skills folder:
  ```json
  {
    "entries": [
      {
        "path": "/absolute/path/to/shared/.agent/skills"
      }
    ]
  }
  ```

---

## 🤝 Contributing

1. Fork the repository.
2. Create a feature branch: `git checkout -b feature/your-feature`.
3. Add test coverage for new keyword rules or functionality.
4. Run `cargo test` and verify format with `cargo fmt`.
5. Submit a pull request.

---

## 📄 License

This project is licensed under the MIT License. See [LICENSE](./LICENSE) for details.

---

<p align="center">
  <b>Developed by Abdul Samed</b><br/>
  <a href="https://github.com/abdulsamed1">GitHub Profile</a> • <a href="https://github.com/abdulsamed1/AI-skills-bank/issues">Issue Tracker</a>
</p>

