<div align="center">

<img src="assets/icons/exports/png/sonic-256.png" alt="SonicTerm icon: a cyan-to-violet shell prompt with two fainter chevrons trailing it, like a sonic boom" width="144" height="144"/>

# SonicTerm

**The native GPU terminal for people who live in the shell —<br/>and the agents that work there with them.**

[![Version](https://img.shields.io/github/v/tag/D0n9X1n/SonicTerm?sort=semver&label=version&color=7a5cff)](https://github.com/D0n9X1n/SonicTerm/releases/latest) [![Downloads](https://img.shields.io/github/downloads/D0n9X1n/SonicTerm/total?label=downloads&color=3ee6ff)](https://github.com/D0n9X1n/SonicTerm/releases) [![CI](https://github.com/D0n9X1n/SonicTerm/actions/workflows/ci.yml/badge.svg)](https://github.com/D0n9X1n/SonicTerm/actions/workflows/ci.yml) [![License: MIT](https://img.shields.io/badge/license-MIT-5ab8ff.svg)](LICENSE)

**[Download](https://github.com/D0n9X1n/SonicTerm/releases/latest)** · **[Documentation](wiki/Home.md)** · [简体中文](wiki/Home-zh-CN.md)

<sub>macOS 15+ (Apple Silicon; Intel DMG available without support) · Windows x64 · Linux x86_64 (.deb, .tar.gz)</sub>

</div>

<p align="center">
  <a href="assets/screenshots/agents-hero.png">
    <img src="assets/screenshots/agents-hero.png" alt="SonicTerm with three split panes: Claude Code drawing a Mermaid flowchart of a cache bug, a Claude reviewer naming two problems with line references, and a Claude test writer printing Rust unit tests" width="100%"/>
  </a>
  <br/>
  <sub><b>Your agents, side by side.</b> Claude Code answers with a Mermaid flowchart drawn in the terminal, while a reviewer and a test writer work in the panes beside it.</sub>
</p>

## Why SonicTerm

- **Native, not a web page.** One small app per platform, every cell, glyph and overlay drawn on the GPU (Metal, D3D12, Vulkan), with a full software path on Windows when there is no GPU.
- **Fast.** Best in 11 of 12 measurements against Windows Terminal, WezTerm and Rio on Windows, and in 10 of 12 against Ghostty, Alacritty and WezTerm on a Mac. On both it starts first, prints fastest, uses the least CPU for output and has the lowest peak memory. [See the numbers](wiki/Performance-History.md).
- **Built for agents.** Kitty, Sixel and iTerm2 images inline, Mermaid diagrams as pictures, agents in split panes, and an [MCP server](wiki/MCP-Server.md) that lets an agent drive the terminal.
- **Modern comforts.** A command palette for every action, tabs you drag between windows, a status line, broadcast input, READONLY mode, and clickable file paths.
- **Bounded memory.** Grids, images, captures and PTY queues each keep their own limits; **Memory Usage** opens a copyable report of what each subsystem holds.
- **Config is just files.** Plain TOML in `~/.sonicterm`, thirteen light and dark themes previewed live, no preferences pane.

## How fast

🟢 marks the best result in each row.

| Median on a GitHub-hosted Windows machine without a GPU | SonicTerm 1.6.6 | Windows Terminal | WezTerm | Rio |
| --- | ---: | ---: | ---: | ---: |
| Start to program running | 🟢 **146 ms** | 279 ms | 241 ms | 253 ms |
| Plain text output | 🟢 **162 MiB/s** | 157 MiB/s | 5.0 MiB/s | 99 MiB/s |
| Colored output | 🟢 **78 MiB/s** | 63 MiB/s | 6.0 MiB/s | 45 MiB/s |
| Full-screen output | 🟢 **151 MiB/s** | 126 MiB/s | 20 MiB/s | 87 MiB/s |
| CPU per MiB of output | 🟢 **7.6 ms** | 12.9 ms | 377 ms | 29.0 ms |
| CPU while idle | 🟢 **0%** | 3.4% | 5.5% | 0.6% |
| Reply to a program, p50 | 0.15 ms | 0.14 ms | 🟢 **0.13 ms** | 0.24 ms |
| Memory after 80 MiB of output | 🟢 **23.9 MiB** | 24.9 MiB | 449 MiB | 364 MiB |
| Peak memory | 🟢 **25.1 MiB** | 26.4 MiB | 450 MiB | 372 MiB |

| Median on a GitHub-hosted Mac | SonicTerm 1.6.6 | Ghostty | Alacritty | WezTerm |
| --- | ---: | ---: | ---: | ---: |
| Plain text output | 🟢 **87 MiB/s** | 64 MiB/s | 48 MiB/s | 21 MiB/s |
| Colored output | 🟢 **82 MiB/s** | 64 MiB/s | 49 MiB/s | 30 MiB/s |
| Full-screen output | 🟢 **77 MiB/s** | 66 MiB/s | 50 MiB/s | 12 MiB/s |
| CPU per MiB of output | 🟢 **22.2 ms** | 31.7 ms | 31.5 ms | 73.4 ms |
| CPU while idle | 1.1% | 🟢 **0.4%** | 0.6% | 1.1% |
| Reply to a program, p50 | 🟢 **0.17 ms** | 0.20 ms | 0.29 ms | 23.3 ms |
| Start to program running | 🟢 **332 ms** | 493 ms | 409 ms | 338 ms |
| Memory after 80 MiB of output | 46 MiB | 🟢 **44 MiB** | 54 MiB | 75 MiB |
| Peak memory | 🟢 **47 MiB** | 62 MiB | 55 MiB | 85 MiB |

Same bytes, grid, font and rounds for every terminal on a machine. The Windows machine has no GPU, so its numbers do not show how a terminal does with one. The full tables, every row SonicTerm does not win and how it was measured are on the [Performance](wiki/Performance-History.md) page.

## A closer look

<table>
  <tr>
    <td width="50%"><a href="assets/screenshots/split-panes.png"><img src="assets/screenshots/split-panes.png" alt="SonicTerm with Claude Code, a Copilot review and btop in three split panes" width="100%"/></a><br/><sub><b>Split panes</b> — an agent, a reviewer and btop, each with its own PTY.</sub></td>
    <td width="50%"><a href="assets/screenshots/command-palette.png"><img src="assets/screenshots/command-palette.png" alt="SonicTerm command palette with recent commands first, then commands grouped under small headings, each with its shortcut at the right" width="100%"/></a><br/><sub><b>Command palette</b> — every action, with the shortcut your keymap binds.</sub></td>
  </tr>
  <tr>
    <td width="50%"><a href="assets/screenshots/themes.png"><img src="assets/screenshots/themes.png" alt="The same Rust source in SonicTerm under Tokyo Night, Catppuccin Mocha, Gruvbox Dark Hard and Nord" width="100%"/></a><br/><sub><b>Thirteen themes</b> — preview each live; every window repaints at once.</sub></td>
    <td width="50%"><a href="assets/screenshots/tab-drag-demo.gif"><img src="assets/screenshots/tab-drag-demo.gif" alt="SonicTerm tab drag demo" width="100%"/></a><br/><sub><b>Drag tabs between windows</b> — the shell moves with the tab, never restarts.</sub></td>
  </tr>
  <tr>
    <td width="50%"><a href="assets/screenshots/read-only-search.png"><img src="assets/screenshots/read-only-search.png" alt="SonicTerm in READONLY mode, searching a source file with highlighted matches" width="100%"/></a><br/><sub><b>READONLY search</b> — dig through scrollback without typing into the shell.</sub></td>
    <td width="50%"><a href="assets/screenshots/file-detection.png"><img src="assets/screenshots/file-detection.png" alt="SonicTerm detecting an underlined file path and previewing its resolved absolute path" width="100%"/></a><br/><sub><b>Clickable paths</b> — hold <kbd>Cmd</kbd> to preview, click to reveal, never to run.</sub></td>
  </tr>
  <tr>
    <td width="50%"><a href="assets/screenshots/status-line.png"><img src="assets/screenshots/status-line.png" alt="SonicTerm status line above tmux panes" width="100%"/></a><br/><sub><b>Status line</b> — what only the terminal knows: modes, frame time, memory, scroll position. Turn it on with <b>Toggle Status Line</b>.</sub></td>
    <td width="50%"><a href="assets/screenshots/broadcast-input.gif"><img src="assets/screenshots/broadcast-input.gif" alt="SonicTerm broadcast input demo" width="100%"/></a><br/><sub><b>Broadcast input</b> — type once in every pane of a tab, with <kbd>Cmd</kbd>+<kbd>Shift</kbd>+<kbd>B</kbd> (<kbd>Alt</kbd>+<kbd>Shift</kbd>+<kbd>B</kbd> on Windows and Linux).</sub></td>
  </tr>
</table>

<p align="center">
  <a href="assets/screenshots/inline-images.png"><img src="assets/screenshots/inline-images.png" alt="SonicTerm showing its icon, a heatmap of its own commits by hour and a weekly-commits chart side by side as inline kitty images, each at its own pixel size"/></a>
  <br/>
  <sub><b>Real images, inline</b> — each drawn at its own pixel size, right in the scrollback next to the command that made them.</sub>
</p>

## Get started

Download the [latest release](https://github.com/D0n9X1n/SonicTerm/releases/latest) for your platform and open it. Everything SonicTerm keeps lives under `~/.sonicterm`; see [Usage](wiki/Usage.md) to make it your default terminal.

<details>
<summary><b>Draw Claude Code's diagrams like the screenshot</b></summary>

[mermaid-tty](https://github.com/D0n9X1n/mermaid-tty) draws the Mermaid blocks Claude Code writes as diagrams in the terminal. Split panes with <kbd>Cmd</kbd>+<kbd>D</kbd> and <kbd>Cmd</kbd>+<kbd>Shift</kbd>+<kbd>D</kbd> (<kbd>Alt</kbd> on Windows and Linux) and start an agent in each.

```sh
claude plugin marketplace add D0n9X1n/mermaid-tty
claude plugin install mermaid-tty@mermaid-tty
```

Inside tmux, add `set -g allow-passthrough on` and start Claude Code with mermaid-tty's `bin/claude-tmux.py` launcher, which forwards its images through tmux to SonicTerm.

</details>

## Documentation

[Usage](wiki/Usage.md) · [Performance](wiki/Performance-History.md) · [Configuration](wiki/Configuration.md) · [Keybindings](wiki/Keybindings.md) · [Themes](wiki/Themes.md) · [Multiplexers](wiki/Terminal-Multiplexers.md) · [MCP server](wiki/MCP-Server.md) · [Logging](wiki/Logging.md) · [Packaging](wiki/Packaging.md) — also in [简体中文](wiki/Home-zh-CN.md).

## Thanks, WezTerm

SonicTerm uses [WezTerm](https://github.com/wezterm/wezterm) as its reference for terminal semantics, font behavior, keymap conventions and rendering edge cases, and absorbs that proven behavior into its own crates. WezTerm is MIT-licensed; the license for absorbed custom-glyph code is kept at `crates/sonicterm-block-glyph/LICENSE-WEZTERM`.

## License

[MIT](LICENSE)
