# 安装与更新插件

`recall ext` 管理独立运行的程序。安装时就会用你的权限执行插件。先确认信任作者和安装包来源。

## 看本机和公开目录

```sh
recall ext list
```

```sh
recall ext list --available
```

第一条列出已安装的插件。第二条联网查公开目录。`unsupported` 表示没有适合当前平台的包。

## 选定来源

以示例插件为例。从目录安装后，用 `recall probe` 检查。

```sh
recall ext install probe
```

如果用作者提供的本地包，改用下一条。把 `ARCHIVE` 换成文件路径，把 `SHA256` 换成从可信渠道取得的 64 位十六进制校验值。重新安装会重新选定来源。

```sh
recall ext install probe --from-archive ARCHIVE --sha256 SHA256
```

## 只升级目录安装的插件

```sh
recall ext upgrade probe
```

Recall 1.2 会跳过本地安装包和没有来源记录的旧版。要换本地包，用新文件和对应的校验值再安装一次。想自己写插件，可从[可执行文件和清单规范](https://github.com/recall-org/Recall/blob/v1.2.0/docs/extensions.md#manifest)开始。

# 用 Recap 看年度回顾

`recall recap` 在本机生成年度报告。需要 Recall 1.2 或更新版本，以及适合当前系统的 Recap 插件。

## 安装后先看样例

按 `recall ext` 检查目录和来源，确认信任后安装。已经安装可以跳过。

```sh
recall ext install recap
```

```sh
recall recap --demo
```

演示使用模拟数据。浏览器没自动打开时，用终端里打印的本机网址查看。看完回到终端按 Ctrl+C 结束预览。

## 换成自己的记录

先按 `recall search` 更新所有要纳入的项目。把 `2026` 换成要看的年份。

```sh
recall recap --year 2026
```

若提示会话数量不一致，等索引更新完成再试。报告和分享卡片可能透露项目和工作习惯，对外分享前先检查。

# 试用示例插件

`recall probe` 用来验证 Recall 能否调用独立安装的示例程序。它的文件名是 `recall-probe`，安装时用的名字是 `probe`。

## 先检查是否已安装

```sh
recall ext list
```

如果已经列出 `probe` 和版本号，直接看最后一步。如果看到 `No installed extensions`，本机还没装插件。

## 查目录，按需安装

下面的命令联网读取官方插件目录。找到 `probe`，如果显示 `unsupported`，说明没有适配当前系统的版本。

```sh
recall ext list --available
```

安装会在你的账号下运行插件程序。确认信任来源、系统受支持且希望安装时，再运行下面的命令。

```sh
recall ext install probe
```

## 验证插件能启动

```sh
recall probe --help
```

看到插件自己的帮助说明就表示调用成功。提示找不到命令时，先回到第一步，检查当前用户安装的插件列表。

# 管理后台服务

`recall services` 管理当前用户安装的插件中能在后台运行的程序。只装插件不会开启登录时启动。以下示例需要另外安装并配置兼容的 Team 客户端。

## 先看有哪些服务

```sh
recall services list
```

只有表头表示没有可管理的服务。先检查 `recall ext` 中安装的版本。普通插件无需启动服务。

## 现在启动，以后登录也启动

确认允许 Team 在后台同步选定项目后再运行。

```sh
recall services start team
```

```sh
recall services info team
```

`ready` 表示系统和程序报告的进程编号一致。想知道项目同步是否成功，另查下面的状态。

```sh
recall team status
```

## 停止并取消登录时启动

```sh
recall services stop team
```

再次查看服务列表，确认登录时启动已关闭。插件和项目设置仍保留。之前传到 Team 的会话仍在，要撤回请看 `recall session retract`。

# 导出会话

`recall export` 读取本机索引。结果是 JSONL，每一行都能单独当作一条 JSON 数据读取。持续接收撤回和更新时，改用 `recall export --changes`。

## 先取一条，不带消息正文

```sh
recall export --project all --include metadata --messages none --limit 1 --with-scope
```

第一行 `scope` 说明读取范围。下一行是会话的基本信息，仍可能包含私人标题和路径。如果只有第一行，先按 `recall search` 的步骤更新索引。

## 取文件操作和 Skill 记录

```sh
recall export --project all --include metadata,event-files,skills --messages preview --limit 1
```

这次还会返回消息节选。查看 `event_files` 和 `skills`。原工具没留下对应记录时，数组可能为空。去掉 `--limit 1` 会读取所有项目的全部匹配会话，先确认需要这个范围。

# 等待对话变化

`recall export wait` 适用于 Recall 1.2 及以上版本。它告诉应用哪些项目的数据变了。要拿到具体消息，还要用 `recall export --changes`。

## 先取一个起点

在终端运行。`all` 表示观察本机索引里的全部项目。只观察一个仓库时，把 `all` 换成该仓库的远程网址，后续读取也用同一范围。

```sh
recall export wait --project all
```

第一次会立即返回 `initial`。保存 `watermark` 字段的值。它像一个时间标记，供下次检查这之后有没有变化。

## 读完已有记录再等

先按 `recall export --changes` 里的步骤读到空批次。把下面的 `MARK` 换成刚才保存的 `watermark` 值，保留完整内容。命令最多等 10 秒。

```sh
recall export wait --project all --after MARK --timeout-ms 10000
```

## 看结果决定下一步

`changed` 表示有变化。保存新的 `watermark`，从应用上次的读取进度继续取数据。`timeout` 表示等待到期，重新检查进度后可以继续等待。

`reset` 表示标记已失效。重新获取起点，从各自保存的读取进度检查所有项目。等待用的 `watermark` 和读取用的 `cursor` 不能互换。

# 读取更新和撤回

`recall export --changes` 从 Recall 1.2 开始提供。应用可以分批读取本机索引里对话的最新状态。一次读取可能合并多次改动。

## 读取第一批

需要持续跟进时，先用 `recall export wait` 保存起点，免得漏掉读取期间的变化。只想试一次，可以从下面的命令开始。

```sh
recall export --changes 0 --project all --limit 10
```

`0` 表示从头开始，`all` 包含所有项目，最多返回 10 条变更。结果每行都是一条 JSON 记录。内容可能含私人消息，请在自己的终端里查看。

## 处理每一份副本

第一行 `scope` 说明读取范围。中间每条变更都有一个 `copy_id`，标明是哪份副本。`upsert` 表示新增或替换这份副本，`retract` 表示撤回，`delete` 表示它已离开索引或当前范围。

收到撤回或移除记录，只清掉这份副本对应用的影响，包括用它生成的摘要。其他来源的副本要分别判断，保留编程工具中的原文件。

## 记下读到哪里

命令成功、最后一行是 `cursor` 且 `count` 和实际变更条数一致时，再把处理结果和 `cursor` 字段的值一起保存。把下面的 `CURSOR` 换成这个值，其他选项保持不变。

```sh
recall export --changes CURSOR --project all --limit 10
```

重复读取，直到 `count` 为 `0`。这表示暂时追上了。要是最后一行缺失，保留原进度重试。开发应用时可参考[完整导入示例](https://github.com/recall-org/Recall/blob/v1.2.0/examples/consume.py)。
