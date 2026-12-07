# Recall

- Run `make check` before pushing.
- Machine-output commands emit only requested data on stdout; progress and warnings go to stderr.
- Never run an unreleased binary against the live user `recall.db`.
- Breaking changes to CLI, stdout JSON/JSONL, MCP, `config.json`, or `1.x` SQLite upgrades require an existing GitHub issue, explicit owner approval, `!` commit subject, `## Breaking changes` PR section, and the owner-applied `breaking-change-approved` label. Agents must never apply that label or merge breaking PRs.
