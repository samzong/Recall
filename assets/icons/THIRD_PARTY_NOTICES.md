# Recall Agent Icons — Third-party notices & provenance

Recall embeds 96×96 RGBA icons compressed with zlib. No external fonts or
runtime downloads are required. To regenerate `src/tui/agent_icon_data.rs`
from the SVG marks in `assets/icons/marks/`, run
`uv run --with fonttools python scripts/icons/build_agent_bitmaps.py`
and then `cargo fmt --all`.

The base mark set is derived from
[hhdebb/herdr-radar](https://github.com/hhdebb/herdr-radar) (MIT, originally
forked from `qintmb/herdr-icon-agent-ui`, MIT). Additional marks come from
[lobehub/lobe-icons](https://github.com/lobehub/lobe-icons) (MIT) and
[simple-icons/simple-icons](https://github.com/simple-icons/simple-icons) (CC0-1.0).

All brand and product logos remain trademarks of their respective owners. Marks
identify third-party tools and do not imply affiliation or endorsement.

| Mark | Recall source(s) | Source or owner |
|---|---|---|
| `claude` | `claude-code`, `openclaude` | Anthropic `cwc-workshops` (Apache-2.0) |
| `codex` | `codex` | OpenAI `codex` (Apache-2.0) |
| `opencode` | `opencode` | anomalyco `opencode` (MIT) / Lobe Icons (MIT) |
| `omp` | `omp` | can1357 `oh-my-pi` (MIT) |
| `cline` | `cline` | Cline (MIT) |
| `kimi` | `kimi-code` | Moonshot AI Kimi Code CLI (Apache-2.0) |
| `kilo` | `kilo-code` | Kilo Code CLI (Apache-2.0) |
| `pi` | `pi` | Pi coding agent |
| `cursor` | `cursor` | Cursor (proprietary) via Lobe Icons (MIT) |
| `copilot` | `copilot-cli`, `copilot-chat` | GitHub Copilot (proprietary) via Lobe Icons (MIT) |
| `deepseek` | `deepseek-harness` | DeepSeek (proprietary) via Lobe Icons (MIT) |
| `gemini` | `gemini-cli` | Google Gemini (proprietary) via Lobe Icons (MIT) |
| `qwen` | `qwen-code` | Alibaba Qwen (proprietary) via Lobe Icons (MIT) |
| `grok` | `grok` | xAI Grok (proprietary) |
| `agy` | `antigravity`, `antigravity-cli` | Google Antigravity (proprietary) via Lobe Icons (MIT) |
| `kiro` | `kiro-cli` | AWS Kiro (proprietary) via Lobe Icons (MIT) |
| `amp` | `amp` | Amp (proprietary) |
| `devin` | `devin` | Cognition Devin (proprietary) |
| `qodercli` | `qoder` | Alibaba Qoder (proprietary) |
| `kimchi` | `kimchi` | CAST AI Kimchi (proprietary) |
| `muse` | `muse-code` | Meta Platforms / Muse Code (proprietary) via Lobe Icons (MIT) |
| `crush` | `crush` | Charmbracelet, Inc. / Crush |
| `droid` | `droid` | Factory Droid (proprietary) |
| `minimax` | `minimax-code` | MiniMax via Lobe Icons (MIT) |
| `xiaomimimo` | `mimo-code` | Xiaomi MiMo via Lobe Icons (MIT) |
| `goose` | `goose` | Goose via Lobe Icons (MIT) |
| `openhands` | `openhands` | OpenHands via Lobe Icons (MIT) |
| `codebuddy` | `codebuddy` | CodeBuddy via Lobe Icons (MIT) |
| `trae` | `trae-cli` | Trae via Lobe Icons (MIT) |
| `junie` | `junie` | JetBrains Junie via Lobe Icons (MIT) |
| `zedindustries` | `zed` | Zed Industries via Simple Icons (CC0-1.0) |
| `warp` | `warp` | Warp via Simple Icons (CC0-1.0) |
| `cherrystudio` | `cherry-studio` | Cherry Studio via Lobe Icons (MIT) |
| `codewhale` | `codewhale` | Codewhale (`codewhale-hq/Codewhale`, MIT) |
| `roo` | `roo` | Roo Code (`RooCodeInc/Roo-Code`, Apache-2.0) |
| `mistralvibe` | `mistral-vibe` | Mistral AI (`mistralai/mistral-vibe`, Apache-2.0) |
| `zcode` | `zcode` | Z.ai via Lobe Icons (MIT) |
| `primeagent` | `prime-agent` | Prime Intellect (proprietary) |
| `gjc` | `gjc` | Simplified monochrome silhouette inspired by Gajae Code (`Yeachan-Heo/gajae-code`) |
| `senpi` | `senpi` | Reuses `pi` mark with distinct brand tint for Senpi (`code-yeongyu/senpi`) |
| `stepcode` | `stepcode` | Simplified 3×3 stepped mark derived from StepCode (`stepfun-ai/Step-Code`, MIT) |
| `rxagent` | `rx-agent` | Rx (`samzong/Rx`) |
| `hermes` | `hermes-agent` | Simplified monochrome silhouette inspired by Hermes Agent (`NousResearch/hermes-agent`) |

## MIT License (icon packaging & build script)

Copyright (c) 2023 LobeHub
Copyright (c) 2024-2025 DeepSeek-TUI Contributors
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
