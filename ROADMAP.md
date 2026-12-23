# Roadmap

This roadmap outlines the 6 to 12 month direction for Recall.
Priorities stay open to community feedback and adjust based on user reports and contributor capacity.
All changes on the `1.x` line preserve additive compatibility under `GOVERNANCE.md` and `scripts/contract_v1_surface.json`.

## Near term (Q1 2027)

The immediate milestone is promoting `1.3.0-rc.1` to the stable `1.3.0` release after full cross-platform upgrade verification.
Work in this cycle centers on stability, search expressiveness, and safe export workflows:

- Ship stable `1.3.0` with multi-repo project groups, bounded regex search, message aggregation, and export secret redaction.
- Improve incremental and single-session sync latency while preserving lossless SQLite upgrades from earlier `1.x` indexes.
- Harden source adapter parsing and fixture coverage across supported AI coding tools.
- Establish open governance files and onboard additional external reviewers and maintainers.

## Mid term (Q2 2027)

Mid-term work strengthens Recall as an open, local-first context layer across heterogeneous AI coding agents.
Focus areas include protocol clarity, extension ergonomics, and supply-chain assurance:

- Standardize and document open session export schemas and read-only MCP retrieval patterns for cross-agent context handoff.
- Expand the external extension ecosystem in `recall-org/extensions` while keeping core storage isolated behind the CLI JSON and JSONL protocol.
- Achieve and maintain the OpenSSF Best Practices Passing badge and expand automated security scanning in CI.
- Collect public adopter case studies and deepen cross-organization contributor participation.

## Longer term (H2 2027)

Longer-term milestones prepare Recall for durable, multi-organization stewardship in the agentic AI ecosystem.
Planned directions include interoperability and formal neutral governance:

- Align session context and memory interoperability patterns with open community standards and AAIF working groups.
- Grow cross-organization maintainership so core subsystems do not depend on a single contributor.
- Keep `1.x` stable for existing users while evaluating any future protocol or storage evolution through public design issues.

## How to propose roadmap items

Open a GitHub issue that describes the user problem, affected workflow, and expected behavior.
Discuss scope and compatibility impact with maintainers before you start large implementations.
Roadmap items become committed deliverables only when maintainers and contributors accept a concrete design issue.
