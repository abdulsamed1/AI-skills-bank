# Extending Classification Domains & Rules

This guide explains how to extend the deterministic hub/sub-hub registry and keyword rules. The implementation lives in `src/components/aggregator/rules.rs`.

> **Important:** A classification change is not complete when it compiles. The registry, canonicalization, fallback behavior, tests, and generated routing artifacts must remain consistent. Review the current implementation before copying an example because the examples below are patterns, not ready-made production rules.

---

## 1. Modify keywords in an existing sub-hub

Find the relevant entry in `SUB_HUB_DEFINITIONS`. Each `SubHubRule` has three fields:

- **`keywords`** — positive terms considered by the rule scorer.
- **`anchor_keywords`** — stronger signals used to establish alignment.
- **`negative_keywords`** — terms that reduce a candidate's score and can prevent a weak match.

For example, to add a database technology to the existing `databases` rule, add the term to `keywords` only if it is a useful positive signal. Add it to `anchor_keywords` only if its presence should strongly indicate the sub-hub. Review negative keywords and neighboring sub-hubs to avoid creating overlap.

Do not assume that adding a keyword guarantees a route. The rule scorer also considers anchors, negative matches, candidate ranking, and conflict resolution. See [CLASSIFICATION.md](./CLASSIFICATION.md) for the current scoring behavior.

---

## 2. Add a sub-hub to an existing hub

Use this sequence:

1. **Choose a canonical ID.** Use a stable, lowercase, hyphenated name consistent with existing sub-hub IDs.
2. **Add its rule.** Insert a `SubHubRule` entry into the appropriate hub map inside `SUB_HUB_DEFINITIONS`.
3. **Review aliases.** If incoming metadata or LLM output may use alternate names, add only deliberate aliases to `CANONICAL_SUBHUB_ALIASES`. Each alias maps to a canonical hub and sub-hub. Do not add aliases merely as speculative synonyms.
4. **Review fallback behavior.** Check `default_subhub_for_hub()`. If the new sub-hub should become the default, update the relevant mapping deliberately; otherwise retain the existing default.
5. **Review downstream assumptions.** Search for hard-coded sub-hub lists, exclusions, conflict rules, output generation, and tests that may need to know about the new ID.
6. **Add or update tests.** Cover the intended positive match, at least one likely false-positive/negative case, canonicalization if aliases were added, and fallback behavior where applicable.
7. **Build and test.** Run the verification commands below.
8. **Regenerate output.** Run the normal aggregation workflow against an appropriate local fixture or configured source set, then inspect the generated hub/sub-hub router and routing files. Do not treat a successful compile as proof that generated routing is correct.

Example shape (illustrative; choose terms based on the actual domain):

```rust
be_sub.insert(
    "data-science",
    SubHubRule {
        keywords: vec!["pandas", "numpy", "jupyter"],
        anchor_keywords: vec!["data-science", "pandas"],
        negative_keywords: vec!["frontend", "seo"],
    },
);
```

The example only shows the rule structure. The containing hub map must also be registered in `SUB_HUB_DEFINITIONS` as the implementation currently does for each hub.

---

## 3. Add aliases

Aliases are declared in `CANONICAL_SUBHUB_ALIASES` in `rules.rs`. Each tuple has this shape:

```rust
(alias, canonical_hub, canonical_sub_hub)
```

Only add an alias when the canonicalization path should intentionally convert that input to the specified destination. Confirm that the destination hub and sub-hub are valid. Add a test that demonstrates the input alias resolves to the expected canonical pair.

---

## 4. Add a new hub

A new hub requires coordinated changes; adding a string to one list is not sufficient.

1. Add the canonical hub ID to `VALID_HUBS`.
2. Create its sub-hub map and insert a `HubDefinition` into `SUB_HUB_DEFINITIONS`.
3. Add at least one valid sub-hub and a corresponding `default_subhub_for_hub()` fallback.
4. Add any required canonical aliases, conflict-resolution rules, or policy exclusions.
5. Review LLM prompts/validation and any code that assumes the current hub set.
6. Add tests for registry validity, default routing, and representative classification behavior.
7. Regenerate and inspect the generated hub router and routing artifacts.

The current registry has four hubs. Update documentation that enumerates hubs only after the code change and generated output have been verified.

---

## 5. Verification

From the repository root:

```bash
cargo fmt -- --check
cargo check --tests
cargo test
cargo build --release
```

Then run the repository's normal `aggregate` workflow using a controlled fixture or the intended configured source set. Inspect the generated `skills-aggregated/` output for:

- The new hub/sub-hub appears in the generated router.
- The expected skill rows appear in the correct `routing.csv`.
- Canonical aliases resolve to the intended destination.
- Existing hubs and sub-hubs still route correctly.
- No unexpected broad matches or regressions appear.

These commands are verification steps, not a claim that they have been run for a particular change.
