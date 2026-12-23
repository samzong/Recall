# Install and update extensions

`recall ext` manages separate programs. Installation runs the executable with your permissions. Check that you trust the author and the source of the package first.

## Check installed and available packages

```sh
recall ext list
```

```sh
recall ext list --available
```

The first command lists installed packages. The second fetches the public catalog. An `unsupported` entry has no compatible build for this computer.

## Choose a source

This example installs Probe from the catalog. Verify the result with `recall probe`.

```sh
recall ext install probe
```

For a local archive, use this command instead. Replace `ARCHIVE` with the file path and `SHA256` with the 64 hexadecimal digits from a trusted source. Reinstalling selects the source again.

```sh
recall ext install probe --from-archive ARCHIVE --sha256 SHA256
```

## Update a catalog installation

```sh
recall ext upgrade probe
```

Recall 1.2 skips local archives and older packages with no recorded source. To update an archive installation, install the new file with its digest. To build your own extension, see the [executable and manifest requirements](https://github.com/recall-org/Recall/blob/v1.2.0/docs/extensions.md#manifest).

# See your year in Recap

`recall recap` generates a local year in review. You’ll need Recall 1.2 or later and a compatible Recap package.

## Try the demo

Check the catalog and source with `recall ext`. If you trust the package, install it. Skip installation if you already have it.

```sh
recall ext install recap
```

```sh
recall recap --demo
```

The demo uses synthetic data. If the browser stays closed, open the local URL printed in your terminal. Press Ctrl+C in that terminal to stop the preview.

## Use your own sessions

Follow `recall search` to sync the projects you want to include. Replace `2026` with your year.

```sh
recall recap --year 2026
```

If the session counts differ, let indexing finish and try again. Check the report and cards for private project details and work patterns before sharing.

# Try an example extension

Use `recall probe` to see how Recall calls a separate program. Its executable is `recall-probe`. Its package name is `probe`.

## Look for an existing installation

```sh
recall ext list
```

If you see `probe` and its version, skip to the last step. The message `No installed extensions` means there are no installed extensions.

## Find a compatible package

This command contacts the official catalog. Find `probe`. If it says `unsupported`, there is no compatible build for your system.

```sh
recall ext list --available
```

Installation runs the program under your user account. Only install a compatible package from a source you trust.

```sh
recall ext install probe
```

## Confirm that the extension starts

```sh
recall probe --help
```

The help text comes from the extension itself. If Recall reports an unknown command, check the installed list for your current user.

# Manage background services

`recall services` manages installed extensions that can run in the background for your user account. Sign-in startup is off after installation. This example requires a compatible Team client installed and configured separately.

## Check available services

```sh
recall services list
```

If you see only column headings, no installed package provides a service. Check installed versions under `recall ext`. Ordinary extensions can run without a service.

## Start now and at sign-in

Continue only if Team may sync the selected projects in the background.

```sh
recall services start team
```

```sh
recall services info team
```

`ready` means the operating system and the worker reported the same process ID. Check project sync separately.

```sh
recall team status
```

## Stop and disable sign-in startup

```sh
recall services stop team
```

Check the list again to confirm sign-in startup is off. This keeps the package, project settings and previously uploaded conversations. To withdraw a conversation, see `recall session retract`.

# Export conversations

`recall export` reads the local index. Each line of JSONL output contains a complete JSON object. To keep up with changes and retractions, see `recall export --changes`.

## Read one session without message bodies

```sh
recall export --project all --include metadata --messages none --limit 1 --with-scope
```

The first line describes the `scope`. The next line contains session details that can include private titles and paths. If you see only the first line, follow `recall search` to update the index.

## Include file activity and skills

```sh
recall export --project all --include metadata,event-files,skills --messages preview --limit 1
```

This includes message excerpts. Look for `event_files` and `skills`. Either list can be empty if the original tool recorded no activity. Removing `--limit 1` includes every matching session across all projects.

# Wait for changes

Use `recall export wait` with Recall 1.2 or later. It tells an app which projects changed. Use `recall export --changes` to read the messages.

## Get a starting point

Run this in your terminal. The value `all` watches all projects in the local index. For one repository, replace `all` with its remote URL. Use the same selection for each read.

```sh
recall export wait --project all
```

The first call returns `initial` immediately. Save the value of `watermark`. This marker lets the next call detect changes since this point.

## Read existing records before you wait

Follow `recall export --changes` until you get an empty batch. Replace `MARK` with the entire saved `watermark` value. This command waits up to 10 seconds.

```sh
recall export wait --project all --after MARK --timeout-ms 10000
```

## Decide when to read again

For `changed`, save the new `watermark` and read from the last saved position. For `timeout`, check progress again before the next wait.

For `reset`, get a new starting point and recheck each project from its saved position. Use a `watermark` to wait and a `cursor` to read. They serve different purposes.

# Read updates and removals

With Recall 1.2 or later, `recall export --changes` reads the latest indexed state in batches. One record can combine several edits.

## Read the first batch

For continuous updates, get a starting point with `recall export wait` first. That covers changes during the first read. For a single read, start here.

```sh
recall export --changes 0 --project all --limit 10
```

The value `0` starts at the beginning. This reads up to 10 changes across all projects. Each line contains one JSON record. Messages can contain private information. Read them in your own terminal.

## Handle each copy separately

The first record, `scope`, describes the selection. Each change includes a `copy_id`. The value `upsert` adds or replaces that copy. The value `retract` withdraws it. The value `delete` means it left the selection or the index.

For a retraction or removal, clear that copy’s contribution, including summaries you derived from it. Evaluate other copies separately. Leave the original files in the coding tool alone.

## Save the reading position

Wait for the command to succeed. Confirm that the final record is `cursor` and its `count` matches the number of changes. Save the results and the `cursor` value together. Replace `CURSOR` with that value. Keep the other options the same.

```sh
recall export --changes CURSOR --project all --limit 10
```

Repeat until `count` is `0`. You are caught up for now. If the last line is missing, keep the previous position and retry. See the [complete Python example](https://github.com/recall-org/Recall/blob/v1.2.0/examples/consume.py) for an app integration.
