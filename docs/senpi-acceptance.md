# Senpi acceptance

Verified with Senpi `2026.11.30-3` on macOS arm64 on 2026-11-30.
Install `@code-yeongyu/senpi` into a temporary prefix. Use an isolated `HOME`,
`XDG_CONFIG_HOME`, `XDG_DATA_HOME`, `XDG_CACHE_HOME`, and `XDG_STATE_HOME`.
Configure a custom provider in `$HOME/.senpi/agent/models.json`.
Set `baseUrl` to the provider endpoint, `api` to `openai-completions`, and
`apiKey` to `$VARIABLE_NAME`. Pass the credential through that variable.

From a disposable project, run `senpi --offline --no-extensions --no-skills
--no-prompt-templates --no-context-files --approve --provider <provider>
--model <model> -p <prompt>` on one line. Request a file read, a shell command,
and a file edit. Ask it to print `SENPI_RECALL_DONE`.
Inspect the edited file and the native JSONL. Obtain the ID from its session header.
Run `senpi --session <id> -p <prompt>` with the same provider options.
Ask it to recall the edited value without tools.

With the same isolated environment, run the candidate Recall binary:

```bash
recall sync --source senpi --project all
recall session list --source senpi --project all --format json
recall search SENPI_RECALL_DONE --source senpi --project all --format json
recall session show --source senpi --source-id <id> --include metadata,messages,usage,events --format json
recall session export --source senpi --source-id <id> --include metadata,messages,usage,events --reject-secrets
recall usage --source senpi --project all --json
recall session resume --source senpi --source-id <id> --print-command
```

Make sure that messages contain both prompts and assistant text. Tool payloads
stay in event attributes. Read and edit events retain file evidence.
Senpi routes shell execution through `eval` by default. Recall retains the outer
call/result and extracts each recorded nested bash command as a command event,
with its native call ID and status. If Senpi marks the captured arguments as
truncated, Recall retains the command with `unsupported` evidence status and no
file evidence. Otherwise, Recall extracts shell file evidence. Usage must match
recorded counts. Repeated sync must retain those totals.
Resume prints `senpi --session <id>`. Delete only the temporary installation,
project, and index after validation.

Recall selects `SENPI_CODING_AGENT_SESSION_DIR` first. Otherwise,
`SENPI_CODING_AGENT_DIR` selects the agent directory. Without that override,
Recall selects the nearest ancestor `.senpi/agent`, then `$HOME/.senpi/agent`.
Before using the agent directory's `sessions` folder, Recall reads `sessionDir`
from the nearest ancestor `.senpi` settings, then the selected agent settings.
`settings.jsonc` takes precedence over `settings.json`; comments and trailing
commas are accepted. Relative session paths resolve from the current directory;
`~` expands to `HOME`. For storage selected through native `--session-dir`, set
the same `SENPI_CODING_AGENT_SESSION_DIR` for Recall.
Generic `PI_*` variables remain outside Senpi discovery to avoid indexing Pi stores twice.

OmO is a branded distribution of the Senpi engine. Its flat-layout migration
copies `$HOME/.senpi/agent` into its own brand directory and leaves the original intact.
The two installations then retain separate state. Recall does not scan `.omo`
or `.omp` as Senpi. Existing `omp` discovery remains unchanged.
The Senpi fixture retains native header, model selection, hidden harness message,
prompts, tool calls, results, and observed usage. It omits diagnostics and replaces
project paths with `/tmp/senpi-project`. Interactive layout, OmO execution, and
other platforms remain unverified.
