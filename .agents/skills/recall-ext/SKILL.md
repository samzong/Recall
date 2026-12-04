---
name: recall-ext
description: Develop and verify Recall's extension host and its stable CLI boundary. Use for extension host implementation or standalone extension integration.
---

# Recall Ext

Read `docs/extensions.md` for the extension boundary, CLI protocol, and managed
installation contract. Resolve implementation disagreements before changing behavior.

## Ownership

- Core owns `src/extension.rs`, `src/extension/catalog.rs`, and
  `src/extension/transport.rs`.
- Official business extensions live in `recall-org/recall-<name>` repositories.
  Read that repository's instructions before changing an extension.
- [recall-org/extensions](https://github.com/recall-org/extensions) owns the
  official catalog and `recall-probe` reference implementation. Use that
  reference for a minimal package layout. Do not add extension workspace
  members to core.

## Develop

- Implement `--recall-extension-manifest` with `name`, package `version`,
  `protocol`, and `min_recall`. Choose compatibility values from consumed CLI
  features. Remote providers also declare `transport_version`.
- Consume CLI JSON/JSONL. Never read `recall.db` or link Recall internals.
- Pass an explicit `--project` on scoped Recall queries and syncs. Use `all`
  only for global work. Omitted scope follows the caller's working directory.
- `recall session show --format json` returns metadata by default. Request
  `--messages` or `--include metadata,messages` for transcripts.
- Trace host changes through catalog selection, checksums, manifest validation,
  managed dispatch, removal, and remote transport callers. Do not add PATH
  discovery or a third-party registry.

## Verify

Run the extension repository's checks for standalone changes. For host changes,
run `cargo test --lib extension::tests` and root `make check`.

Use an isolated HOME and XDG directories for a live installation probe. Run
`recall ext list --available`, `recall ext install probe`, and `recall probe`.
The list must include the catalog's newest compatible probe version, and
execution must print `Recall extension host probe OK`. Remove the isolated
installation after recording the result. Never use the live user index.

## Release

Bump a package version only for an authorized release. Follow the standalone
repository's release procedure for tags, archives, manifests, and checksums.
Use the registry's `catalog-sync.yml` to add published versions. Do not edit
immutable catalog entries or couple extension and core releases unless protocol
compatibility requires it.

The primary catalog is https://recall-org.github.io/extensions/catalog.json.
Core Pages mirrors it for clients through `1.0.0-rc.5`. See
`docs/extensions/distribution.md` for release ownership and legacy compatibility.
