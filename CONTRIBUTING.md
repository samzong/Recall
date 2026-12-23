# Contributing to Recall

Contributions to Recall are licensed under the MIT License in `LICENSE`.
Read `AGENTS.md` before you change code or open a pull request.
Read the nested `AGENTS.md` files before you change `src/adapters/`, `src/db/`, or `src/tui/`.

## Claim an issue

Every pull request from an external contributor must resolve an open issue assigned to the author.
Repository owners, members, and collaborators are exempt from routine assignment rules.
Follow these steps before you start work:

1. Find an open issue or open a new issue to discuss your change first.
2. Run `gh issue view <issue>` to inspect the current `assignees` list.
3. If the issue is unassigned, comment `/assign` on the issue and wait until your account appears in `assignees`.
4. Include `Closes #<issue>` in your pull request description so the contribution gate links your work.

Assignments with no linked pull request after 15 days can return to the unassigned pool.

## Local setup and checks

Install the Rust toolchain declared in `rust-toolchain.toml` and the quality tools listed in `docs/ci.md`.
Enable the repository commit hooks so Git adds the required sign-off automatically.
Run these commands from the repository root:

```sh
git config core.hooksPath .githooks
make build
```

Before you push, run `make check`.
This target runs `cargo metadata`, `make audit`, `typos`, `make workflows`, `cargo fmt`, `make lint`, `make doc`, `make test`, `cargo build --locked --workspace`, and `python3 scripts/check-contracts target/debug/recall`.
Run `cargo test <filter>` for focused tests during development.
Keep `Cargo.lock` unchanged during checks, and review `deny.toml` before you change any dependency.

## Commits and pull requests

A human must open each pull request and author every commit.
Bot and agent accounts cannot open pull requests, author commits, or sign off commits.
Follow these rules for every submission:

1. Sign off every commit with `git commit -s` using an email linked to your GitHub account.
2. Use Conventional Commits subjects such as `feat(scope): summary` or `fix(scope): summary`.
3. Add a `## Test evidence` section to the pull request description. Include the tool and version, operating system, real command, observed Recall output, and anything you did not test.
4. Keep credentials, private configuration, and machine-specific paths out of commits and pull request text.

Unit tests and `make check` output alone do not satisfy the `## Test evidence` requirement.
For source adapters, read `DEVELOPMENT.md`.
For external extensions, read `docs/extensions.md` and keep extensions on the stable CLI JSON or JSONL protocol.

## Breaking changes

Recall follows SemVer 2.0.0 after `1.0.0`.
Breaking changes include removing or renaming CLI subcommands, flags, published JSON fields, MCP tools, required MCP inputs, documented `config.json` keys, or lossless `1.x` SQLite upgrades.
Before you open a breaking pull request, follow these rules:

1. Open or reference a GitHub issue created before the pull request to discuss the incompatibility and migration path.
2. Obtain explicit approval from the repository owner before you implement the change.
3. Mark the Conventional Commit subject with `!` and add a `## Breaking changes` section to the pull request description.
4. Wait for the repository owner to apply the `breaking-change-approved` label before merge.

## Conduct and security

All contributors follow `CODE_OF_CONDUCT.md`.
Do not open public issues for security vulnerabilities.
Report vulnerabilities privately through the process in `SECURITY.md`.
