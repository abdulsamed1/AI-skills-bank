# Contributing to skills-bank

Thank you for your interest in contributing to `skills-bank`.

## Development setup

### Prerequisites

- Rust and Cargo. The repository uses Rust Edition 2021, but `Cargo.toml` does not declare a minimum supported Rust version.
- Git CLI for repository fetching.
- Node.js 18 or newer only when working with the optional npm launcher.

### Build configuration caveat

Before building on a machine other than the maintainer's environment, inspect `.cargo/config.toml`. It currently points to an absolute `cc-wrapper` path under `/home/abdu/production/skills-bank`. That path is machine-specific and must be adjusted or replaced for your environment.

### Verify changes

```bash
cargo check --tests
cargo test
cargo fmt -- --check
cargo build --release
```

The Rust executable is produced at `target/release/skills-bank` when the release build succeeds.

## Repository guardrails

1. **Do not scan a legacy `lib/` casually.** Older checkouts may still contain a project-local `lib/` clone cache with a very large number of files; it is no longer read by fetch/aggregate (repositories live in the shared skills-bank cache). Never run repository-wide recursive globs such as `**/SKILL.md` from the repository root. For curated discovery, follow the generated `skills-aggregated/AGENTS.md` → hub `SKILL.md` → sub-hub `routing.csv` path.
2. **Understand filesystem semantics before changing sync.** The helpers in `src/utils/atomicity.rs` provide temporary-file writes, link creation, and staged directory merge-copy. They include direct-write fallbacks, and directory sync merges rather than replacing the destination tree. Do not describe the whole pipeline or all sync targets as one atomic transaction.
3. **Preserve existing user data.** Review the behavior of `create_link_atomic` versus `create_link_atomic_force` before changing destination handling. The force variant can move an existing real directory to a timestamped backup before creating a link.
4. **Use structured errors.** Prefer the project's domain errors for component-level failures and contextual errors at CLI boundaries. Avoid adding unchecked `unwrap()` calls to production paths.
5. **Add tests for behavior changes.** Routing rules, normalization, classification precedence, filesystem operations, and command behavior should have focused regression coverage.

## Pull request process

1. Create a topic branch:
   ```bash
   git checkout -b feature/your-feature-name
   ```
2. Implement the change and add relevant tests.
3. Run the verification commands above. Report commands that could not be run and the reason.
4. Commit with a descriptive message and push your branch.
5. Open a pull request against `master`, explaining the behavior change, compatibility impact, and test evidence.
