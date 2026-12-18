# 找回一段对话

用一个文件名或一句报错，搜出编程工具保存在这台电脑上的对话。

## 安装 Recall

用 Homebrew 安装时，在终端运行这条命令。

```sh
brew install samzong/tap/recall
```

也可以从 GitHub [下载稳定版](https://github.com/samzong/Recall/releases/latest)。选择对应的 macOS、Linux 或 Windows 压缩包，解压后把可执行文件放到 `PATH` 中的目录。

如果从 1.1.0 升到 1.2，请在首次运行前[备份索引](https://github.com/samzong/Recall#back-up-and-restore-the-index)。1.1.0 无法打开升级后的索引。

## 搜索并打开原文

在项目目录打开终端，运行下面的命令。Recall 会在后台索引本机会话。

```sh
recall
```

本地搜索可以离线使用。如果装有 Recall Team，搜索词和仓库标识可能会发给团队服务。

直接输入文件名或报错里有辨识度的词。按 ↑ 或 ↓ 预览匹配的会话，按 Enter 阅读原文。

## 没有搜到？

先等首次同步完成。在 Git 仓库里启动时，Recall 默认只查当前项目的本地会话。

要跨项目搜索，依次按 Ctrl+F、`c`、Esc 清除全部筛选。看到 `P:[All projects]` 后，换一个最近聊过的词再试。

仍然没有结果时，在另一个终端运行 `recall info`，查看各工具的会话数和同步时间范围。如果某个工具的会话数为零，回到 Recall 按 Ctrl+P 检查是否启用了这个工具。
