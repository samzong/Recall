# Find your first conversation

Use a filename or an error message to find a conversation your coding tool saved on this computer.

## Install Recall

To install Recall with Homebrew, run this command in your terminal.

```sh
brew install samzong/tap/recall
```

You can also [download the stable release](https://github.com/recall-org/Recall/releases/latest) from GitHub for macOS, Linux, or Windows. Extract the archive. Put the executable in a directory on your `PATH`.

Before you switch from 1.1.0 to 1.2, [back up your index](https://github.com/recall-org/Recall#back-up-and-restore-the-index). Even `recall info` can upgrade it. Version 1.1.0 cannot open the upgraded index.

## Search and open a conversation

Open a terminal in your project directory. Run this command to start Recall. It indexes local sessions in the background.

```sh
recall
```

Local search works offline. If you installed the Recall Team client separately, the terminal interface can send search terms and a repository identifier to Team.

Type a filename or a distinctive word from the error message. Press ↑ or ↓ to preview a match. Press Enter to read the original messages.

## No results?

Wait for the first sync to finish. Inside a Git repository, Recall initially shows only local results from that project.

To search across projects, press Ctrl+F, then `c`, then Esc to clear all filters. Look for `P:[All projects]`. Try a word from a recent conversation.

If you still see no results, run `recall info` in another terminal. Check the session counts and the sync time range. If your tool shows zero sessions, press Ctrl+P in Recall. Check that the tool is active and the sync time range includes the conversation.

# Search the original messages

Use `recall search` with a filename or part of an error message. See the matching words and the conversation they came from. To browse with the keyboard, open `recall`.

## Choose where to search

Open a terminal in your project folder. Run this command to update the local index. The index helps Recall find messages that coding tools saved on this computer.

```sh
recall sync
```

Inside a Git repository, sync and search default to that project. Elsewhere, they cover all projects. With the Team client installed, searches can send terms and repository IDs to Team. Team messages can fall outside local filters. For local results only, use `recall session list --local-only`.

## Find the matching line

Replace `batch` with a word you remember. Keep the double quotes around phrases with spaces.

```sh
recall search "batch" --messages
```

Each local match starts with a session ID. The number after `#` locates the message. To read the surrounding messages, follow the steps for `recall session list`.

## Forgot which project it was?

Update the index for all projects, then search. The first scan can take time.

```sh
recall sync --project all
```

```sh
recall search "batch" --project all --messages
```

If nothing matches, run `recall info`. Under `Indexed Sources`, find the original tool. Look at the session count and date range.

# Find a session ID

`recall session list` lists conversations. Recall gives each conversation a unique identifier called a session ID. Confirm the messages before you resume, share or retract a conversation.

## List recent conversations

Run this command in your terminal. It lists the 10 most recent sessions across all projects in the local index without contacting Team. For your first sync, start with `recall search`.

```sh
recall session list --local-only --project all --limit 10
```

Remember a word from the conversation? Replace `batch` with that word.

```sh
recall session list --local-only --project all --query "batch"
```

## Copy the first column

Find the row with the right title and source. Copy the entire `id` from the first column, including the hyphens. The original tool assigns `source_id`. Do not use that value for `--id`.

## Read the messages

In this guide, `ID` stands for the value you just copied. Replace those two letters before you run the command.

```sh
recall session show --local-only --id ID
```

Confirm the date, source and messages. Use `recall session resume` to continue or `recall session share` to preview a page locally.

# Resume a conversation

`recall session resume` opens the conversation in its original coding tool. You need that tool on this computer and an original session that it can still open.

## Choose a conversation

Use `recall session list` to read the messages. Copy the first column, `id`. Replace `ID` in both commands below with that value.

## Preview the launch command

```sh
recall session resume --id ID --print-command
```

This prints the command without opening the tool. For Codex, expect `codex resume` and the original session ID. Imported copies are read-only for this purpose. Some tools and desktop sessions have no resume option.

## Open the original tool

```sh
recall session resume --id ID
```

Read the last few messages before continuing. If the original file is gone, use `recall session list` to read the indexed copy.

# Switch assistants

`recall session handoff` starts a new session with another assistant and tells it how to look up the original. To continue in the original tool, use `recall session resume`.

## Preview the handoff

This example assumes you can already launch Codex from the terminal. Use `recall session list` and replace `ID` below with the value in the first column.

```sh
recall session handoff --id ID --to codex --print-prompt
```

Review the title, directory, excerpt from your last request and instructions for fetching the transcript. Continue only if the new assistant may read the conversation.

## Start the new session

```sh
recall session handoff --id ID --to codex
```

Ask Codex to describe the open question before getting to work. If Recall can’t find the session, check that you used the Recall `id` instead of the original tool’s `source_id`.

# Read usage reports

`recall usage` summarizes the usage that coding tools record. Models count text in units called tokens. A message count alone cannot tell you what you spent.

## Which skills came up?

Run this in a terminal. Press `m` to cycle to Skills and `t` to change the time range.

```sh
recall usage
```

`CALLS` counts each skill once per session, even when it appears several times. Check `LAST` for the most recent use. `VIA` distinguishes direct calls from reads of the instruction file. `DORMANT` means Recall found no recorded use in this period. Gaps in the history can hide real uses. Press Esc to exit.

## Compare projects

Run this in your terminal. The `--json` option returns named fields for a script to read. The `--no-sync` option reads the existing index. For fresh data, run `recall sync --project all` first.

```sh
recall usage --json --projects --no-sync
```

In `projects`, find the `project` you want. Read `total_tokens` under `tokens`. If the list is empty, confirm that you synced and that the coding tool recorded usage.

## Read one calendar year

Replace `2026` with a year in local time. Run year and project reports separately.

```sh
recall usage --json --year 2026 --no-sync
```

The `summary` field gives yearly totals. The `daily` and `monthly` fields group results by day and month. Usage does not tell you how many hours you spent coding.

# Find sessions that touched a file

`file_history` is a tool your assistant calls through MCP, a way for assistants to query Recall. Use a terminal for setup and ask the question in your assistant.

## Give the assistant access

This example assumes you have the Codex CLI. Preview the registration command first.

```sh
recall mcp install --agent codex --dry-run
```

Only register if Codex may query the local index. Skip this step if it already has access.

```sh
recall mcp install --agent codex
```

## Update the index

MCP queries read the existing index. Sync all projects to include edits made from other directories. If you use Team, a lookup may send the file path and repository ID to the service.

```sh
recall sync --project all
```

## Specify the repository and path

Reopen Codex. Replace the repository and path in this request. Set `target_project` to the repository containing the file and `path` to the path from its root.

> Use Recall’s file_history with target_project set to recall-org/Recall and path set to src/main.rs. Separate reads from writes. Show me the sessions and what I asked for in each.

Check the returned file path and operation. A mention in chat or a shell command that might change the file can’t prove a successful write. If the results are empty, check whether the original tool recorded file operations.

# Sync two computers

`recall remote sync` uploads and downloads conversations through storage you configure. Anyone with access to that storage may be able to read them. Use private storage. You can search locally without setting this up.

## Prepare storage

For Cloudflare R2, you need a private bucket, a folder reserved for Recall, the R2 S3 endpoint and a local credential profile on each computer with read and write access to that bucket. Follow the [R2 setup instructions](https://github.com/recall-org/recall-r2#connect). Storage charges may apply.

## Connect each computer

Check the source and platform support with `recall ext`. If you trust the R2 extension, install it on each computer that needs it.

```sh
recall ext install r2
```

```sh
recall remote connect
```

Choose the same bucket and folder on both computers. Enter the local profile name on each computer. Give the computers different names and choose which projects each may upload. Connecting saves settings only.

```sh
recall remote status
```

Review the saved destination and project scope before transferring anything.

## Sync the first computer, then the second

```sh
recall remote sync
```

Each run can upload and download. The saved scope applies even if you switch directories. On the second computer, check `recall session list`. You can read the copies there. Sync leaves the original tool’s runtime state behind.

# Share a conversation

`recall session share` can generate a private preview on your computer. Once you publish the page, anyone with the link can read it. Keep internal discussions local.

## Preview on this computer

Use `recall session list` to find the session. Replace `ID` with the first column. In a private folder, choose a filename that does not exist yet.

```sh
recall session share --id ID --dry-run --output preview.html
```

After `Dry run OK`, open `preview.html` in that folder. Review messages, file paths and tool output. Nothing is public yet. Stop here if the page contains private information.

## Publish only when ready

You need a Cloudflare account and Wrangler, the Cloudflare command-line tool. Install Wrangler and sign in. Before your first publication, run `recall share init` to configure a Cloudflare Pages project. This step can create a cloud project.

Once you approve the contents for public access, substitute the same ID and run this command. It returns the public URL on success.

```sh
recall session share --id ID
```

## Take down the public page

Run `recall share list` to find the published URL. Replace `URL` with that address. Review the prompt before you confirm.

```sh
recall share unpublish URL
```

Taking down the page cannot remove copies that others saved. For a Team conversation, use `recall session retract`.

# Retract a Team session

If you shared a conversation with teammates through Recall Team, `recall session retract` stops future uploads of this copy. It also asks Team to delete shared copies. You can still read your local conversation.

## Identify the conversation

If you sent a public link, follow the removal steps under `recall session share`. A Team retraction leaves the public page online.

On the computer that shared the session, use `recall session list` to read the original messages. Replace `ID` below with the first column, `id`.

## Request retraction

When you want to stop sharing, run this command. The `--format json` option shows separate fields for your computer and the team service.

```sh
recall session retract --id ID --format json
```

First read `local_only`. A value of `true` means this computer stopped uploading this copy to Team. This step works offline.

## Did Team delete the copies?

Read `team_outcome`. Only `deleted` confirms that Team deleted the copies it tracks. It cannot recall text someone saved elsewhere.

For `pending` or `action_required`, run `recall team status` with the Team client installed. Reconnect and sign in to the original account. Run `recall team sync` to retry pending requests. This also syncs configured projects.

For example, `local_only` can be `true` while `team_outcome` is `unconfirmed`. Local uploads stopped, but Team has not confirmed deletion. Look at `team_status`. For example, `not_installed` means the Team client is missing.

If `team_outcome` is `anonymized`, a team maintainer still needs to act.
