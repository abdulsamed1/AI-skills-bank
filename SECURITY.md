# Security Policy

## Supported versions

| Version | Support status |
| --- | --- |
| 0.1.x | Supported |

## Security scope and boundaries

`skills-bank` collects third-party repositories containing `SKILL.md` files, classifies their metadata/content, generates routing artifacts, and synchronizes generated files or links to configured destinations.

The following boundaries matter:

- Aggregation reads skill files as data; it does not make the skill's instructions trustworthy.
- Generated routing files and symlinks can expose third-party skill content to AI tools that consume the synchronized directories. Treat imported skill content as untrusted instructions and review its provenance before enabling it in an agent workflow.
- The project does not claim to sandbox an AI agent that later reads or follows a skill.
- Fetching invokes the external Git executable to clone or update configured repositories. Git and the remote repositories are therefore part of the acquisition trust boundary.
- Sync can create links and copy files into configured destinations. Review `config.json` sync targets before running it, especially when using the force-link path that may move an existing destination directory to a timestamped backup.

## Filesystem guarantees and limitations

Do not interpret the helper names or comments as a guarantee that the complete operation is transactional:

- File writes attempt a temporary-file-and-persist operation, but fall back to direct writes if temporary creation or persistence fails.
- Directory synchronization stages a copy and then merges its contents into the destination; it does not atomically replace the complete destination tree.
- The CLI processes sync targets sequentially. A later target failure does not roll back earlier targets.
- Aggregation removes and recreates the generated output directory before writing the replacement artifacts.

These are implementation characteristics, not a substitute for backups or review of destination paths.

## Credential handling

Provider credentials are configured through environment variables and local environment files. Keep real credentials out of Git, skill files, generated manifests, routing CSVs, logs, and issue reports. The example environment files contain placeholders; replace them locally and do not commit the resulting secret-bearing file.

Do not assume that importing or synchronizing a skill requires or authorizes sharing credentials with that skill or with an external provider.

## Reporting a vulnerability

Please do not disclose an exploitable vulnerability or secret publicly.

Use the repository's [GitHub Security Advisory reporting page](https://github.com/abdulsamed1/AI-skills-bank/security/advisories/new) for a private report. Include:

- A concise description of the issue and affected version or commit.
- Reproduction steps or a proof of concept that does not expose real secrets or user data.
- The affected component and potential security impact.
- Any relevant logs with credentials and personal data removed.

