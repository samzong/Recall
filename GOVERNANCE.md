# Governance

Recall is an open-source project governed in the open through GitHub issues, pull requests, and public documentation.
This document defines project roles, decision-making rules, maintainer admission, and compatibility commitments.
Governance remains vendor-neutral and does not tie core technical decisions to any single commercial product or employer.

## Project roles

Participation in Recall is open to all individuals regardless of affiliation.
Contributors earn responsibility through sustained, high-quality work in public.
The project defines three roles:

- Contributors open issues, report bugs, submit pull requests, improve documentation, and test releases.
- Reviewers provide technical feedback on issues and pull requests and help triage incoming reports.
- Maintainers hold commit access, guide technical direction, enforce project policies, and publish releases.

Current maintainers are listed in `MAINTAINERS.md`.

## Decision process

Routine bug fixes, documentation updates, and scoped features use lazy consensus on public GitHub pull requests.
If no maintainer raises an objection and all required checks pass, a maintainer can merge the change.
Larger changes follow a public review process:

1. Open a GitHub issue that explains the user problem, affected surface, tradeoffs, and compatibility impact.
2. Allow public discussion so contributors and maintainers can review the design before implementation.
3. Resolve architecture, compatibility, release, and governance decisions by majority agreement of active maintainers.

Breaking changes follow the public compatibility process in `CONTRIBUTING.md` and `AGENTS.md`.
All project decisions remain recorded in public issues, pull requests, or repository documents.

## Maintainer lifecycle

Any contributor who shows sustained technical judgment in Recall can become a maintainer.
Relevant areas include source adapters, sync and SQLite storage, search, MCP server contracts, CLI and TUI, security, contracts, and release operations.
Maintainer admission follows these steps:

1. An active maintainer nominates the candidate in a public GitHub issue or governance record with links to their sustained work.
2. Active maintainers review the nomination over a 7-day window.
3. The candidate becomes a maintainer when a majority of active maintainers approve with no unresolved objection.
4. Maintainers update `MAINTAINERS.md`, `.github/CODEOWNERS`, and GitHub team permissions.

Maintainers can step down to emeritus status at any time by notifying the other maintainers.
If a maintainer has no public activity for 6 months, active maintainers can move that person to emeritus status. Maintainers give 14 days of notice first.
Emeritus maintainers keep recognition in `MAINTAINERS.md` and can return through the normal admission process.

## Compatibility and releases

Recall follows SemVer 2.0.0 for all releases after `1.0.0`.
The `1.x` CLI and `config.json` surfaces remain additively compatible under `scripts/contract_v1_surface.json`.
Core owns index writes, storage, migrations, and sync, while extensions consume the stable CLI JSON and JSONL protocol documented in `docs/extensions.md`.

Releases that change `SCHEMA_VERSION`, remote synchronization formats, `config.json` structure, extension protocols, MCP response shapes, or release workflows ship as `-rc.N` prereleases first.
All stable release artifacts publish checksums and GitHub build attestations from the exact gated commit.

## Governance changes

Any contributor or maintainer can propose changes to this document through a public pull request.
Governance updates require majority approval from active maintainers and a 7-day public comment period before merge.
If Recall joins an open-source foundation, maintainers will adopt the foundation technical charter and update this document to match.
