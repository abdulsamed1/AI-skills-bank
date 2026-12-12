# CLI parity checklist

This checklist records implemented and source-verifiable parity requirements for the active Rust CLI. It is not a claim that a production deployment or cross-platform release has been validated.

## Command and gate behavior

- [x] The active CLI dispatch exposes the documented operational commands through `src/main.rs`.
- [x] `doctor` runs the registered diagnostics, reports a health score, and exits non-zero when any check fails.
- [x] `release-gate` requires every diagnostic check to pass, a non-empty completed checklist, and a successful `cargo test` run.
- [x] The checklist parser counts Markdown task-list items only (unordered, ordered, blockquote-prefixed, and tab-separated forms); fenced code examples, HTML comments, and indented code examples are ignored, and unclosed fences/comments fail validation.
- [x] The success message describes the local checks that actually ran and does not claim production rollout readiness.

## Generated artifact validation

- [x] CSV diagnostics validate the native per-sub-hub `routing.csv` schema: `skill_id,description,src_path`.
- [x] Router diagnostics read only `skills-aggregated/AGENTS.md`, verify every generated hub link with no phantom hub/sub-hub links in either direction, and verify each hub router links its generated sub-hub routing files.
- [x] Hub and sub-hub directories are checked against the canonical registry in `rules.rs`.
- [x] Every generated sub-hub directory must contain a valid `routing.csv`.
- [x] Every routing row must include a non-empty `skill_id`, `description`, and `src_path`, with unique `skill_id` per file; every source path must resolve.
- [x] `subhub-index.json` entries, canonical assignments, directory paths, routing files, and skill counts must agree.

## Regression coverage

- [x] Unit tests cover valid and invalid routing CSV schemas.
- [x] Unit tests cover missing master-router links and unknown sub-hubs.
- [x] Unit tests cover sub-hub index count mismatches.
- [x] Unit tests cover checklist parsing, unchecked items, fenced examples, and HTML comments.
- [x] Unit tests cover phantom router links, empty/duplicate routing fields, sub-hub index mismatches, and `src_path` resolution.

