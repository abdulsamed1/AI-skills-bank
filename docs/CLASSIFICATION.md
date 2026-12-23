# Classification Rules & Methodology

This document describes the classification behavior implemented by the current Skills Bank pipeline. It distinguishes deterministic routing scores from the probabilities produced by the LLM relevance panels.

> **Important:** Rule scores such as 70, 85, 90, 95, and 100 are internal routing signals. They are not calibrated probabilities and must not be read as percentages of correctness. The LLM relevance panel uses a separate probability scale from 0.0 to 1.0.

## 1. Classification pipeline

The current flow is implemented across `src/components/aggregator/mod.rs`, `src/components/aggregator/rules.rs`, and `src/components/native_pipeline.rs`.

1. **Discover and parse skills.** The aggregator enumerates the pinned repository trees in the shared skills-bank cache and scans local `src/` for `SKILL.md` files. It parses YAML frontmatter when possible and has fallback extraction for missing or malformed frontmatter. The classification text includes the skill name, description, triggers (or tags), and source path.
2. **Apply deterministic rules.** Keyword rules, path/repository signals, explicit frontmatter assignments, and special overrides assign an initial hub, sub-hub, and routing score.
3. **Remove exact duplicates.** The aggregator keeps the first occurrence of each case-insensitive skill name and each non-empty, trimmed, case-insensitive description. This is exact-string deduplication, not Levenshtein or fuzzy matching.
4. **Optionally check semantic duplicates.** When the LLM classification path is enabled, the semantic deduplication pass compares bounded candidate pairs before classification. Candidates must share a hub and sub-hub and meet the token-overlap floor. An LLM verdict removes a later skill only when it says `duplicate=true` and its probability reaches the configured threshold. Unclear or failed verdicts keep both skills.
5. **Run LLM classification when enabled.** LLM classification is enabled by default; set `LLM_ENABLED=false` to disable it. Skills with a deterministic score of 100 bypass LLM classification. Other skills can be refined by the LLM, subject to the classification cache and provider availability.
6. **Apply manual overrides.** Explicit manual routing overrides are applied after LLM classification and take precedence over its result.
7. **Apply hard exclusions and persisted routing.** Static exclusions run after manual overrides. Existing routing is reused only for lower-scored items (below 70); that reuse is assigned score 60.
8. **Validate and write output.** Hub/sub-hub values are normalized and validated. Excluded skills are removed before routing artifacts are written.

If LLM classification is disabled or its setup/execution fails, the pipeline reapplies deterministic rules to skills whose score is below 100. The score-100 assignments are left unchanged by that fallback pass.

## 2. Hub and sub-hub registry

The valid registry is defined in `src/components/aggregator/rules.rs`. It contains four hubs and sixteen sub-hubs.

### `code-quality`
- **`testing-qa`** — testing, TDD, test frameworks, debugging, code review, clean code, and refactoring.
- **`version-control`** — Git, GitHub/GitLab workflows, pull requests, and CI/CD-related version-control work.
- **`security`** — application and infrastructure security, authentication, vulnerabilities, penetration testing, threat detection, incident response, and related security work.

### `frontend`
- **`web-frameworks`** — frontend frameworks and state-management tools, including React, Next.js, Vue, Nuxt, Angular, and Svelte.
- **`ui-ux`** — interface and experience design, styling, design systems, responsive design, prototyping, and accessibility.

### `server-side`
- **`prompting-factory`** — prompt engineering, system/agent prompts, skill authoring, context compression, and LLM-application workflows.
- **`architect`** — API design, system/software architecture, backend frameworks, microservices, and dependency injection.
- **`databases`** — relational and NoSQL databases, schemas, migrations, ORMs, transactions, and query optimization.
- **`caching`** — cache systems, cache strategies, TTL, and eviction policies.
- **`messaging`** — brokers, queues, event-driven systems, event sourcing, and background jobs.
- **`containers`** — Docker, Kubernetes, container orchestration, and related infrastructure.
- **`serverless-edge`** — serverless and edge platforms, including Cloudflare Workers and AWS Lambda.
- **`observability`** — telemetry, metrics, logging, monitoring, and tracing.

### `business`
- **`business-strategy`** — product management, planning, go-to-market, business metrics, and operating procedures.
- **`marketing`** — SEO/AEO, copywriting, social media, advertising, and campaigns.
- **`sales`** — lead generation, outreach, CRM workflows, sales pipelines, and customer success.

The descriptions above summarize the registry's intended areas. The keyword, anchor, and negative-keyword lists in `rules.rs` are the actual matching inputs and may be more detailed than these summaries.

## 3. Deterministic routing scores

The initial rule pass assigns the following scores in `rules::apply_rules`:

| Assignment source | Score | Implemented behavior |
|---|---:|---|
| Canonical explicit hub/sub-hub assignment | 100 | A valid explicit frontmatter assignment is canonicalized and accepted. |
| Special Cloudflare routing | 100 | Explicit Cloudflare signals can route to `server-side/serverless-edge`, with a special case for the master Cloudflare skill. |
| Repository/path inference | 90 | Recognized repository names, path aliases, and hub path components can determine the assignment. |
| Ranked keyword rules | 85 | Keyword, anchor, negative-keyword, and conflict-resolution logic selects a matching sub-hub. |
| Business/marketing salvage pass | 80 | A lower-threshold matching pass is restricted to the business and marketing hubs. |
| Default rule fallback | 70 | When no earlier rule matches, the initial fallback is `business/business-strategy`. |
| Security content override | 95 | At least two configured security signals in the skill name/description can override another assignment to `code-quality/security`. |
| Prompt/skill-authoring override | 95 | At least one configured prompt/skill-authoring signal in the skill name/description can override another assignment to `server-side/prompting-factory`. |

The security and prompting overrides are applied after the initial assignment branches, so they can replace an earlier path or keyword result. The table describes the score assigned by these branches; it is not a calibrated confidence scale.

### How keyword-rule ranking works

For each sub-hub rule:
- Each matching positive keyword contributes 4 points.
- Each matching negative keyword subtracts 5 points.
- If the rule has anchor keywords, a matching anchor adds 5 points; no matching anchor subtracts 15 points.
- A rule must first pass its positive-keyword and anchor checks.
- Candidate rules are sorted by rule score, then by number of keyword hits, then by hub priority.
- Near-tied candidates within five rule points are passed through the conflict-resolution table. If no explicit conflict rule resolves them, hub priority is used.

The hub priority used as a final tie-break is `code-quality`, then `server-side`, then `frontend`, then `business`.

The explicit conflict table currently includes:
- `security` over selected language sub-hubs.
- `testing-qa` over selected language sub-hubs.
- `sales` over `marketing` and `business-strategy`.

This is narrower than a universal rule that security or testing always wins against every possible sub-hub.

## 4. LLM relevance classification

The LLM path is controlled by `LLM_ENABLED` (default: enabled). It does **not** use a rule-score cutoff of 95.

### Which skills are sent to the LLM?

The classification worker skips skills whose deterministic `match_score` is at least 100. Other skills are eligible for LLM refinement, unless a usable cached classification is available. Therefore, scores such as 90, 85, 80, 70, and 95 do not by themselves prevent LLM classification.

### Two-stage relevance panels

The current relevance implementation asks the model to score candidates separately:

1. **Hub panel:** estimate the relevance of the skill to each valid hub.
2. **Sub-hub panel:** after a hub wins, estimate relevance to the sub-hubs belonging to that hub.

The prompt asks for a probability between 0.0 and 1.0 for every candidate. The response is strictly parsed: missing, duplicated, unknown, malformed, or out-of-range scores are rejected rather than silently defaulted.

The default winner threshold is `0.5`, configurable with `LLM_PANEL_THRESHOLD`. A candidate must score **strictly greater** than the threshold. If the top scores tie, the panel abstains rather than selecting an arbitrary winner. If a hub is selected but the sub-hub panel abstains, the implementation can retain the hub with its default sub-hub and a capped score.

The LLM's panel probability is a model estimate, not a guarantee of real-world calibration. The integer `match_score` stored on a skill is derived from the selected panel probability; it should not be conflated with the deterministic rule score.

### Batching, concurrency, and fallback

- `LLM_BATCH_SIZE` controls the number of skills in a classification chunk (default 10).
- `LLM_CONCURRENCY` controls the number of concurrent classification tasks (default 10 in the implementation).
- `LLM_MAX_RETRIES`, `LLM_INITIAL_BACKOFF_MS`, and `LLM_MAX_BACKOFF_MS` configure retry/backoff behavior.
- A classification cache avoids repeating work for usable, version-matched entries.
- When classification cannot produce a result, the pipeline can fall back to deterministic rules for the affected skills.

## 5. Provider selection and fallback

Provider configuration is resolved from environment variables in `src/components/llm/config.rs`:
- `LLM_PROVIDER` takes precedence over `GV_PROVIDER_PRIMARY`.
- If FreeLLMAPI credentials or URL variables are present, configuration selects `freellmapi`.
- If no provider is specified, the configuration defaults to `freellmapi`.
- The selected provider needs the corresponding credential configuration.

The classification worker can build a provider rotation from:
1. The configured primary provider.
2. `LLM_FALLBACK_PROVIDER`, when configured and usable.
3. Providers listed in `GV_PROVIDER_FALLBACKS`, when configured and usable.
4. Built-in direct-provider candidates when the primary is not `freellmapi` or `custom`.

When the primary provider is `freellmapi` or `custom`, the worker skips its built-in direct-provider fallback candidates because the proxy is expected to handle provider routing itself. This does not establish that a proxy will automatically rotate a fixed number of providers or keys; that behavior depends on the proxy's own configuration.

## 6. Semantic duplicate detection

Semantic deduplication is separate from classification and from the aggregator's exact-string duplicate check.

- It considers pairs that already share the same hub and sub-hub.
- It uses token Jaccard overlap to select candidate pairs.
- `LLM_DEDUP_OVERLAP` sets the overlap floor (default 0.30).
- `LLM_DEDUP_MAX_PAIRS` caps candidate pairs per run (default 500).
- Uncached pairs are sent in batches of ten.
- `LLM_DEDUP_THRESHOLD` sets the minimum duplicate probability (default 0.80).
- Verdicts are cached in `~/.skills-bank/dedup-verdicts.json` by default; `LLM_DEDUP_CACHE_PATH` can override the path.
- The default verdict-cache TTL is seven days, controlled by `LLM_CACHE_TTL_DAYS`.

A skill is removed only when the verdict explicitly says `duplicate=true` and meets the threshold. A failed request, malformed verdict, or uncertain result keeps both skills. The later item in a qualifying pair is the one marked for removal.

## 7. Configuration reference

| Variable | Purpose | Default / behavior |
|---|---|---|
| `LLM_ENABLED` | Enable or disable the LLM classification path | Enabled when unset; `false`, `0`, `no`, or `off` disables it. |
| `LLM_PROVIDER` | Primary LLM provider selection | Takes precedence over `GV_PROVIDER_PRIMARY`. |
| `GV_PROVIDER_PRIMARY` | Primary provider when `LLM_PROVIDER` is unset | Falls back to `freellmapi` if neither is set. |
| `LLM_FALLBACK_PROVIDER` | Additional explicit fallback provider | Optional. |
| `GV_PROVIDER_FALLBACKS` | Comma-separated fallback provider candidates | Optional. |
| `LLM_PANEL_THRESHOLD` | Hub/sub-hub relevance threshold | 0.5; winner must be strictly greater. |
| `LLM_BATCH_SIZE` | Classification batch size | 10. |
| `LLM_CONCURRENCY` | Concurrent classification tasks | 10 in code; the checked-in `.env.example` may set a different value. |
| `LLM_MAX_RETRIES` | Retry count | 3. |
| `LLM_INITIAL_BACKOFF_MS` | Initial retry delay | 500 ms. |
| `LLM_MAX_BACKOFF_MS` | Maximum retry delay | 60,000 ms in code. |
| `LLM_SEMANTIC_DEDUP` | Enable/disable semantic duplicate checking | Enabled when the LLM path calls the pass; false-like values disable it. |
| `LLM_DEDUP_OVERLAP` | Candidate token-overlap floor | 0.30. |
| `LLM_DEDUP_MAX_PAIRS` | Maximum candidate pairs | 500. |
| `LLM_DEDUP_THRESHOLD` | Duplicate probability threshold | 0.80. |
| `LLM_CACHE_TTL_DAYS` | Semantic duplicate verdict cache TTL | 7 days. |
| `LLM_MAX_BODY_CHARS` | Maximum description/body characters sent by semantic dedup | 400. |

For provider-specific credentials, model names, API URLs, and additional TLS settings, consult `src/components/llm/config.rs` and the tracked `.env.example`. Keep secrets in the local `.env` file and never commit populated credentials.

## 8. Implementation references

- `src/components/aggregator/mod.rs` — skill discovery, frontmatter parsing, initial rules pass, and exact duplicate removal.
- `src/components/aggregator/rules.rs` — hub registry, keyword/anchor/negative rules, routing scores, path inference, conflict resolution, and validation.
- `src/components/native_pipeline.rs` — orchestration order, LLM enablement, manual overrides, exclusions, persisted routing, and output generation.
- `src/components/llm/relevance.rs` — relevance-panel prompts, strict parsing, thresholds, and winner/abstention logic.
- `src/components/llm/dedup.rs` — semantic duplicate candidate selection, verdict threshold, and verdict cache.
- `src/components/llm/config.rs` — provider selection, credentials, endpoints, and model configuration.
