# Security Policy

## Supported versions

Security fixes land on `main` and ship in the latest `v1.x` release line.
Older minor versions and `v0.x` releases do not receive security updates.
Upgrade to the latest stable `v1.x` release before you report an issue on an older binary.

## Reporting a vulnerability

Do not open a public GitHub issue for a security vulnerability.
Public disclosure exposes users before a fix is available.
Report vulnerabilities through one of these private channels:

- GitHub Security Advisories at https://github.com/recall-org/Recall/security/advisories/new.
- Direct email to [samzong.lu@gmail.com](mailto:samzong.lu@gmail.com).

Include the Recall version, your operating system, reproduction steps, and the observed impact.
Do not send live credentials, API keys, or unrelated personal conversation logs in the report.
Maintainers target a first response within 7 days and coordinate a fix before public disclosure.

## Scope

In-scope security reports cover defects in Recall core, its embedded skill, its MCP server, and its official release pipeline.
Examples of in-scope issues include these categories:

- Command injection or argument injection when Recall resumes or hands off sessions to external coding tools.
- Path traversal, symlink escape, or unsafe archive and SQLite handling during sync, import, restore, or export.
- Leakage of host secrets, tokens, or private paths in logs, MCP responses, redacted exports, or published HTML bundles.
- Authentication, credential handling, or unsafe TLS behavior in remote sync and publishing flows.
- Boundary violations where extension integration bypasses the documented CLI protocol or compromises release provenance.

Out-of-scope reports cover issues outside the Recall codebase.
Examples of out-of-scope issues include these categories:

- Vulnerabilities inside third-party AI coding tools whose local session files Recall indexes.
- Vulnerabilities in upstream Rust crates that require an upstream fix first, though dependency update issues are welcome.
- Physical access, local account compromise, or social-engineering attacks unrelated to Recall code.

## Disclosure and credit

After maintainers prepare a fix, Recall publishes a security release with updated checksums and build attestations.
Reporters receive credit in the release notes unless they request anonymity.
Coordinate public blog posts or advisories with maintainers until the fix release is live.
