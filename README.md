# Recall

<img align="right" src="docs/images/recall-logo.svg" alt="" width="72" height="72">

English · [简体中文](README.zh-CN.md)

Find the conversation behind a coding decision.

Recall searches the full text of AI coding sessions saved on your computer. Search Claude Code, Codex, and [other coding tools](#supported-coding-tools) together in one terminal.

[Install](#install) · [CLI](#search-from-the-cli) · [Agents](#connect-an-agent) · [Privacy](#where-your-conversations-go) · [Integrations](#build-with-recall)

> [!IMPORTANT]
> [Back up your index](#back-up-and-restore-the-index) before switching from Recall 1.1.0 to 1.2.
> Even `recall info` can upgrade it. Recall 1.1.0 cannot open the upgraded index.

Why did we turn off upload retries? In this example, a search for `retries` across projects finds a Claude Code chat about downloads and a Codex chat about uploads.

![With All projects selected, Recall shows two matches for “retries”. The Codex preview explains why a retry can duplicate an upload.](docs/images/recall-retries.webp)

> The first upload can finish after a timeout. A retry creates a second copy.

## Install

Install Recall with Homebrew.

```sh
brew install samzong/tap/recall
```

Or [download the latest stable release](https://github.com/recall-org/Recall/releases/latest) for macOS, Linux, or Windows.
For releases with `SHA256SUMS`, Linux binaries require glibc 2.28 or later on x86_64 and aarch64.
To confirm the source of one archive, use the GitHub CLI with its file name.
For example, run `gh attestation verify recall-linux-x86_64.tar.gz --repo recall-org/Recall`.
If you download all five archives and `SHA256SUMS` from one release, run `shasum -a 256 -c SHA256SUMS` in that directory.

Extract the archive and put the executable on your `PATH`.

## Find your first conversation

Run `recall` in your terminal. Recall indexes local sessions across projects in the background.
Local search works offline without a plugin or API key. [Team, connected agents, remote sync, and publishing](#where-your-conversations-go) can send data off your computer.

1. Type a word you remember. Try a distinctive filename or error message.
2. Inside a Git repository, Recall initially shows local results from that project. Press `Ctrl+F`, then `c`, then `Esc` to clear all filters and search across projects. Look for `P:[All projects]`.
3. Use `↑` or `↓` to preview a conversation. Press `Enter` to read the original messages.

If you see `No results`, wait for the first sync to finish. Clear the filters and try a word from a recent chat.
Run `recall info` to see session counts and the sync time range. If your tool shows zero sessions, press `Ctrl+P` in Recall to review enabled sources and the time range.

### Continue the work

To resume in the original tool, press `Ctrl+R` and review the command before you confirm.
You need the original tool and a [supported local session](#supported-coding-tools). An imported copy alone is not enough.

To switch tools, open the conversation with `Enter`. Press `h`, choose an installed tool, and review the handoff before confirming.
The tool starts a new session. It receives session details, the first 1,000 characters of your last request (or the entire request if shorter), and instructions to retrieve the original messages.

## Search from the CLI

Inside a Git repository, `recall sync` and `recall search` default to local sessions from that project.
To search across projects, use `--project all` on both commands. Replace `retries` with your own keyword.

```sh
recall sync --project all
recall search retries --messages --project all
```

Each match shows the session ID, message number, role, title, and excerpt.
To read the surrounding messages, replace `ID` with the session ID and `N` with the number after `#`.

```sh
recall session show --id ID --around-seq N
```

Confirm the source, project directory, and reason in the original conversation. Narrow local results with `--source codex` or `--time 7d`. [Team messages](#where-your-conversations-go) can fall outside these filters.

For scripts, add `--format json` to the search. Use `recall session list --project all --format json` to list conversations.

## Connect an agent

Recall provides a read-only Model Context Protocol (MCP) server. For example, Codex can quote a decision from a Claude Code session.
Only connect agents you trust. They can send retrieved messages to their model providers.

To connect Codex, make sure that `codex` and `recall` are on your `PATH`.
Refresh the index, then register Recall with Codex. Add `--dry-run` to the second command to preview registration.

```sh
recall sync --project all
recall mcp install --agent codex
```

Start a new Codex session and ask a question like this one.

> Use Recall to find our discussion of upload retries across projects. Quote the reason we disabled them and identify the session.

The MCP installer supports `claude`, `codex`, `cursor-agent`, `agy`, `grok`, `copilot`, `devin`, `hermes`, `opencode`, `gemini-cli`, `kimi`, `qwen`, `kiro`, `droid`, `qoder`, `pi`, `rx`, `amp`, `crush`, `codebuddy`, and `junie`.
To give your agent [instructions for using Recall](skills/recall/SKILL.md), run `recall skill install`. This optional step is separate from MCP registration.
On the first interactive launch, `recall` checks detected agents and asks before it installs missing Skill and MCP entries (default: `n`).

### Find the original evidence

MCP reads the existing index without refreshing it. Run `recall sync --project all` to include recent conversations.
By default, MCP searches all indexed projects. The `project` filter narrows local results without restricting the agent’s access. It does not filter [Team messages](#where-your-conversations-go).

For example, pass `{"query": "retries", "project": "acme/widget"}` to `search_messages`. Replace `acme/widget` with your repository’s `owner/repo` or an absolute directory path.

- Use `search_messages` to find a quote, then `get_session` with `session_id` and `around_seq` to read its context.
- Use `search_sessions` or `list_recent_sessions` to find work to continue.
- Use [`file_history`](skills/recall/SKILL.md#find-file-history) for recorded file operations. A mention in a chat alone cannot prove that a file changed.

## Supported coding tools

Recall can index, search, and export conversations from these 46 sources. Subsequent syncs update the index incrementally.
Resume starts the original tool. Recall cannot resume Qoder CLI subagent sessions or Antigravity sessions stored only in `~/.gemini/antigravity-acp/`.
Usage reports depend on the token counts each tool records.

| Available in Recall | Tools |
| --- | --- |
| Search, resume, and usage | Amp, Antigravity CLI, Claude Code, CodeBuddy, CodeWhale, Codex, Copilot CLI, Crush, Devin, Droid, Gemini CLI, GJC, Goose, Grok, Hermes Agent, JetBrains Junie, Kilo Code, Kimchi, Kimi Code, MiniMax Code, MiMo Code, Mistral Vibe, Muse Code, OMP, OpenClaude, OpenCode, Pi, Prime Agent, Qoder CLI, Qwen Code, rx-agent, Senpi, StepCode, TRAE CLI, ZCode |
| Search and usage, with resume for local CLI sessions only | Cline, Cursor. Editor sessions cannot resume through Recall. |
| Search and usage, no resume | Antigravity desktop, Cherry Studio (Claude Agent sessions only), Copilot Chat, DeepSeek Harness, Roo, Warp, Zed |
| Search and resume, no usage | Kiro, OpenHands |

<details>
<summary>Where Recall looks for sessions and which conversations it skips</summary>

- Antigravity desktop (`antigravity`) stores sessions under `~/.gemini/antigravity/brain/`. Antigravity CLI (`antigravity-cli`) uses `~/.gemini/antigravity-cli/` and `~/.gemini/antigravity-acp/`. Sessions without workspace paths can appear only in global searches.
- Cherry Studio (`cherry-studio`) stores Claude Agent sessions in `Data/Agents/.claude/projects` under its data directory. Recall skips plain chats and other runtimes. Set `CHERRY_STUDIO_DATA_DIR` for portable installations. The defaults are `~/Library/Application Support/CherryStudio` on macOS, `${XDG_CONFIG_HOME:-~/.config}/CherryStudio` on Linux, and `%APPDATA%\CherryStudio` on Windows.
- For CodeWhale, Recall reads `~/.codewhale/sessions` and legacy DeepSeek-TUI sessions in `~/.deepseek/sessions`. Recall prefers the CodeWhale copy of a duplicate session. An absolute `CODEWHALE_HOME` disables legacy discovery.
- For Cursor CLI chats, Recall reads `~/.cursor/chats` and `$XDG_CONFIG_HOME/cursor/chats` when `XDG_CONFIG_HOME` is set. Recall prefers the `XDG_CONFIG_HOME` copy of a duplicate session. `CURSOR_CONFIG_DIR` overrides both directories and reads `$CURSOR_CONFIG_DIR/chats`. A missing override directory produces an empty scan.
- Recall skips Grok `subagent` and `subagent_resume` sessions.
- Hermes Agent (`hermes-agent`) reads `state.db` from `$HERMES_HOME` (default `~/.hermes` on Unix or `%LOCALAPPDATA%\hermes` on Windows, with `HERMES_DATA_DIR_SUFFIX` appended) and each live named profile under `profiles/<name>/state.db`. Recall skips `source = 'tool'` sessions. Named-profile resume uses `hermes -p <name> --resume <id>`.
- Mistral Vibe uses `$VIBE_HOME/logs/session` (default `~/.vibe/logs/session`). Recall reads legacy directories and unified stores.
- For OpenClaude, Recall reads `~/.openclaude/projects` by default. `OPENCLAUDE_PROJECTS_DIR` takes precedence over `OPENCLAUDE_CONFIG_DIR`. A missing override directory produces an empty scan.
- rx-agent uses `$RX_HOME/sessions` (default `~/.rx/sessions`). Recall reads version 1 logs across compaction checkpoints.
- StepCode (`stepcode`) uses `STEP_CODING_AGENT_SESSION_DIR` when set. Otherwise, it checks top-level `sessionDir` in project `<config>/config.toml`, global `config.toml` beside the agent directory, and `$STEP_CODING_AGENT_DIR/sessions` (default `~/.stepcode/agent/sessions`, with `STEPCODE_CONFIG_DIR` replacing `.stepcode`).

</details>

## Track token usage

Run `recall usage` to open the dashboard or `recall usage --projects` to compare projects.
Recall reports recorded token counts. It does not estimate missing counts or dollar costs.

<details>
<summary>Time ranges, project totals, and differences between tools</summary>

- `--time today` starts at local midnight. `7d` and `30d` cover the last 168 and 720 hours.
- `--card --period` and `--json` rollups use local calendar boundaries.
- `recall usage --projects` and the Projects tab cover all indexed projects. To see only local sessions associated with one directory, run `recall usage --project <dir>`.
- Qoder CLI requires nonzero token counts. Recall separates fresh input, cache reads, and cache writes when input totals include cached tokens.
- Mistral Vibe records session totals without a breakdown by model or provider.
- Hermes Agent usage reads `session_model_usage` (main-loop and auxiliary tasks) and adds only positive residuals from `sessions`. Reasoning tokens are subtracted from `output_tokens` so totals match Hermes Agent without double counting.
- Grok reports usage in `updates.jsonl`. Recall reconciles interrupted turns with `unified.jsonl` and falls back to `_meta.totalTokens` when necessary. If all three records are missing, Recall omits usage for that turn.
- Copilot Chat reports usage only when VS Code records token counts in replayed chat requests.
- Cline uses separate token counts for VS Code tasks. For CLI sessions, Recall subtracts cache reads and writes from gross input.
- Roo usage comes from `api_req_started` events. Recall subtracts cache counts for OpenAI protocols or records from `2025-11-02T00:00:00Z` onward.
- Amp records usage in both `usageLedger.events` and assistant messages. Recall counts each turn once.

</details>

## Where your conversations go

Recall stores indexed conversations in a local SQLite database. Keep the database, exports, and previews private.
For local use only, leave Team, agent connections, remote sync, and publishing off. Before searching, run `recall ext list` to check whether `team` is installed.

- Connected agents can send retrieved messages to their model providers.
- With [Team](docs/extensions.md#team-queries-and-retraction) installed, the terminal interface can send search terms and a repository identifier to Team. CLI and MCP queries can also contact Team.
- For `recall search --messages` and MCP `search_messages`, Team results can fall outside the local project and source filters or the CLI time range.

### Move or share a conversation

- **Sync computers.** Your project selection for [remote sync](docs/remote-sync.md#commands) limits uploads only. Downloads can include other projects in the connected library.
- **Export a private copy.** In a private directory, use `recall export --project all > recall-export.jsonl` with a new filename. The file contains full messages by default. Use `recall import recall-export.jsonl --dry-run` to preview an import.
- **Hide a conversation.** `recall session forget --id ID` removes the indexed copy and keeps the original files. Use `recall session forget --list` to see exclusions and `recall session unforget --help` for ways to allow indexing again.
- **Share a conversation.** Choose an unused filename for your local preview. Run `recall session share --id ID --dry-run --output preview.html`. Review the file before publishing. After you configure Cloudflare Pages with `recall share init`, `recall session share --id ID` publishes a public page. Use `recall share list` to find published pages and `recall share unpublish <share-id>` to take one down.

## Build with Recall

In [Recall 1.2](https://github.com/recall-org/Recall/releases) or later, apps can track updates, retractions, and deletions.
Start with `recall export --changes 0 --project all`. Use the returned cursor for the next batch.
Do not pass these change records to `recall import`.

- [Import conversations into your app](docs/export.md). The Python example retries a batch without duplicating messages.
- [Install an extension](docs/extensions/distribution.md) or [write one](docs/extensions.md). Extensions use the CLI JSON and JSONL formats. Recall manages the database.
- [Add support for a coding tool](DEVELOPMENT.md) or [report a problem](https://github.com/recall-org/Recall/issues).

## Back up and restore the index

The first writable open in Recall 1.2 upgrades the index from schema 35 to 38.
Even `recall info` can start the upgrade. Recall does not create a backup for this upgrade.

1. Before you switch versions, pause all jobs that run Recall. Close the TUI, MCP servers and extension workers.
2. Open a terminal in the directory that contains `recall.db`. The commands below save the backup in this directory. Make sure it is private.
   The defaults are `~/Library/Application Support/recall` on macOS, `$XDG_DATA_HOME/recall` (usually `~/.local/share/recall`) on Linux and `%APPDATA%\recall` on Windows.
3. With the SQLite CLI, use an unused backup filename. Copying only `recall.db` can miss committed writes in `recall.db-wal`.

```sh
sqlite3 "file:recall.db?mode=rw" ".backup 'before-recall-1.2.db'"
sqlite3 "file:before-recall-1.2.db?mode=rw" "PRAGMA integrity_check; PRAGMA user_version;"
```

For a Recall 1.1.0 index, continue only if the commands succeed and print `ok` and `35`.
The backup contains session data. If you move it, use its new path in the restore command.

To return to 1.1.0, stop Recall and its jobs again. Locate the backup before moving any files.
Move `recall.db` and any `recall.db-wal` and `recall.db-shm` files together to a separate private directory.
Keep them for recovery. Restore the backup from the original directory. For a 1.1.0 backup, continue only if the checks print both `ok` and `35`.

```sh
sqlite3 recall.db ".restore 'before-recall-1.2.db'"
sqlite3 "file:recall.db?mode=rw" "PRAGMA integrity_check; PRAGMA user_version;"
```

Install the previous binary before you run Recall again. Run `recall --version` and `recall info` before you resume jobs.
The restored index lacks all later changes. Sync can recover sessions from available source files.
It cannot recover later index-only changes such as forgotten session markers.
Review exclusions before you sync. Reconcile [change consumers](docs/export.md#recover-and-change-indexes) from `0` when you use them again.

## Acknowledgements

- Thanks to [tokscale](https://github.com/junhoyeo/tokscale) for the usage dashboard reference and token accounting behavior.
- Thanks to [Ratatui](https://github.com/ratatui/ratatui) and [Crossterm](https://github.com/crossterm-rs/crossterm) for the terminal UI foundation.
- Thanks to SQLite FTS5 for keeping local full-text search embedded.
- Thanks to [kitup](https://github.com/samzong/kitup) for the bundled agent skill installer.
- Thanks to [LINUX DO](https://linux.do/) for the open-source sharing community.

## License

This project is licensed under the [MIT](LICENSE) License.
