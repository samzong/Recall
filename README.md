# Recall

<img align="right" src="docs/images/recall-logo.svg" alt="" width="72" height="72">

Find the conversation behind a coding decision.

Recall searches the full text of AI coding sessions saved on your computer. Search Claude Code, Codex, and [other coding tools](#supported-coding-tools) together in one terminal.

[Install](#install) · [CLI](#search-from-the-cli) · [Agents](#connect-an-agent) · [Integrations](#build-with-recall)

> [!IMPORTANT]
> [Back up your index](#back-up-and-restore-the-index) before switching from Recall 1.1.0 to 1.2.
> Even `recall info` can upgrade it. Recall 1.1.0 cannot open the upgraded index.

You remember discussing `retries`, but where? Here are two example matches.

| Conversation | Matching message |
| --- | --- |
| Claude Code · Downloads | Keep retries for thumbnail downloads. |
| Codex · Uploads | Why did we turn off retries for uploads? |

Open the Codex conversation to see why.

> The first upload can finish after a timeout. A retry creates a second copy.

## Install

Install Recall with Homebrew.

```sh
brew install samzong/tap/recall
```

Or [download the latest stable release](https://github.com/samzong/Recall/releases/latest) for macOS, Linux, or Windows.
Extract the archive and put the executable on your `PATH`.

## Find your first conversation

Run `recall` in your terminal. It indexes conversations that supported tools saved on this computer.
Local search works offline without a plugin or API key. [Connected agents, Team, remote sync, and sharing](#where-your-conversations-go) can send data off your computer.

1. Type a word you remember from a conversation. Try a distinctive filename or error message.
2. Inside a Git repository, Recall starts with that project. To search all projects, press `Ctrl+F`, then `c`, then `Esc`. This clears all filters. Look for `P:[All projects]`.
3. Use `↑` or `↓` to select a conversation. Press `Enter` to read the original messages.

If you see `No results`, wait for the first sync to finish. Clear the filters and try a word from a recent chat.
Run `recall info` to see session counts and the sync time range. If your tool shows zero sessions, press `Ctrl+P` in Recall to review enabled sources and the time range.

To continue in the original tool, press `Ctrl+R` and review the command before you confirm.
You need the original tool and a [supported local session](#supported-coding-tools). For Cursor and Cline, only local CLI sessions can resume. An imported copy alone is not enough.

## Search from the CLI

Use `recall sync` to refresh the local index and `recall search` for full-text search.
Inside a Git repository, both commands work on local sessions from that project by default.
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

Recall provides a read-only Model Context Protocol (MCP) server for searches across indexed projects.
For example, Codex can quote a decision from a Claude Code session. Only connect agents you trust. They can send retrieved messages to their model providers.

To connect Codex, make sure that `codex` and `recall` are on your `PATH`.
Refresh the index, then register Recall with Codex.

```sh
recall sync --project all
recall mcp install --agent codex
```

Start a new Codex session and ask a question like this one.

> Use Recall to find our discussion of upload retries across projects. Quote the reason we disabled them and identify the session.

The MCP installer supports `claude`, `codex`, `cursor-agent`, `agy`, and `grok`. Add `--dry-run` to preview registration.
To give your agent [instructions for using Recall](skills/recall/SKILL.md), run `recall skill install`. This optional step is separate from MCP registration.

MCP reads the existing index without refreshing it. Run `recall sync --project all` to include recent conversations.
By default, MCP searches all indexed projects. The `project` filter narrows local results without restricting the agent’s access. It does not filter [Team messages](#where-your-conversations-go).
For example, pass `{"query": "retries", "project": "acme/widget"}` to `search_messages`. Replace `acme/widget` with your repository or an absolute directory path.

- Use `search_messages` to find a quote, then `get_session` with `session_id` and `around_seq` to read its context.
- Use `search_sessions` or `list_recent_sessions` to find work to continue.
- Use [`file_history`](skills/recall/SKILL.md#find-file-history) for recorded file operations. A mention in a chat alone cannot prove that a file changed.

## Supported coding tools

Recall can index, search, and export conversations from these 44 sources. Subsequent syncs update the index incrementally.
Resume starts the original tool. Recall cannot resume Qoder CLI subagent sessions or Antigravity sessions stored only in `~/.gemini/antigravity-acp/`.
Usage reports depend on the token counts each tool records.

| Available in Recall | Tools |
| --- | --- |
| Search, resume, and usage | Amp, Antigravity CLI, Claude Code, CodeBuddy, CodeWhale, Codex, Copilot CLI, Crush, Devin, Droid, Gemini CLI, GJC, Goose, Grok, JetBrains Junie, Kilo Code, Kimchi, Kimi Code, MiniMax Code, MiMo Code, Mistral Vibe, Muse Code, OMP, OpenClaude, OpenCode, Pi, Prime Agent, Qoder CLI, Qwen Code, rx-agent, Senpi, TRAE CLI, ZCode |
| Search and usage, with resume for local CLI sessions only | Cline, Cursor. Editor sessions cannot resume through Recall. |
| Search and usage, no resume | Antigravity desktop, Cherry Studio (Claude Agent sessions only), Copilot Chat, DeepSeek Harness, Roo, Warp, Zed |
| Search and resume, no usage | Kiro, OpenHands |

<details>
<summary>Where Recall looks for sessions and which conversations it skips</summary>

- Antigravity desktop (`antigravity`) stores sessions under `~/.gemini/antigravity/brain/`. Antigravity CLI (`antigravity-cli`) uses `~/.gemini/antigravity-cli/` and `~/.gemini/antigravity-acp/`. Sessions without workspace paths can appear only in global searches.
- Cherry Studio (`cherry-studio`) stores Claude Agent sessions in `Data/Agents/.claude/projects` under its data directory. Recall skips plain chats and other runtimes. Set `CHERRY_STUDIO_DATA_DIR` for portable installations. The defaults are `~/Library/Application Support/CherryStudio` on macOS, `${XDG_CONFIG_HOME:-~/.config}/CherryStudio` on Linux, and `%APPDATA%\CherryStudio` on Windows.
- For CodeWhale, Recall reads `~/.codewhale/sessions` and legacy DeepSeek-TUI sessions in `~/.deepseek/sessions`. Recall prefers the CodeWhale copy of a duplicate session. An absolute `CODEWHALE_HOME` disables legacy discovery.
- Recall skips Grok `subagent` and `subagent_resume` sessions.
- Mistral Vibe uses `$VIBE_HOME/logs/session` (default `~/.vibe/logs/session`). Recall reads legacy directories and unified stores.
- For OpenClaude, Recall reads `~/.openclaude/projects` by default. `OPENCLAUDE_PROJECTS_DIR` takes precedence over `OPENCLAUDE_CONFIG_DIR`. A missing override directory produces an empty scan.
- rx-agent uses `$RX_HOME/sessions` (default `~/.rx/sessions`). Recall reads version 1 logs across compaction checkpoints.

</details>

## Track token usage

Run `recall usage` to open the dashboard or `recall usage --projects` to compare projects.
Recall reports recorded token counts. It does not estimate missing counts or dollar costs.

<details>
<summary>Time ranges, project totals, and differences between tools</summary>

- `--time today` starts at local midnight. `7d` and `30d` cover the last 168 and 720 hours.
- `--card --period` and `--json` rollups use local calendar boundaries.
- `recall usage --projects` and the Projects tab cover all indexed projects. Use `--project <dir>` to limit usage to local sessions associated with that directory.
- Qoder CLI requires nonzero token counts. Recall separates fresh input, cache reads, and cache writes when input totals include cached tokens.
- Mistral Vibe records session totals without a breakdown by model or provider.
- Grok reports usage in `updates.jsonl`. Recall reconciles interrupted turns with `unified.jsonl` and falls back to `_meta.totalTokens` when necessary. If all three records are missing, Recall omits usage for that turn.
- Copilot Chat reports usage only when VS Code records token counts in replayed chat requests.
- Cline uses separate token counts for VS Code tasks. For CLI sessions, Recall subtracts cache reads and writes from gross input.
- Roo usage comes from `api_req_started` events. Recall subtracts cache counts for OpenAI protocols or records from `2025-11-02T00:00:00Z` onward.
- Amp records usage in both `usageLedger.events` and assistant messages. Recall counts each turn once.

</details>

## Where your conversations go

Recall stores indexed conversations in a local SQLite database. Keep the database, exports, and previews private.
Connected agents can send retrieved messages to their model providers.
To keep conversations on this computer, use local search without Team, connected agents, remote sync, or publishing.

If you install [Team](docs/extensions.md#team-queries-and-retraction), CLI and MCP queries can also contact Team. For `recall search --messages` and MCP `search_messages`, Team results can fall outside the local project and source filters or the CLI time range.

- **Move between computers.** Your project selection for [remote sync](docs/remote-sync.md#commands) limits uploads only. Downloads can include other projects in the connected library.
- **Export a private copy.** In a private directory, use `recall export --project all > recall-export.jsonl` with a new filename. Use `recall import recall-export.jsonl --dry-run` to preview an import.
- **Hide a conversation.** `recall session forget --id ID` removes the indexed copy and keeps the original files. Use `recall session forget --list` to see exclusions and `recall session unforget --help` for ways to allow indexing again.
- **Share a conversation.** `recall session share` publishes a public page. For a local preview, choose a new file and use `recall session share --id ID --dry-run --output preview.html`. Review the file before you publish. Use `recall share list` to find published pages and `recall share unpublish <share-id>` to take one down.

## Build with Recall

- [Import conversations into your app](docs/export.md). Use `recall export --changes` in [Recall 1.2](https://github.com/samzong/Recall/releases) or later to track updates, retractions, and deletions. The Python example retries a batch without duplicating messages.
- [Install an extension](docs/extensions/distribution.md) or [write one](docs/extensions.md). Extensions use the CLI JSON and JSONL formats. Recall manages the database.
- [Add support for a coding tool](DEVELOPMENT.md) or [report a problem](https://github.com/samzong/Recall/issues).

## Back up and restore the index

The first writable open in Recall 1.2 upgrades the index from schema 35 to 38.
Even `recall info` can start the upgrade. Recall does not create a backup for this upgrade.

1. Before you switch versions, pause all jobs that run Recall. Close the TUI, MCP servers and extension workers.
2. Open a terminal in the directory that contains `recall.db`. Use a private directory for the backup.
   The defaults are `~/Library/Application Support/recall` on macOS, `$XDG_DATA_HOME/recall` (usually `~/.local/share/recall`) on Linux and `%APPDATA%\recall` on Windows.
3. With the SQLite CLI, use an unused backup filename. Copying only `recall.db` can miss committed writes in `recall.db-wal`.

```sh
sqlite3 "file:recall.db?mode=rw" ".backup 'before-recall-1.2.db'"
sqlite3 "file:before-recall-1.2.db?mode=rw" "PRAGMA integrity_check; PRAGMA user_version;"
```

For a Recall 1.1.0 index, continue only if the commands succeed and print `ok` and `35`.
Keep the backup private. It contains session data.

To return to 1.1.0, stop Recall and its jobs again.
Move `recall.db` and any `recall.db-wal` and `recall.db-shm` files together to a separate private directory.
Keep them for recovery. From the original directory, restore the backup and make sure that it passes the same checks.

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
