# 找回一段对话

用一个文件名或一句报错，搜出编程工具保存在这台电脑上的对话。

## 安装 Recall

用 Homebrew 安装时，在终端运行这条命令。

```sh
brew install samzong/tap/recall
```

也可以从 GitHub [下载稳定版](https://github.com/recall-org/Recall/releases/latest)。选择对应的 macOS、Linux 或 Windows 压缩包，解压后把可执行文件放到 `PATH` 中的目录。

如果从 1.1.0 升到 1.2，先[备份索引](https://github.com/recall-org/Recall/blob/main/README.zh-CN.md#备份与恢复索引)，再运行新版 Recall。即使只运行 `recall info`，也可能升级索引。1.1.0 无法打开升级后的索引。

## 搜索并打开原文

在项目目录打开终端，运行下面的命令。Recall 会在后台索引本机会话。

```sh
recall
```

本机搜索可以离线使用。如果另行安装了 Recall Team 客户端，终端界面可能把搜索词和仓库标识发给团队服务。

直接输入文件名或报错里有辨识度的词。按 ↑ 或 ↓ 预览匹配的会话，按 Enter 阅读原文。

## 没有搜到？

先等首次同步完成。在 Git 仓库里启动时，Recall 默认只查当前项目的本地会话。

要跨项目搜索，依次按 Ctrl+F、`c`、Esc 清除全部筛选。看到 `P:[All projects]` 后，换一个最近聊过的词再试。

仍然没有结果时，在另一个终端运行 `recall info`，查看各工具的会话数和同步时间范围。如果某个工具的会话数为零，回到 Recall 按 Ctrl+P，检查是否启用了这个工具，以及同步时间范围是否覆盖那段对话。

# 搜索对话原文

用 `recall search` 搜一个文件名或报错。结果会显示命中的原话和所属会话。只想用键盘浏览，可以直接打开 `recall`。

## 选好范围

在项目目录打开终端。先运行下面的命令，把编程工具保存在这台电脑上的对话编入本地索引。索引就是 Recall 用来查找原文的目录。

```sh
recall sync
```

在 Git 仓库里，默认同步和搜索当前项目。在仓库外，默认覆盖所有项目。安装了 Team 客户端时，搜索可能把关键词和仓库标识发给团队服务，团队消息也可能超出本地筛选范围。只想查本机时用 `recall session list --local-only`。

## 看看哪句话提到了它

把 `batch` 换成你记得的词。带空格的短语保留双引号。

```sh
recall search "batch" --messages
```

每条本地结果开头是一串会话编号，后面的 `#` 数字标出消息在对话里的位置。想看上下文，按 `recall session list` 里的方法打开整段对话。

## 不记得是在哪个项目聊的？

先更新所有项目，再搜索。第一次扫描可能要等一会儿。

```sh
recall sync --project all
```

```sh
recall search "batch" --project all --messages
```

还没找到时，运行 `recall info`。在 `Indexed Sources` 里找到原来的工具，查看它有多少段会话、覆盖哪些日期。

# 找到会话 ID

`recall session list` 列出对话。每段对话有一个 Recall 分配的编号，叫会话 ID。继续聊、分享或撤回之前，先确认这个编号对应的内容。

## 列出最近的对话

在终端运行下面的命令。它只读本机索引，跨项目列出最近 10 段对话，不查询 Team。如果还没建索引，先看 `recall search` 的第一步。

```sh
recall session list --local-only --project all --limit 10
```

只记得一个词？把 `batch` 换成那个词。

```sh
recall session list --local-only --project all --query "batch"
```

## 复制第一列

找到标题和来源都对得上的那一行。复制第一列 `id` 的完整内容，包括中间的短横线。`source_id` 是原工具的编号，不能填在 `--id` 后面。

## 打开原文核对

下面和其他页面里的 `ID` 都是占位符。运行前，把这两个字母换成刚复制的完整编号。

```sh
recall session show --local-only --id ID
```

对照日期、来源和消息原文。确认后，可以用 `recall session resume` 继续聊，或用 `recall session share` 先在本机预览分享页。

# 回到原来的对话

`recall session resume` 调用原来的编程工具继续一段对话。你需要在这台电脑上安装原工具，并保留它能继续打开的原始会话。

## 找到要继续的对话

用 `recall session list` 核对原文，复制第一列 `id`。把下面两条命令里的 `ID` 换成这个编号。

## 先看看会启动什么

```sh
recall session resume --id ID --print-command
```

这一步只打印启动命令。比如 Codex 的会话会显示 `codex resume` 和原工具的会话编号。导入的副本可以阅读，但无法在这台电脑上用它继续聊。某些工具或桌面会话也不支持恢复。

## 确认工具后再打开

```sh
recall session resume --id ID
```

原工具打开后，先看最后几条消息。要是原文件已丢失，回到 `recall session list` 阅读索引里留存的原文。

# 换一个助手继续聊

`recall session handoff` 让另一个助手开一段新会话，按需回看原文。要回到原工具里的同一段对话，用 `recall session resume`。

## 先检查要交给谁

这里用已安装并能正常启动的 Codex 举例。用 `recall session list` 找到会话，把下面的 `ID` 换成第一列编号。

```sh
recall session handoff --id ID --to codex --print-prompt
```

这一步只打印将要交给 Codex 的文字。检查标题、目录、最后一条用户请求的节选和读取原文的指引。新助手可能据此读取整段对话。确认允许它处理这些内容再继续。

## 开一段新会话

```sh
recall session handoff --id ID --to codex
```

Codex 启动后，可以让它先复述上次没解决的问题。若提示找不到会话，核对用的是 Recall 的 `id`，不要填原工具的 `source_id`。

# 查看用量

`recall usage` 汇总编程工具记录的用量。Token 是模型处理文字等内容时计数的单位。工具没有记录用量时，Recall 无法从对话条数推算费用。

## 哪些 Skill 用过？

在终端运行下面的命令，按 `m` 切换到 Skills 页，按 `t` 切换时间范围。

```sh
recall usage
```

`CALLS` 按会话计数，同一个 Skill 在一段会话里用多次只算一次。看 `LAST` 找最近一次使用的时间，`VIA` 区分直接调用和读取说明文件。`DORMANT` 表示这段时间里没找到使用记录。记录不完整时，不能据此判断一个 Skill 从来没用过。按 Esc 退出。

## 比较各个项目

在终端运行下面的命令。`--json` 让结果按字段输出，方便脚本读取。`--no-sync` 只看现有索引。想包含最新记录，先运行 `recall sync --project all`。

```sh
recall usage --json --projects --no-sync
```

在 `projects` 列表里按 `project` 找项目，查看 `tokens` 里的 `total_tokens` 总数。列表为空时先检查是否已同步，原工具是否记录了用量。

## 查看某一年

把 `2026` 换成想看的年份。年份按本机日历计算。年度筛选和按项目分组要分开运行。

```sh
recall usage --json --year 2026 --no-sync
```

`summary` 是全年合计，`daily` 和 `monthly` 分别按天和月列出。只看用量不能确定那天实际写了多久的代码。

# 查哪个会话动过文件

`file_history` 是助手通过 MCP 调用的工具。MCP 让助手可以向 Recall 查询记录。请把下面的提问发给助手，终端只用来做准备。

## 让助手能查 Recall

以下以已安装的 Codex 命令行工具为例。先在终端预览将写入的配置命令。

```sh
recall mcp install --agent codex --dry-run
```

允许助手查询本机索引后再注册。如果已经接入，跳过这条。

```sh
recall mcp install --agent codex
```

## 更新需要查询的记录

MCP 查询不会刷新索引。如果可能从别的目录改过文件，先更新全部项目。接入 Team 后，文件路径和仓库标识可能发给团队服务。

```sh
recall sync --project all
```

## 给出仓库和路径

重新打开 Codex。把例子里的仓库和路径换成自己的。`target_project` 指文件所在的仓库，`path` 从仓库根目录算起。

> 请用 Recall 的 file_history 查 target_project 为 recall-org/Recall、path 为 src/main.rs 的操作记录。区分读取和写入，列出对应的会话和当时的请求。

核对返回的路径和操作类型。只在聊天里提过文件、运行过一条可能修改文件的命令，都不足以证明写入成功。没有记录时，先确认原工具是否保存了文件操作。

# 在两台电脑间同步

`recall remote sync` 通过你配置的存储上传和下载会话。能访问存储的人可能读到对话，请用私人存储。只想搜本机记录，可以跳过这一步。

## 准备存储

以 Cloudflare R2 为例。你需要已有的私有存储桶、专供 Recall 使用的目录、R2 的 S3 接口地址，以及每台电脑上能读写该桶的本地凭据配置。先按 [R2 准备说明](https://github.com/recall-org/recall-r2#connect) 配好。存储服务可能收费。

## 在两台电脑分别连接

检查 `recall ext` 中的来源和平台支持。信任 R2 插件后运行第一条。已经安装可以跳过。

```sh
recall ext install r2
```

```sh
recall remote connect
```

两台电脑选择同一个桶和目录，填写各自的本地配置名称，给电脑取不同名字。分别选好允许上传的项目。连接只保存设置。

```sh
recall remote status
```

这是本机保存的设置。检查目标和范围，再开始传输。

## 先在第一台同步，再到第二台

```sh
recall remote sync
```

两边都会上传和下载。换个目录运行也沿用已保存的范围。在第二台用 `recall session list` 检查。同步来的副本可以查阅，原工具的运行状态不会跟着搬过来。

# 分享一段对话

`recall session share` 可以先生成只在本机查看的网页。发布后，任何拿到链接的人都能读。内部讨论请留在本机。

## 先在本机预览

用 `recall session list` 找到会话，把 `ID` 换成第一列的编号。在只有你能访问的目录里运行，给网页选一个未使用的文件名。

```sh
recall session share --id ID --dry-run --output preview.html
```

看到 `Dry run OK` 后，在当前目录打开 `preview.html`。检查消息、文件路径和工具输出。到这一步为止没有发布。发现不适合公开的内容就停在这里。

## 确定要公开时再发布

需要一个 Cloudflare 账号，以及已安装并登录的 Cloudflare 命令行工具 Wrangler。首次发布前运行 `recall share init`，按提示配置存放网页的 Cloudflare Pages 项目。这一步可能创建云端项目。

确认内容可以公开后，换入同一个编号，再执行发布命令。成功后会得到公开网址。

```sh
recall session share --id ID
```

## 下线公开网页

运行 `recall share list` 找到对应网址。把 `URL` 换成这个网址，核对提示后再确认。

```sh
recall share unpublish URL
```

下线无法收回别人保存的副本。要从 Team 撤回会话，使用 `recall session retract`。

# 从 Team 撤回会话

如果你用 Recall Team 和同事共享过对话，`recall session retract` 会停止上传这份会话，并请求团队服务删除已共享的副本。你仍能在本机阅读原文。

## 确认是哪段对话

如果你发的是公开网页链接，请改用 `recall session share` 里的下线步骤。撤回 Team 会话不会让公开网页下线。

在当初共享这段对话的电脑上，按 `recall session list` 的步骤查看原文。复制第一列 `id`。下面的 `ID` 要替换成这个编号。

## 提交撤回请求

确认不再共享后，在终端运行。`--format json` 让命令把结果按字段列出来，便于分别检查本机和团队端。

```sh
recall session retract --id ID --format json
```

先看 `local_only`。值为 `true` 表示本机已停止向 Team 上传这份会话。即使此时离线，这一步也可以成功。

## 团队端删掉了吗？

再看 `team_outcome`。只有 `deleted` 能确认 Team 已删除它跟踪的副本。别人另存的内容不在撤回范围内。

`pending` 或 `action_required` 表示还要处理。已安装 Team 客户端时，运行 `recall team status` 检查。恢复网络并登录原账号后，运行 `recall team sync` 重试待处理的请求。这会同步已配置的项目。

如果 `local_only` 是 `true`，但 `team_outcome` 是 `unconfirmed`，说明本机已停止上传，团队端是否删除还不知道。查看 `team_status`，例如 `not_installed` 表示缺少 Team 客户端。

如果 `team_outcome` 是 `anonymized`，记录经过了匿名化处理，仍需团队维护者处理。
