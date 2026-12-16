# Recall Agent Icons (`RecallAgentIcons-Regular.ttf`)

`RecallAgentIcons-Regular.ttf` is a lightweight standalone icon font (~13 KB)
containing monochrome coding-agent brand marks mapped to the Private Use Area
(`U+E1A0`–`U+E1CA`). It is built deterministically from the normalized SVG
paths in `assets/fonts/marks/` via `scripts/fonts/build_agent_icons.py` and
contains no third-party alphanumeric font outlines.

## Installation

Install into your per-user font directory (no administrator privileges needed):

```bash
python3 scripts/fonts/build_agent_icons.py --install
```

Or copy `assets/fonts/RecallAgentIcons-Regular.ttf` manually to:

- **macOS**: `~/Library/Fonts/`
- **Linux**: `~/.local/share/fonts/` (then run `fc-cache -f`)
- **Windows**: `%LOCALAPPDATA%\Microsoft\Windows\Fonts\` (or right-click -> Install)

Recall detects `RecallAgentIcons`, `OminiSymbols`, `CascadiaOmini`,
`HerdrAgentIcons`, and `JetBrainsMonoHerdr` automatically. When no compatible
icon font is installed, Recall falls back to brand-colored standard Unicode
symbols (`RECALL_ICON_STYLE=auto|glyph|nerd|plain`).

## Third-party notices & provenance

The `U+E1A0`–`U+E1BA` glyphs and PUA codepoint layout are derived from
[hhdebb/herdr-radar](https://github.com/hhdebb/herdr-radar) (MIT, originally
forked from `qintmb/herdr-icon-agent-ui`, MIT). Additional marks (`U+E1BB`–`U+E1CA`)
come from [lobehub/lobe-icons](https://github.com/lobehub/lobe-icons) (MIT) and
[simple-icons/simple-icons](https://github.com/simple-icons/simple-icons) (CC0-1.0).

All brand and product logos remain trademarks of their respective owners. Marks
identify third-party tools and do not imply affiliation or endorsement.

| Codepoint | Glyph | Recall source(s) | Source or owner |
|---|---|---|---|
| `U+E1A0` | `claude` | `claude-code` | Anthropic `cwc-workshops` (Apache-2.0) |
| `U+E1A1` | `codex` | `codex` | OpenAI `codex` (Apache-2.0) |
| `U+E1A2` | `opencode` | `opencode` | anomalyco `opencode` (MIT) / Lobe Icons (MIT) |
| `U+E1A3` | `omp` | `omp` | can1357 `oh-my-pi` (MIT) |
| `U+E1A4` | `cline` | `cline` | Cline (MIT) |
| `U+E1A6` | `kimi` | `kimi-code` | Moonshot AI Kimi Code CLI (Apache-2.0) |
| `U+E1A7` | `kilo` | `kilo-code` | Kilo Code CLI (Apache-2.0) |
| `U+E1A9` | `pi` | `pi` | Pi coding agent |
| `U+E1AB` | `cursor` | `cursor` | Cursor (proprietary) via Lobe Icons (MIT) |
| `U+E1AC` | `copilot` | `copilot-cli`, `copilot-chat` | GitHub Copilot (proprietary) via Lobe Icons (MIT) |
| `U+E1AD` | `deepseek` | `deepseek-harness` | DeepSeek (proprietary) via Lobe Icons (MIT) |
| `U+E1AE` | `gemini` | `gemini-cli` | Google Gemini (proprietary) via Lobe Icons (MIT) |
| `U+E1B0` | `qwen` | `qwen-code` | Alibaba Qwen (proprietary) via Lobe Icons (MIT) |
| `U+E1B1` | `grok` | `grok` | xAI Grok (proprietary) |
| `U+E1B2` | `agy` | `antigravity`, `antigravity-cli` | Google Antigravity (proprietary) via Lobe Icons (MIT) |
| `U+E1B3` | `kiro` | `kiro-cli` | AWS Kiro (proprietary) via Lobe Icons (MIT) |
| `U+E1B4` | `amp` | `amp` | Amp (proprietary) |
| `U+E1B5` | `devin` | `devin` | Cognition Devin (proprietary) |
| `U+E1B6` | `qodercli` | `qoder` | Alibaba Qoder (proprietary) |
| `U+E1B8` | `kimchi` | `kimchi` | CAST AI Kimchi (proprietary) |
| `U+E1B9` | `muse` | `muse-code` | Meta Platforms / Muse Code (proprietary) via Lobe Icons (MIT) |
| `U+E1BA` | `crush` | `crush` | Charmbracelet, Inc. / Crush |
| `U+E1BB` | `droid` | `droid` | Factory Droid (proprietary) |
| `U+E1BC` | `minimax` | `minimax-code` | MiniMax via Lobe Icons (MIT) |
| `U+E1BD` | `xiaomimimo` | `mimo-code` | Xiaomi MiMo via Lobe Icons (MIT) |
| `U+E1BE` | `goose` | `goose` | Goose via Lobe Icons (MIT) |
| `U+E1BF` | `openhands` | `openhands` | OpenHands via Lobe Icons (MIT) |
| `U+E1C6` | `codebuddy` | `codebuddy` | CodeBuddy via Lobe Icons (MIT) |
| `U+E1C7` | `trae` | `trae-cli` | Trae via Lobe Icons (MIT) |
| `U+E1C8` | `junie` | `junie` | JetBrains Junie via Lobe Icons (MIT) |
| `U+E1C9` | `zedindustries` | `zed` | Zed Industries via Simple Icons (CC0-1.0) |
| `U+E1CA` | `warp` | `warp` | Warp via Simple Icons (CC0-1.0) |

## MIT License (icon packaging & build script)

Copyright (c) 2023 LobeHub
Copyright (c) 2025 qintmb
Copyright (c) 2026 herdr-kit contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
