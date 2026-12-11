<div align="center">

# 🏦 skills-bank

**High-performance skill aggregation, classification & routing platform for AI agents.**

[![Rust](https://img.shields.io/badge/rust-1.70%2B-ce422b?style=flat-square&logo=rust)](https://www.rust-lang.org/)
[![License: MIT](https://img.shields.io/badge/license-MIT-1f6feb?style=flat-square)](./LICENSE)
[![CI Status](https://img.shields.io/badge/build-passing-16a34a?style=flat-square)]()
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
5. **Maintains** a local source-repository cache in `lib/`; repository updates are initiated through the CLI pipeline.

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
- **Parallel Cloning**: Shallow clones repositories with up to four fetch tasks running concurrently.
- **Smart Deduplication**: Removes exact case-insensitive name/description duplicates; an additional LLM semantic-deduplication pass evaluates candidate pairs selected by token overlap.
- **Incremental Updates**: Checks for remote updates with `git fetch --depth 1` and compares `HEAD` with `FETCH_HEAD` before pulling an updated repository.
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

- **Rust 1.70+** ([Install](https://www.rust-lang.org/tools/install))
- **Git** (for repository cloning)
- **~2GB disk space** (for aggregated skills cache)
- **Node.js 20+** (optional, only if running FreeLLMAPI locally)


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
cargo build --release
```

### 2. Review the Configuration

The repository includes a `config.json` file. Review its repository list and sync settings before running the pipeline. The interactive `setup` command is currently archived and is not a working setup wizard.

### 3. Fetch and Aggregate Skills

```bash
./target/release/skills-bank fetch
./target/release/skills-bank aggregate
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
| `fetch` | Clone or update configured source repositories | Refresh the local repository cache |
| `aggregate` | Process cached skills and generate the aggregated output | After fetching repositories |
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
LLM classification (enabled by default)
        │  On LLM failure or when disabled:
        │  keyword rules provide the fallback
        ▼
Manual overrides (take precedence over LLM results)
        │
        ▼
Hard-coded exclusions and routing validation
        │
        ▼
Generated routing files, hub manifests,
and subhub-index.json
```

---

```mermaid
flowchart TD

    subgraph Distribution["Distribution & Runtime Boundary"]
        NPM["NPM Package / NPX<br/>skills-bank"]
        Shim["JavaScript Binary Shim<br/>Platform Detection & Binary Launch"]
        Integrity["SHA-256 Binary Integrity Gate<br/>Verify Before Execution"]

        NPM --> Shim
        Shim --> Integrity
    end

    subgraph CLI["Native Rust CLI Engine"]
        Binary["skills-bank Native Binary<br/>Rust 2021"]

        Clap["CLI Command Dispatch<br/>src/main.rs"]
        App["Application State<br/>App = Runtime Source of Truth"]

        FetchCmd["fetch"]
        SyncCmd["sync"]
        AggregateCmd["aggregate"]
        DiagnosticsCmd["doctor"]

        Binary --> Clap
        Clap --> App

        App --> FetchCmd
        App --> SyncCmd
        App --> AggregateCmd
        App --> DiagnosticsCmd
    end

    Integrity --> Binary

    subgraph RepositoryPipeline["Repository Acquisition Pipeline"]
        Config[("config.json<br/>Repository Source of Truth")]

        Fetcher["Fetcher<br/>Async Tokio I/O"]

        GitHub["GitHub API / Git Protocol<br/>Remote Repository Source"]

        LocalRepos["Local Repository / Skills Tree<br/>lib/"]

        Config --> Fetcher
        Fetcher --> GitHub
        GitHub --> Fetcher
        Fetcher --> LocalRepos
    end

    FetchCmd --> Config
    FetchCmd --> Fetcher

    subgraph Processing["Parallel Skill Processing Engine"]
        Scanner["Filesystem Scanner<br/>Discover SKILL.md Files"]

        Rayon["Rayon Parallel Iterators<br/>Data-Parallel Processing"]

        Dedup["Smart Deduplication Engine<br/>Canonical Skill Selection"]

        Rules["Aggregation Rules<br/>Classification / Filtering"]

        Manifest["hub-manifests.csv<br/>Central Routing Manifest"]

        LocalRepos --> Scanner
        Scanner --> Rayon
        Rayon --> Dedup
        Dedup --> Rules
        Rules --> Manifest
    end

    AggregateCmd --> Scanner

    subgraph Synchronization["Skill Synchronization Layer"]
        SyncEngine["Synchronizer<br/>Transactional File Operations"]

        Atomic["Staged Directory Copy<br/>and Atomic Link Operations"]

        PlatformFS["Platform Filesystem Abstraction<br/>Unix Symlinks / Windows Junctions"]

        AgentPaths["Agent-Accessible Skill Paths"]

        SyncCmd --> SyncEngine
        SyncEngine --> Atomic
        Atomic --> PlatformFS
        PlatformFS --> AgentPaths
    end

    LocalRepos --> SyncEngine

    subgraph Diagnostics["Diagnostics & Validation"]
        DiagnosticEngine["Diagnostics Engine<br/>Strict Schema Validation"]

        Schema["Skill / Repository Schema Checks"]

        Output["Structured Diagnostic Results"]

        DiagnosticsCmd --> DiagnosticEngine
        DiagnosticEngine --> Schema
        Schema --> Output
    end

    subgraph RuntimeCommunication["Runtime Communication"]
        Events["tokio::sync::mpsc<br/>Worker Event Channel"]

        Progress["Progress Reporting<br/>Bounded Progress / Spinner"]

        JSON["Machine Output<br/>--json"]

        Human["Human-readable CLI Output"]

        App --> Events

        Fetcher -.-> Events
        Rayon -.-> Events
        SyncEngine -.-> Events
        DiagnosticEngine -.-> Events

        Events --> Progress
        Events --> JSON
        Events --> Human
    end

    subgraph LLM["Optional LLM Proxy Layer"]
        LLMConfig["LLM Configuration<br/>LLM_PROVIDER / API_KEY / API_URL"]

        Provider["OpenAI-Compatible Endpoint"]

        Failover["Provider Failover / Rotation"]

        LLMConfig --> Failover
        Failover --> Provider
    end

    Binary -. "Semantic Requests" .-> LLMConfig

    subgraph State["Portable Local State"]
        Config
        Manifest
    end

    subgraph BuildRelease["Build & Release Infrastructure"]
        GitHubActions["GitHub Actions<br/>Cross-Platform Build Matrix"]

        Cargo["Cargo Build System<br/>Release Profiles"]

        Dist["cargo-dist<br/>Artifact & GitHub Release Generation"]

        Targets["Windows x86_64<br/>macOS x86_64 / ARM64<br/>Linux x86_64 musl"]

        NPMRegistry["Public NPM Registry"]

        GitHubActions --> Cargo
        Cargo --> Dist
        Dist --> Targets
        Targets --> NPMRegistry
    end

    subgraph Toolchain["Self-Contained Compilation Toolchain"]
        Zig["Bundled Zig 0.13.0"]
        Wrapper["cc-wrapper<br/>Zig cc Compiler Wrapper"]
        CargoConfig[".cargo/config.toml<br/>Compiler / Linker Configuration"]

        Zig --> Wrapper
        Wrapper --> CargoConfig
    end

    CargoConfig --> Cargo

    subgraph Security["Cross-Cutting Security & Reliability"]
        SHA["SHA-256 Binary Verification"]
        Atomicity["Filesystem Atomicity"]
        ExitCodes["POSIX Exit Codes<br/>Machine-readable Failure States"]
        Streams["stdout / stderr Separation"]
        NoShell["No Platform Shell Dependency<br/>No PowerShell Runtime"]

        SHA -.-> Integrity
        Atomicity -.-> Atomic
        ExitCodes -.-> Binary
        Streams -.-> CLI
        NoShell -.-> Binary
    end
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

