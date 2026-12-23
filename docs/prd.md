---
stepsCompleted:
  - step-01-init
  - step-02-discovery
  - step-02b-vision
  - step-02c-executive-summary
  - step-03-success
  - step-04-journeys
  - step-05-domain
  - step-06-innovation
  - step-07-project-type
  - step-08-scoping
  - step-09-functional
  - step-10-nonfunctional
  - step-11-polish
  - step-12-complete
inputDocuments:
  - readme.md
workflowType: 'prd'
classification:
  projectType: CLI Tool
  domain: Developer Tools / AI Agent Workflows
  complexity: high
  projectContext: brownfield
---

# Product Requirements Document - skills-bank

**Author:** ABDULSAMED
**Date:** 2026-03-28

> **Document status — historical requirements baseline**
>
> This PRD records the product vision, proposed scope, and success criteria written on 2026-03-28. It is not an as-built specification and does not prove that a requirement has been implemented, measured, or released. In particular, performance targets, cross-platform claims, security controls, atomicity guarantees, CI/CD plans, and user-journey timings below are requirements or aspirations from the original planning exercise—not verified results.
>
> For current implemented behavior, use [the as-built architecture](./architecture.md), [the classification implementation guide](./CLASSIFICATION.md), and the current source code. Where this PRD conflicts with those sources, treat this document as historical intent and the current source as the authority for implementation.

## Executive Summary

At the time of writing, skills-bank was envisioned as an ultra-lightweight local routing layer for AI agent workflows. The intended product would help developers and autonomous agents locate capabilities from a curated skills library. The proposed direction was to migrate the existing Node.js/PowerShell architecture to a natively compiled Rust binary, with an optional NPX distribution path intended to reduce installation friction.

### What Makes This Special

The original product vision centered on combining a large skills library, pattern-based governance, and fast local execution. A native Rust implementation and an NPM/NPX distribution wrapper were proposed to reduce interpreter and environment friction. The performance and zero-install benefits described here were goals, not measured outcomes.

## Project Classification

* **Project Type:** CLI Tool (Native Binary with a proposed NPM/NPX distribution path)
* **Domain:** Developer Tools / AI Agent Workflows
* **Complexity:** High (as classified in the original project metadata)
* **Project Context:** Brownfield (the original plan described a migration from Node.js/PowerShell logic to Rust)

## Success Criteria

The following criteria describe the intended success conditions from the original PRD. They are not a report of current status.

### User Success
* **Frictionless Installation:** Users should be able to execute the tool through a simple `npx skills-bank` command or equivalent, with minimal setup friction.
* **Fast Feedback:** Actions should feel responsive and avoid unnecessary startup delay.
* **Reliability:** Commands should behave predictably across Windows, macOS, and Linux.

### Business Success
* **Adoption:** Increase usage and contribution from the developer community.
* **Low Setup Support Burden:** Reduce setup and platform-specific support issues.
* **Modernized Ecosystem:** Transition individual scripts into a cohesive product.

### Technical Success
* **Cross-Platform Compilation:** Build standalone Rust executables for Windows, macOS, and Linux.
* **Performance:** Target CLI startup below 50ms and substantially faster aggregation than the previous implementation.
* **NPM Wrapper:** Detect operating system and architecture and invoke the corresponding native binary.

### Measurable Outcomes (original targets)
* 100% reduction in core-binary dependence on Node/PowerShell.
* 80%+ reduction in command execution time for heavy operations.
* Successful execution on the three major desktop operating systems out of the box.

These targets require repeatable measurements and release evidence before they can be described as achieved.

## User Journeys

The personas and journeys below are illustrative scenarios from the original planning document. Their timings and outcomes are not test evidence.

### 1. The Autonomous Agent Developer (Primary Success Path)
**Persona:** Sarah, building a complex multi-agent system that requires dynamic tool loading.
* **Opening Scene:** Sarah is configuring her agents and realizes they need access to the `-create-prd` skill, but she does not want to manually copy hundreds of Markdown files from GitHub into her project.
* **Rising Action:** She opens her terminal and runs `npx skills-bank fetch`.
* **Climax:** The proposed NPX distribution path invokes the native Rust binary, which reads her local manifest and downloads the configured skill repositories.
* **Resolution:** The intended experience is for her `.agent/skills` folder to be populated quickly so she can return to coding.

### 2. The Windows Corporate Developer (Edge Case / Pain Relief)
**Persona:** Alex, working on a managed corporate Windows machine.
* **Opening Scene:** Alex tries to run a legacy PowerShell tool, but the corporate execution policy blocks the `.ps1` script.
* **Rising Action:** He checks the docs and runs `npx skills-bank sync`.
* **Climax:** The original proposal expected the NPM wrapper to invoke a precompiled Windows executable rather than a PowerShell script.
* **Resolution:** The intended outcome is a successful sync without requiring the legacy PowerShell workflow. Actual platform behavior must be verified against the current launcher and release artifacts.

### 3. The Skills Bank Maintainer (Admin/Operations)
**Persona:** Omar, the repository maintainer.
* **Opening Scene:** Omar adds repository URLs to `config.json` and needs to regenerate routing and index files.
* **Rising Action:** He runs the native `skills-bank aggregate` command.
* **Climax:** The original target was to scan a large skills collection using parallel processing and generate routing artifacts quickly.
* **Resolution:** The intended outcome is faster and more predictable maintenance. The original under-two-second target is not a measured result in this PRD.

### 4. The Troubled Integrator (Support/Investigation)
**Persona:** Maya, investigating why a skill is not appearing in an IDE.
* **Opening Scene:** Maya syncs skills, but her target tool does not expose the expected skill.
* **Rising Action:** She runs `skills-bank doctor`.
* **Climax:** The original journey expected diagnostics to identify a concrete routing or filesystem problem.
* **Resolution:** The intended outcome is actionable diagnostic guidance. The exact checks and output are defined by the current diagnostics implementation, not by this illustrative journey.

## Product Scope & Strategy

**Original approach:** Relieve friction associated with the previous script-based workflow by providing repository fetching, synchronization, and aggregation through a native binary.

**Original resource requirements:** Rust development and CI/CD work for cross-platform builds and distribution.

### Core Architecture Capabilities (proposed)
* **NPM OS-Detection Wrapper:** A JavaScript wrapper to detect operating system and architecture and invoke the corresponding binary.
* **No-Dependency Core:** The Rust binary should not spawn `pwsh` or rely on script interpreters for its core operations.
* **Parallel Aggregation:** Use parallel file processing to improve aggregation performance; the two-second target was aspirational.
* **FreeLLMAPI Rotation Proxy:** Support a configurable local proxy for LLM classification. The original claim about a fixed number of providers and bypassing rate limits is not a guarantee and should not be interpreted as such.

### Supported Feature Set (original scope)
* Rust implementation of `fetch` for repository acquisition.
* Rust implementation of `sync` for distributing skills to configured tool directories.
* Rust implementation of `aggregate` for skill discovery and routing.
* A `doctor` diagnostics command.
* An interactive terminal UI (TUI), proposed as a future interface.
* A GitHub Actions CI/CD pipeline for cross-compilation and NPM publication.

This list records the original scope. It does not assert that every listed item is currently implemented or operational.

### Risk Mitigation Plan
**Technical risks:** Cross-platform compilation and NPM binary distribution were identified as difficult. The original proposal suggested using established release tooling rather than maintaining custom deployment scripts.

**Market risks:** The plan proposed familiar CLI behavior and clear help output to reduce adoption friction.

**Resource risks:** The plan proposed delivering basic file operations before investing in more complex aggregation behavior.

## Technical & Domain Constraints (original requirements)

### Domain Patterns (CLI Standards)
* **Argument Parsing:** Use a robust Rust argument parser for subcommands, flags, and help output.
* **POSIX Compliance:** Use meaningful exit codes so commands can be integrated into CI/CD and automated agent workflows.
* **I/O Streams & Logging:** Keep machine-readable output separate from diagnostic output and support standard terminal conventions such as `NO_COLOR`.

### Configuration & File System Integrity
* **Atomic Operations:** The original requirement called for safe behavior during interrupted fetch or sync operations. This is a desired property, not a claim that every current filesystem operation is transactional or atomic.
* **Local State:** Use `config.json` and a local repository cache for project-level operation.
* **Global Configuration:** A global configuration directory was proposed for user-wide settings and cached data.

### Security Constraints
* **Binary Integrity:** The original requirement called for checksum validation before executing downloaded binaries. Consult the current launcher implementation to determine when checksum verification is actually enforced.
* **Permissions:** Restrict filesystem changes to intended repository and sync locations, and avoid exposing credentials.
* **Gatekeeper/Defender Readiness:** Signing and notarization were identified as distribution considerations.

## Functional Requirements

These are original requirements, not a current feature checklist.

### Repository Management
* **FR1:** Read a local manifest file (for example, `config.json`) containing remote repository URLs.
* **FR2:** Clone remote repositories into a local cache directory (originally a project-local `lib/`; now the shared skills-bank cache).
* **FR3:** Detect repositories that have already been downloaded.
* **FR4:** Update previously downloaded repositories.

### Skill Synchronization
* **FR5:** Locate valid skill directories within the local repository cache.
* **FR6:** Copy or link discovered skills into a configured destination directory.
* **FR7:** Safely update existing skills and avoid data corruption.
* **FR8:** Allow a custom absolute or relative synchronization destination.

### Hub Aggregation
* **FR9:** Parse skill metadata files such as `SKILL.md` and generated indexes.
* **FR10:** Generate a centralized routing manifest.
* **FR11:** Apply workflow progression rules where defined by the product.
* **FR12:** Generate routing triggers and matching scores.
* **FR12b:** Support an optional local FreeLLMAPI-compatible proxy with configurable concurrency and retry behavior.
* **FR12c:** Parse supported LLM response representations robustly.

### Diagnostics & Validation
* **FR13:** Validate the syntax and structure of the repository configuration.
* **FR14:** Validate generated CSV and JSON output structures.
* **FR15:** Detect broken paths, missing extensions, or orphaned routing entries where covered by diagnostics.
* **FR16:** Produce actionable error messages.

### Core System Execution
* **FR17:** Provide a way to invoke the CLI through the proposed NPX distribution path.
* **FR18:** Detect host platform and select the appropriate native binary in the launcher.
* **FR19:** Provide built-in command help.
* **FR20:** Separate normal output from diagnostic/error output where appropriate.

## Non-Functional Requirements

The numeric values in this section are original targets. They must not be presented as measured performance or verified guarantees without benchmark evidence.

### Performance
* **Startup Time:** Target below **50ms** from command invocation to first output.
* **Aggregation Speed:** Target processing up to 1,500 Markdown files and generating the intended routing output in under **2.0 seconds** on the hardware class specified in the original plan.
* **Memory Efficiency:** Target peak memory below **500MB** during aggregation.

### Security
* **Supply Chain Validation:** The original target required SHA-256 verification for dynamically downloaded native binaries. The current launcher behavior and release configuration determine whether verification is present and mandatory.
* **File System Boundaries:** Limit modifications to the repository cache and explicitly configured sync destinations.
* **Execution Privileges:** Avoid requiring elevated privileges for normal operation.

### Portability & Reliability
* **Zero System Dependencies:** The original target sought binaries that run on clean supported Windows, macOS, and Linux installations without extra developer toolchains.
* **Network Resilience:** Fetch should handle interrupted network operations without corrupting usable cached data and should allow a later run to retry failed repositories.
