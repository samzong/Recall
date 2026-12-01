# Contract checks

Extension versions and `min_recall` use SemVer precedence, including prerelease stages and numeric sequence numbers.
For example, `1.0.0-rc.1` cannot satisfy `min_recall: 1.0.0`.
Prerelease extension releases do not enter the stable catalog.

Run `make check` to build the workspace and exercise its public contracts.
The command runs `python3 scripts/check-contracts target/debug/recall --extensions` after the Rust tests.
This smoke check uses temporary homes and synthetic native fixtures. It covers:

- rx-agent sync, event backfill, list, search, export, usage, resume preview, and handoff rejection with an installed launcher stub.
- Import preview without index creation, legacy index migration, or changes to existing database bytes.
- Semantic status without index creation, automatic upgrades of initialized older indexes, and invalid-index rejection without changes to database or configuration bytes.
- Session repository identity inside a real Git hook with inherited repository variables and URL rewriting.
- CodeBuddy and Cursor native usage with fractional, negative, out-of-range, and maximum integer counts, plus saturating arithmetic.
- MCP stdio and extension manifests.

These checks compare the main database file and configuration bytes; SQLite may create WAL coordination files when reading a healthy WAL index.

Semantic status reads current indexes through a read-only connection. Semantic status and enable automatically upgrade initialized older indexes after a read-only preflight.
Semantic status does not create a missing index. Corrupt, uninitialized, or unsupported indexes fail before database writes or configuration saves.
To test a downloaded core binary, run `python3 scripts/check-contracts /path/to/recall` from the repository.
The script removes its temporary index and fixture after the run.
The v1.0.0-rc.1 preparation run passed on macOS arm64. CI runs the same check on Linux.

## Release and surface compatibility checks

`scripts/contract_v1_surface.py` locks the `1.0` CLI command tree, flags, aliases, and `config.json` keys in `scripts/contract_v1_surface.json`.
`scripts/check-contracts` runs this compatibility test during `make check` to detect breaking removals or renames while allowing additive extensions.

`scripts/release-smoke` exercises packaged release archives and isolated local smoke runs.
Before tagging, run `python3 scripts/release-smoke local target/release/recall` to test isolated sync and usage without opening the live user index.
During release builds, `build-binaries.yml` and `release.yml` run `scripts/release-smoke archive` on packaged artifacts and test an in-place SQLite upgrade from the previous release baseline.
