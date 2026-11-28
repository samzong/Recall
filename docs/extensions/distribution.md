# Extension Distribution

### Current Binary Releases

[Contract checks](../contracts.md).

The current release workflow for packages in this repository:

1. A pull request changes `extensions/recall-<name>/`.
2. If the package version changed, CI verifies that the version increased, the
   release tag does not already exist, the package builds, and the manifest
   matches the package metadata.
3. After merge to `main`, the workflow detects official extension package
   versions whose `recall-<name>-v<version>` tag does not exist.
4. The workflow creates the missing extension tag and dispatches the extension
   release job for that tag.
5. The release job builds only that package:

   ```bash
   cargo build --locked -p recall-<name> --release --target <target>
   ```

6. The release job uploads binaries and `checksums.txt` to the GitHub Release.
7. The catalog job publishes the generated catalog entry.

Asset names:

```text
recall-<name>-v<version>-aarch64-apple-darwin.tar.gz
recall-<name>-v<version>-x86_64-apple-darwin.tar.gz
recall-<name>-v<version>-x86_64-unknown-linux-gnu.tar.gz
recall-<name>-v<version>-x86_64-pc-windows-msvc.zip
```

```mermaid
flowchart TD
  PR["PR changes extension code"] --> Version{"package version changed?"}
  Version -- no --> MergeOnly["merge only<br/>no extension release"]
  Version -- yes --> Check["PR check<br/>version increased<br/>tag absent<br/>manifest valid"]
  Check --> Merge["merge to main"]
  Merge --> Tag["workflow creates<br/>recall-NAME-vVERSION"]
  Tag --> Build["build target archives"]
  Build --> Release["GitHub Release assets<br/>checksums.txt"]
  Release --> Catalog["publish catalog entry"]
  Catalog --> Pages["GitHub Pages<br/>latest catalog"]
  Pages --> Install["recall ext install / upgrade"]
```

### Catalog

Official catalog path:

```text
website/public/extensions/catalog.json
https://samzong.github.io/Recall/extensions/catalog.json
```

`recall ext install` and `recall ext upgrade` read the latest catalog from
GitHub Pages. They do not depend on the catalog embedded in the user's current
Recall binary. A release may also attach a snapshot catalog as a GitHub Release
asset for audit and reproduction, but the live install source is the Pages
catalog.

`website/public/extensions/catalog.json` is generated release state. Today, the
workflow builds entries from `extensions/**` in this repository. This is the
current publishing source, not a provider eligibility rule. The workflow adds
entries after release binaries exist, with their asset URLs and SHA-256 checksums.

Catalog shape:

```json
{
  "schema": 1,
  "extensions": {
    "probe": {
      "description": "Extension host probe",
      "versions": {
        "0.1.0": {
          "protocol": 1,
          "min_recall": "0.2.10",
          "targets": {
            "aarch64-apple-darwin": {
              "url": "https://github.com/samzong/Recall/releases/download/recall-probe-v0.1.0/recall-probe-v0.1.0-aarch64-apple-darwin.tar.gz",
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
See [scheduled remote sync](../remote-sync.md#scheduled-remote-sync-macos) for its
LaunchAgent environment and failure diagnostics.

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
  Core -- no --> Managed{"managed extension?"}
  Managed -- yes --> ManagedBin["extensions/bin/recall-NAME"]
  Managed -- no --> Error["unknown command"]
  ManagedBin --> Package["packages/NAME/VERSION/recall-NAME"]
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
  Manifest --> Move["move into packages/NAME/VERSION"]
  Move --> Link["switch bin entry"]
  Link --> State["update installed.json"]
```

Upgrade is the same flow starting from `installed.json`, selecting a newer
compatible version. Remove deletes only the managed package, managed bin entry,
and `installed.json` entry.

`recall ext list` shows installed official extensions as name, installed version, and
description. `recall ext list --available` shows official catalog entries and
the newest compatible version for the current platform and Recall protocol.

Root help (`recall --help` or `recall help`) shows installed official
extensions between `Commands` and `Options` using the extension name plus the
catalog description stored in local `installed.json`. It does not fetch the
catalog at help-render time.
