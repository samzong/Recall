# Maintainers

This file lists the active and emeritus maintainers of Recall.
See `GOVERNANCE.md` for how maintainers are nominated, approved, and transitioned to emeritus status.
All maintainers follow `CODE_OF_CONDUCT.md` and the security process in `SECURITY.md`.

## Active maintainers

| Name | GitHub ID | Affiliation | Focus |
| --- | --- | --- | --- |
| Sam Zong | `@samzong` | Independent | Project founder, core architecture, contracts, releases, security |

## Module and extension maintainers

Module and extension maintainers own specific `Recall` subsystems or official `recall-org` extension repositories.
They review pull requests, triage issues, and maintain releases in their assigned repositories.
Core release signing, `1.x` contract governance, and security disclosure stay with the active maintainers above.

| Name | GitHub ID | Affiliation | Focus |
| --- | --- | --- | --- |
| Frank Yang | `@frankekn` | Omnidrome | OpenCode incremental sync, atomic refresh, TUI navigation |
| Guanpeng Long | `@zhexulong` | ShanghaiTech University | `recall-reflect` extension |
| Kina | `@delete-cloud` | Independent | `recall-opendal` extension, OpenCode adapter, semantic search options |
| www | `@nonlog` | Independent | `recall-delete` extension, TUI graphics and icons |

## Responsibilities

Maintainers steward the long-term health, neutrality, and reliability of Recall.
Core responsibilities include these duties:

- Triage incoming issues and pull requests in a timely and respectful manner.
- Review changes for correctness, compatibility, security, and maintainability.
- Protect the `1.x` CLI, MCP, extension, and lossless SQLite upgrade contracts.
- Maintain CI gates, contract tests, and signed release pipelines.
- Enforce `CODE_OF_CONDUCT.md` and handle private vulnerability reports under `SECURITY.md`.

## Review expectations

Pull requests undergo review against the repository quality bar before merge.
Maintainers evaluate submissions against these criteria:

- The change resolves the stated user problem without unintended scope expansion.
- CLI, JSON, JSONL, MCP, and `config.json` contracts remain backward compatible across `1.x`.
- Real behavior evidence in `## Test evidence` matches the changed entrypoint.
- Local and CI gates pass without weakening existing checks or adding license exceptions.
- Documentation stays aligned with user-visible behavior and command flags.

## Security contacts

Do not open public issues for security vulnerabilities.
Send vulnerability reports privately using the instructions in `SECURITY.md`.
Maintainers coordinate triage, remediation, and disclosure through those private channels.

## Emeritus maintainers

No emeritus maintainers are listed yet.
Former maintainers who step down or become inactive move here under `GOVERNANCE.md`.
Their past contributions remain recognized in the repository history.
