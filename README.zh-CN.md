# Recall

<img align="right" src="docs/images/recall-logo.svg" alt="" width="72" height="72">

[English](README.md) · 简体中文

找回那次讨论，弄清当时为什么这么改。

Recall 能在终端里全文搜索保存在这台电脑上的 AI 编程会话。一次搜索，就能找到你在 Claude Code、Codex 和[其他编程工具](#支持的编程工具)里聊过的内容。

[安装](#安装) · [命令行](#在命令行搜索) · [接入 Agent](#接入-agent) · [隐私](#会话数据会去哪里) · [集成](#集成-recall)

> [!IMPORTANT]
> 从 Recall 1.1.0 切换到 1.2 前，请先[备份索引](#备份与恢复索引)。
> 即使只运行 `recall info`，也可能触发索引升级。升级后的索引无法用 1.1.0 打开。

为什么当时关掉了上传重试？在这个例子里，跨项目搜索 `retries` 找到两段对话。Claude Code 里聊的是下载，Codex 里才有上传的讨论。

![选中 All projects 后，Recall 列出两段包含 retries 的对话。右侧的 Codex 预览解释了重试为什么会导致重复上传。](docs/images/recall-retries.webp)

> 第一次上传超时后仍可能成功。这时再试一次，就会多出一份副本。

## 安装

用 Homebrew 安装。

```sh
brew install samzong/tap/recall
```

也可以[下载最新稳定版](https://github.com/recall-org/Recall/releases/latest)，支持 macOS、Linux 和 Windows。
解压后，把可执行文件放进 `PATH` 包含的目录。

## 找到第一段对话

在终端运行 `recall`。Recall 会在后台为各个项目的本地会话建立索引。
本地搜索可以离线使用，无需插件或 API 密钥。使用 [Team、接入的 Agent、远程同步或公开分享](#会话数据会去哪里)时，数据可能会发到这台电脑以外。

1. 输入还记得的关键词。文件名或报错里有辨识度的词通常很好用。
2. 在 Git 仓库里启动时，本地搜索默认限定在当前项目。依次按 `Ctrl+F`、`c`、`Esc` 清空所有筛选条件。看到 `P:[All projects]` 就可以跨项目搜索了。
3. 按 `↑` 或 `↓` 预览对话，按 `Enter` 阅读原文。

如果显示 `No results`，等首次同步完成，再清空筛选条件，试试最近聊过的词。
运行 `recall info` 查看会话数和同步时间范围。如果某个工具的会话数为零，在 Recall 里按 `Ctrl+P`，检查是否启用了该来源，以及时间范围是否合适。

### 接着上次的工作

要在原工具里续聊，按 `Ctrl+R`，核对命令后再确认。
你需要安装原工具，本机也要保留[支持续聊的原始会话](#支持的编程工具)。只有导入的副本无法续聊。

要换个工具继续，按 `Enter` 打开对话，再按 `h` 选择已安装的目标工具。核对后再确认交接。
目标工具会新建会话，接收原会话信息、你的最后一条请求（只取前 1,000 个字符）和调取原文的方法。

## 在命令行搜索

在 Git 仓库里，`recall sync` 和 `recall search` 默认将本地会话的同步和搜索范围限定在当前项目。
要跨项目搜索，两个命令都加上 `--project all`。把 `retries` 换成你记得的词。

```sh
recall sync --project all
recall search retries --messages --project all
```

每条结果都会列出会话 ID、消息序号、发言角色、标题和命中片段。
把下面的 `ID` 换成会话 ID，`N` 换成 `#` 后面的数字，就能读到这条消息的上下文。

```sh
recall session show --id ID --around-seq N
```

回到原对话核对来源、项目目录和当时的理由。加上 `--source codex` 或 `--time 7d` 可以缩小本地搜索范围。[Team 消息](#会话数据会去哪里)可能超出这些筛选条件。

在脚本中使用时，给搜索命令加上 `--format json`。要列出所有项目的会话，用 `recall session list --project all --format json`。

## 接入 Agent

Recall 提供只读的模型上下文协议（MCP）服务。比如，Codex 可以引用你在 Claude Code 里做决定时的原话。
只连接你信任的 Agent。Agent 可能会把读到的消息发送给模型提供商。

以 Codex 为例，先确认在 `PATH` 中能找到 `codex` 和 `recall`。
先更新索引，再向 Codex 注册 Recall。如果想先预览注册命令，给第二条命令加上 `--dry-run`。

```sh
recall sync --project all
recall mcp install --agent codex
```

新开一个 Codex 会话，试着这样问。

> 用 Recall 在所有项目里找一下我们关于上传重试的讨论。引用当时决定关掉重试的原话，并注明是哪段会话。

MCP 安装命令支持 `claude`、`codex`、`cursor-agent`、`agy`、`grok`、`copilot`、`devin`、`hermes`、`opencode`、`gemini-cli`、`kimi`、`qwen`、`kiro`、`droid`、`qoder`、`pi`、`rx`、`amp`、`crush`、`codebuddy` 和 `junie`。
还可以运行 `recall skill install`，给 Agent 安装 [Recall 使用说明](skills/recall/SKILL.md)。这一步可选，单独安装 Skill 不会注册 MCP 服务。
首次交互式启动 `recall` 时，会自动检测本地 Agent 中缺失的 Skill 和 MCP 配置，并先询问确认后再安装（默认 `n`）。

### 核对原始记录

MCP 只读已有索引，不会自动刷新。要查最近的会话，先运行 `recall sync --project all`。
MCP 默认搜索已索引的所有项目。`project` 只缩小本地查询范围，不能限制 Agent 对其他项目的访问权限，也不会过滤 [Team 消息](#会话数据会去哪里)。

例如，调用 `search_messages` 时传入 `{"query": "retries", "project": "acme/widget"}`。把 `acme/widget` 换成 `owner/repo` 格式的仓库标识或目录的绝对路径。

- 找原话时，先用 `search_messages` 搜索，再把 `session_id` 和 `around_seq` 传给 `get_session` 读取上下文。
- 想接着之前的工作，用 `search_sessions` 或 `list_recent_sessions` 找到会话。
- 查文件操作记录，用 [`file_history`](skills/recall/SKILL.md#find-file-history)。对话里提到过文件，不能证明有人改过它。

## 支持的编程工具

Recall 可以索引、搜索和导出以下 46 个来源的会话。后续同步会增量更新索引。
续聊会启动原工具。Qoder CLI 的子 Agent 会话以及仅保存在 `~/.gemini/antigravity-acp/` 的 Antigravity 会话无法续聊。
能否统计用量取决于原工具是否记录了 Token 数。

| 可用功能 | 工具 |
| --- | --- |
| 搜索、续聊、用量统计 | Amp, Antigravity CLI, Claude Code, CodeBuddy, CodeWhale, Codex, Copilot CLI, Crush, Devin, Droid, Gemini CLI, GJC, Goose, Grok, Hermes Agent, JetBrains Junie, Kilo Code, Kimchi, Kimi Code, MiniMax Code, MiMo Code, Mistral Vibe, Muse Code, OMP, OpenClaude, OpenCode, Pi, Prime Agent, Qoder CLI, Qwen Code, rx-agent, Senpi, StepCode, TRAE CLI, ZCode |
| 搜索、用量统计，仅本机 CLI 会话可续聊 | Cline、Cursor。编辑器里的会话不能通过 Recall 续聊。 |
| 搜索、用量统计，不支持续聊 | Antigravity 桌面版、Cherry Studio（仅 Claude Agent 会话）、Copilot Chat、DeepSeek Harness、Roo、Warp、Zed |
| 搜索、续聊，无用量统计 | Kiro、OpenHands |

<details>
<summary>Recall 去哪里找会话，哪些会话会跳过</summary>

- Antigravity 桌面版（`antigravity`）的会话目录是 `~/.gemini/antigravity/brain/`。Antigravity CLI（`antigravity-cli`）使用 `~/.gemini/antigravity-cli/` 和 `~/.gemini/antigravity-acp/`。没有工作区路径的会话只能在全局搜索中找到。
- Cherry Studio（`cherry-studio`）把 Claude Agent 会话保存在数据目录下的 `Data/Agents/.claude/projects`。Recall 跳过普通聊天和其他运行时的会话。便携安装可设置 `CHERRY_STUDIO_DATA_DIR`。默认数据目录在 macOS 上是 `~/Library/Application Support/CherryStudio`，Linux 上是 `${XDG_CONFIG_HOME:-~/.config}/CherryStudio`，Windows 上是 `%APPDATA%\CherryStudio`。
- CodeWhale 的会话来自 `~/.codewhale/sessions` 和旧版 DeepSeek-TUI 的 `~/.deepseek/sessions`。有重复时优先用 CodeWhale 的副本。将 `CODEWHALE_HOME` 设为绝对路径后，Recall 不再查找旧目录。
- Cursor CLI 对话默认读取 `~/.cursor/chats`，设置 `XDG_CONFIG_HOME` 时也会读取 `$XDG_CONFIG_HOME/cursor/chats`；同一会话在两处重复时优先用 `XDG_CONFIG_HOME` 里的副本。设置 `CURSOR_CONFIG_DIR` 时只读取 `$CURSOR_CONFIG_DIR/chats`，目录不存在则产出空扫描结果。
- Recall 跳过 Grok 的 `subagent` 和 `subagent_resume` 会话。
- Hermes Agent（`hermes-agent`）从 `$HERMES_HOME`（Unix 默认 `~/.hermes`，Windows 默认 `%LOCALAPPDATA%\hermes`，并拼接 `HERMES_DATA_DIR_SUFFIX`）下的 `state.db` 以及 `profiles/<name>/state.db` 中每个未删除的命名 profile 读取会话。Recall 跳过 `source = 'tool'` 会话。命名 profile 续聊使用 `hermes -p <name> --resume <id>`。
- Mistral Vibe 使用 `$VIBE_HOME/logs/session`，默认是 `~/.vibe/logs/session`。Recall 同时读取旧版目录和统一存储。
- OpenClaude 默认使用 `~/.openclaude/projects`。`OPENCLAUDE_PROJECTS_DIR` 优先于 `OPENCLAUDE_CONFIG_DIR`。如果指定的目录不存在，扫描结果为空。
- rx-agent 使用 `$RX_HOME/sessions`，默认是 `~/.rx/sessions`。Recall 可以跨上下文压缩检查点读取第 1 版日志。
- StepCode（`stepcode`）优先使用 `STEP_CODING_AGENT_SESSION_DIR`。未设置时，会同时扫描项目 `<配置目录>/config.toml` 顶层 `sessionDir`、agent 目录旁的全局 `config.toml` 顶层 `sessionDir`，以及 `$STEP_CODING_AGENT_DIR/sessions`（默认 `~/.stepcode/agent/sessions`，可用 `STEPCODE_CONFIG_DIR` 覆盖 `.stepcode`）。

</details>

## 查看 Token 用量

运行 `recall usage` 打开用量面板，或用 `recall usage --projects` 比较不同项目。
Recall 只统计工具记录的 Token 数，不估算缺失的用量或美元费用。

<details>
<summary>时间范围、项目总量和不同工具的统计口径</summary>

- `--time today` 从本地时间零点算起。`7d` 和 `30d` 分别覆盖最近 168 小时和 720 小时。
- `--card --period` 和 `--json` 按本地日历周期汇总。
- `recall usage --projects` 和 Projects 标签页覆盖已索引的所有项目。要单独查看与某个目录关联的本地会话，运行 `recall usage --project <dir>`。
- Qoder CLI 需要有非零的 Token 记录。如果输入总量包含缓存用量，Recall 会将新输入、缓存读取和缓存写入分开统计。
- Mistral Vibe 只记录会话总量，没有按模型或提供商拆分的数据。
- Hermes Agent 用量读取 `session_model_usage`（主循环与辅助任务），仅补充 `sessions` 表中超出主循环记录的正差额；同时从 `output_tokens` 中扣除 `reasoning_tokens`，避免重复计数。
- Grok 在 `updates.jsonl` 中记录用量。遇到中断的轮次，Recall 会结合 `unified.jsonl` 核对，必要时再读取 `_meta.totalTokens`。三处都没有记录时，跳过该轮用量。
- Copilot Chat 只有在 VS Code 的请求回放记录中包含 Token 数时才有用量数据。
- Cline 单独统计 VS Code 任务。对于 CLI 会话，Recall 从总输入量中扣除缓存读写量。
- Roo 的用量来自 `api_req_started`。对于使用 OpenAI 协议的请求或 `2025-11-02T00:00:00Z` 起的记录，Recall 会扣除缓存量。
- Amp 在 `usageLedger.events` 和助手消息里都会记录用量。每轮只计一次。

</details>

## 会话数据会去哪里

Recall 把索引中的会话保存在本地 SQLite 数据库里。请妥善保管数据库、导出文件和预览文件。
如果希望会话只留在本机，请使用本地搜索，不启用 Team、Agent 连接、远程同步或公开分享。搜索前可以运行 `recall ext list`，检查是否安装了 `team`。

- 接入的 Agent 可能把取回的消息发送给模型提供商。
- 安装 [Team](docs/extensions.md#team-queries-and-retraction) 后，终端界面可能把搜索词和仓库标识发给 Team。命令行和 MCP 查询也可能联系 Team。
- 使用 `recall search --messages` 或 MCP 的 `search_messages` 时，Team 返回的消息可能超出本地项目、来源或命令行时间范围的限制。

### 转移或分享会话

- **多台电脑同步**　[远程同步](docs/remote-sync.md#commands)时，所选项目范围只限制上传。下载内容可能包含已连接的远程库里其他项目的会话。
- **导出私人副本**　在私有目录里选一个没用过的文件名，运行 `recall export --project all > recall-export.jsonl`。默认导出完整消息。运行 `recall import recall-export.jsonl --dry-run` 可以预览导入结果。
- **隐藏会话**　`recall session forget --id ID` 删除索引中的副本，保留原文件。用 `recall session forget --list` 查看排除列表，用 `recall session unforget --help` 查看如何允许重新索引。
- **分享会话**　先选一个没用过的文件名，运行 `recall session share --id ID --dry-run --output preview.html`，在本地预览。发布前先检查文件内容。用 `recall share init` 配置 Cloudflare Pages 后，运行 `recall session share --id ID` 会发布公开网页。用 `recall share list` 查看已发布的页面，用 `recall share unpublish <share-id>` 下线指定页面。

## 集成 Recall

从 [Recall 1.2](https://github.com/recall-org/Recall/releases) 开始，应用可以增量获取更新、撤回和删除记录。
首次运行 `recall export --changes 0 --project all`，下一批使用返回的游标。
不要把这些变更记录传给 `recall import`。

- [把会话导入你的应用](docs/export.md)。Python 示例演示了重试同一批次时如何避免重复写入消息。
- [安装扩展](docs/extensions/distribution.md)或[编写扩展](docs/extensions.md)。扩展使用命令行的 JSON 和 JSONL 格式。数据库由 Recall 管理。
- [添加对新编程工具的支持](DEVELOPMENT.md)或[报告问题](https://github.com/recall-org/Recall/issues)。

## 备份与恢复索引

Recall 1.2 首次以可写方式打开索引时，会把数据库结构从版本 35 升到 38。
即使只运行 `recall info` 也可能触发升级。Recall 不会为这次升级自动备份。

1. 切换版本前，暂停所有运行 Recall 的任务。关闭终端界面、MCP 服务和扩展的后台进程。
2. 在 `recall.db` 所在目录打开终端。下面的命令会把备份保存在当前目录。请确认只有你能访问这个目录。默认目录在 macOS 上是 `~/Library/Application Support/recall`，Linux 上是 `$XDG_DATA_HOME/recall`（通常为 `~/.local/share/recall`），Windows 上是 `%APPDATA%\recall`。
3. 使用 SQLite 命令行工具备份，文件名不能与已有文件重复。只复制 `recall.db` 可能漏掉已写入 `recall.db-wal` 的数据。

```sh
sqlite3 "file:recall.db?mode=rw" ".backup 'before-recall-1.2.db'"
sqlite3 "file:before-recall-1.2.db?mode=rw" "PRAGMA integrity_check; PRAGMA user_version;"
```

如果备份的是 Recall 1.1.0 的索引，只有在命令执行成功且输出 `ok` 和 `35` 后，才能继续升级。
备份包含会话数据。如果移动了备份文件，恢复时请把命令中的文件名换成新路径。

要退回 1.1.0，先再次停止 Recall 和相关任务。移动任何文件前，先确认能找到备份。
将 `recall.db` 和存在的 `recall.db-wal`、`recall.db-shm` 一起移到另一个私有目录中，留作恢复之用。
在原目录恢复备份。恢复 1.1.0 的备份时，只有检查结果同时显示 `ok` 和 `35`，才能继续。

```sh
sqlite3 recall.db ".restore 'before-recall-1.2.db'"
sqlite3 "file:recall.db?mode=rw" "PRAGMA integrity_check; PRAGMA user_version;"
```

重新运行 Recall 前，先装回旧版。恢复各项任务前，运行 `recall --version` 和 `recall info` 核对版本和索引。
恢复后的索引不包含备份之后的改动。只要源文件还在，同步就能重新找回会话，但无法恢复仅存于索引里的后续改动，例如后来添加的会话排除标记。
同步前先检查排除列表。如果有应用读取[增量变更](docs/export.md#recover-and-change-indexes)，再次使用时请从游标 `0` 开始重新核对数据。

## 致谢

- [tokscale](https://github.com/junhoyeo/tokscale) 提供了用量面板和 Token 统计的设计参考。
- 终端界面基于 [Ratatui](https://github.com/ratatui/ratatui) 和 [Crossterm](https://github.com/crossterm-rs/crossterm)。
- SQLite FTS5 让 Recall 可以在本地进行全文搜索。
- [kitup](https://github.com/samzong/kitup) 提供了内置 Agent Skill 的安装工具。
- 感谢 [LINUX DO](https://linux.do/) 开源社区的分享与交流。

## 许可证

本项目采用 [MIT](LICENSE) 许可证。
