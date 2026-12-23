# Extension distribution

Use `recall ext` (short for `recall extension`) to manage packages.
Recall 1.2.0 records whether you installed each package from the official catalog or a local archive.
Both paths install native executables in the same directory.
See [extension design](../extensions.md) for command dispatch and the manifest contract.

## Install, upgrade, remove

### Install from the catalog

Use `recall ext list --available` to see the newest compatible version of each
catalog package on this machine. An `unsupported` entry has no compatible build.
For example, try [Probe](https://github.com/recall-org/extensions), the reference extension.

```sh
recall ext list --available
recall ext install probe
recall ext list
recall probe --help
```

The installed list now includes `probe` and its version. The last command
prints help from the installed executable. `recall ext list` and `recall --help`
read local records and work offline. The available list requires network access
and includes only catalog names.

### Install or update from a local archive

Install only packages from a source you trust. Recall runs the executable
to read its manifest before installation finishes. The executable runs with
your user permissions, without a sandbox.

Get a `.tar.gz` or `.zip` archive for your operating system and CPU.
For the example below, replace `ARCHIVE` with the path to a Probe archive.
Replace `SHA256` with the 64 hexadecimal digits from a trusted source.

```sh
recall ext install probe --from-archive ARCHIVE --sha256 SHA256
recall ext list
recall probe --recall-extension-manifest
```

`--from-archive` skips the catalog. The package name can be absent from
the catalog. `--sha256` is optional and requires `--from-archive`.
If you supply the digest, Recall compares it with the archive before extraction.
A mismatch stops installation. Without the digest, Recall skips that comparison.

The archive must contain `recall-<name>` (`recall-<name>.exe` on Windows).
Keep the total size of extracted files at or below 256 MiB. Use regular
files and directories with relative paths. Recall rejects symbolic links
and parent directory components. It runs `--recall-extension-manifest` and
requires a matching name, a valid package version and a
[compatible manifest](../extensions.md#manifest).

To update offline, repeat the install command with the new archive and digest.
Recall keeps archive installations on manual updates.

### Upgrade from the catalog

Each successful install selects the source for future updates, even if the version stays the same.
Recall 1.1.0 did not record the source. Recall 1.2.0 skips those installations until you select a source.

| Command | Effect |
| --- | --- |
| `recall ext install probe` | Install the newest compatible catalog version and select catalog updates. |
| `recall ext install probe --from-archive ARCHIVE --sha256 SHA256` | Install a local archive and select manual updates. |
| `recall ext upgrade probe` | Upgrade Probe only if its recorded source is the catalog. |
| `recall ext upgrade` | Upgrade all catalog installations. Skip manual updates and unknown sources. |

Recall rejects older versions and different executables with the same version.
To replace a build that conflicts with the installed version, remove the package first.

A failed upgrade does not stop the batch. Recall reports each failure and returns
a nonzero exit status after the last package. Skips do not count as failures.

For [extension services](../extensions.md#extension-services), both installation paths
validate the new package before they stop the worker. Recall restores automatic
startup only if the source stays the same and the new package still supports services.
If the old source is unknown, Recall also removes the registration.
To authorize a supported service again, run `recall services start NAME`.

If an update stops after the version switch, `recall ext list` shows the new
version. Recall does not roll back the package. Retry the installation to repair
the executable mirror. Run `recall services start NAME` to restore the service.
Avoid older Core versions that ignore the registration and installation lock.

### Remove a package

Run `recall ext remove probe` to remove the example. Recall first stops any managed
service and removes its sign-in registration. It then removes the
installation record, the executable mirror and all managed package
versions for that name. Run `recall ext list` to confirm that the name is gone.
Removal does not clean up the extension's own output or configuration.
If you connected a remote provider, follow the
[remote sync guide](../remote-sync.md) to disconnect it before removal.

## Managed install root

Recall stores extensions under the platform data directory that also
contains `recall/recall.db`. Both installation paths use this layout.
On Windows, the executables have the `.exe` suffix.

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

Core writes the executable and manifest under `packages/`, updates
`installed.json`, then refreshes the copy under `bin/`. The schema 1 record
selects the active version. It also supplies the catalog description for
offline help. Archive installs leave the description empty.
The local `manifest.json` records the source and the executable's SHA-256 digest.
If the record is missing or no longer matches, Recall treats the source as unknown.
Recall serializes installation changes. Older versions ignore the lock and can overwrite archive installations.

Core looks for the executable under the recorded version first. If the
file is missing or lacks execute permission on Unix, Core looks under
`bin/`. If `installed.json` exists but lacks the name, an external command
cannot use a stray copy in `bin/`. Only external commands can try the mirror
when the entire record file is absent.

Built-in forwarding, Team queries and remote storage require a record.
[Scheduled remote sync](../remote-sync.md#scheduled-remote-sync) uses the same
managed directory. Copying an executable onto `PATH` does not install it.

## Catalog

[recall-org/extensions](https://github.com/recall-org/extensions) maintains
the [repository list](https://github.com/recall-org/extensions/blob/main/registry.json)
and publishes the [official catalog](https://recall-org.github.io/extensions/catalog.json).
Use the live catalog for the available versions and target archives.
For example, `delete` comes from
[recall-delete](https://github.com/recall-org/recall-delete) and `recap`
comes from [recap](https://github.com/recall-org/recap).

Each schema 1 entry has a description and a map of package versions.
Each version declares `protocol`, `min_recall` and, for new storage providers,
`transport_version`. Each target supplies an archive URL and a SHA-256 digest.

1. Core selects the highest compatible SemVer version with an archive for
   this platform. It skips entries that need a newer CLI protocol or Recall
   version, or declare an unsupported transport version.
2. For a new download, Core compares the archive with the catalog digest
   before extraction.
3. Core runs the executable and compares the manifest name, version, protocol
   and minimum Recall version with the catalog. If the catalog declares a
   transport version, the manifest must match it too.

Historical entries can still point to releases in `samzong/Recall`.
Clients from 0.2.10 through 1.0.0-rc.5 queried `https://samzong.github.io/Recall/extensions/catalog.json`,
which returns 404 after the repository moved to `recall-org/Recall`.
The [Pages workflow](../../.github/workflows/pages.yml) now publishes that mirror at
[https://recall-org.github.io/Recall/extensions/catalog.json](https://recall-org.github.io/Recall/extensions/catalog.json)
alongside the website; Recall 1.0+ clients use the official catalog at
[https://recall-org.github.io/extensions/catalog.json](https://recall-org.github.io/extensions/catalog.json).
It refreshes the mirror every six hours, on manual dispatch, and when website files or the workflow change on `main`.
It requires schema 1 and a nonempty extension map before it deploys either one.

## Current binary releases

Each extension owns its version, tests and releases. A release that uses
existing Core features needs no new Core release. Publishing an archive
alone does not add the version to the catalog.

1. Run the extension repository's checks. Match the package version and
   [manifest](../extensions.md#manifest) to the release tag.
2. Follow the repository's release procedure. Use `recall-probe-v<version>`
   for Probe in `recall-org/extensions`. Other registered repositories can
   use `v<version>` or `recall-<name>-v<version>`.
3. Publish the target archives and checksums with the release.
   Use the asset names below. The registry requires both macOS targets,
   x86-64 Linux and x86-64 Windows. Linux on Arm64 is optional.
4. For a stable release, run [Catalog Sync](https://github.com/recall-org/extensions/actions/workflows/catalog-sync.yml)
   on `main` in `recall-org/extensions` with the registered name and release tag.
   The workflow excludes prerelease tags.

```text
recall-<name>-v<version>-aarch64-apple-darwin.tar.gz
recall-<name>-v<version>-x86_64-apple-darwin.tar.gz
recall-<name>-v<version>-x86_64-unknown-linux-gnu.tar.gz
recall-<name>-v<version>-x86_64-pc-windows-msvc.zip
recall-<name>-v<version>-aarch64-unknown-linux-gnu.tar.gz
```

The [catalog script](https://github.com/recall-org/extensions/blob/main/scripts/catalog_sync.py)
computes the archive digests and reads the manifest from the x86-64 Linux build.
It rejects changes to an existing version entry. After GitHub Pages publishes
the new catalog, use `recall ext list --available` on a compatible machine
to confirm the version.
