# Extension Distribution

### Current Binary Releases

Official business extensions release from their `recall-org/recall-<name>`
repositories. The `recall-org/extensions` repository owns the registry and
`recall-probe` reference implementation.

1. Run the extension repository's checks and increase its package version.
2. Follow that repository's release procedure to publish a version tag.
   Business extensions use `v<version>`. The probe uses `recall-probe-v<version>`.
3. The release workflow compares the tag, package metadata, and manifest.
   It builds archives for macOS, Linux, and Windows, then publishes release
   assets and `checksums.txt`.
4. Run `catalog-sync.yml` in `recall-org/extensions` with the extension name and
   release tag. The workflow inspects release archives and adds an immutable
   entry to `catalog.json`.
5. The registry deploys the catalog to GitHub Pages. Core does not publish
   extension binaries or commit catalog updates.

Asset names:

```text
recall-<name>-v<version>-aarch64-apple-darwin.tar.gz
recall-<name>-v<version>-x86_64-apple-darwin.tar.gz
recall-<name>-v<version>-aarch64-unknown-linux-gnu.tar.gz
recall-<name>-v<version>-x86_64-unknown-linux-gnu.tar.gz
recall-<name>-v<version>-x86_64-pc-windows-msvc.zip
```

```mermaid
flowchart TD
  Tag["extension repository version tag"] --> Build["validate and build target archives"]
  Build --> Release["GitHub Release assets and checksums.txt"]
  Release --> Catalog["registry catalog-sync.yml"]
  Catalog --> Pages["registry GitHub Pages catalog"]
  Pages --> Install["recall ext install / upgrade"]
  Pages --> Mirror["Recall Pages mirror every six hours"]
  Mirror --> Legacy["older Recall clients"]
```

### Catalog

The [recall-org/extensions](https://github.com/recall-org/extensions) repository
owns `catalog.json`. Its primary URL is:

```text
https://recall-org.github.io/extensions/catalog.json
```

`recall ext install` and `recall ext upgrade` fetch this catalog from GitHub
Pages. Catalog entries contain published archive URLs and SHA-256 checksums.
The registry adds entries only after release assets pass its checks. Existing
entries are immutable. Historical entries still point to `samzong/Recall`
release assets, which remain available.

Recall clients from `0.2.10` through `1.0.0-rc.5` use the legacy URL:

```text
https://samzong.github.io/Recall/extensions/catalog.json
```

The core repository's `pages.yml` fetches the primary catalog, requires schema 1
and a nonempty extension map, then deploys a mirror at this URL. It runs every
six hours, on changes to that workflow, or through manual dispatch. It does not
commit catalog updates. A failed fetch or invalid catalog stops deployment.
Existing clients keep their catalog URL. New core builds use the primary URL.

Catalog shape:

```json
{
  "schema": 1,
  "extensions": {
    "probe": {
      "description": "Extension host probe",
      "versions": {
        "0.1.2": {
          "protocol": 2,
          "min_recall": "0.4.0",
          "targets": {
            "aarch64-apple-darwin": {
              "url": "https://github.com/recall-org/extensions/releases/download/recall-probe-v0.1.2/recall-probe-v0.1.2-aarch64-apple-darwin.tar.gz",
              "sha256": "<hex>"
            }
          }
        }
      }
    }
  }
}
```

### Managed Install Root

Recall manages official installs outside the user's PATH.

```text
<data_dir>/recall/extensions/
  installed.json
  bin/
    recall-<name>
  packages/
    <name>/
      <version>/
        recall-<name>
        manifest.json
```

`<data_dir>` follows the same `dirs::data_dir()` convention as
`<data_dir>/recall/recall.db`.

Scheduled remote sync uses this managed directory and does not use PATH.
See [scheduled remote sync](../remote-sync.md#scheduled-remote-sync) for its
scheduler environment and failure diagnostics.

`installed.json` is local host state, not a copy of the manifest or catalog. It
stores only the installed version and the offline help description:

```json
{
  "schema": 1,
  "extensions": {
    "probe": {
      "version": "0.1.0",
      "description": "Official Recall extension host probe"
    }
  }
}
```

Compatibility metadata such as `protocol` and `min_recall` stays in the
manifest and catalog. The installed package keeps `manifest.json` for audit or
future compatibility checks, but `installed.json` should not duplicate it.

```mermaid
flowchart TD
  Command["recall NAME"] --> Core{"core command?"}
  Core -- yes --> CoreRun["run core command"]
  Core -- no --> State{"installed.json exists?"}
  State -- yes --> Recorded{"NAME in installed.json?"}
  Recorded -- no --> Error["unknown command"]
  Recorded -- yes --> Package{"recorded packages/NAME/VERSION/recall-NAME executable?"}
  Package -- yes --> PackageRun["run packages/NAME/VERSION/recall-NAME"]
  Package -- no --> Mirror["extensions/bin/recall-NAME"]
  State -- no --> Mirror
  Mirror --> Executable{"mirror executable?"}
  Executable -- yes --> MirrorRun["run extensions/bin/recall-NAME"]
  Executable -- no --> Error
```

### Install, Upgrade, Remove

Install:

```mermaid
flowchart LR
  Start["recall ext install NAME"] --> CatalogFetch["fetch catalog"]
  CatalogFetch --> Select["select newest compatible version + target"]
  Select --> Download["download archive"]
  Download --> Checksum["verify sha256"]
  Checksum --> Unpack["unpack to temp dir"]
  Unpack --> Manifest["validate manifest"]
  Manifest --> Move["stage into packages/NAME/VERSION"]
  Move --> State["update installed.json"]
  State --> Link["update bin mirror"]
```

Upgrade is the same flow starting from `installed.json`, selecting a newer
compatible version. Remove first removes the entry from `installed.json`, then
deletes the managed `extensions/bin/recall-NAME` mirror and `packages/NAME` directory.

`recall ext list` shows installed official extensions as name, installed version, and
description. `recall ext list --available` shows official catalog entries and
the newest compatible version for the current platform and Recall protocol.

Root help (`recall --help` or `recall help`) shows installed official
extensions between `Commands` and `Options` using the extension name plus the
catalog description stored in local `installed.json`. It does not fetch the
catalog at help-render time.
