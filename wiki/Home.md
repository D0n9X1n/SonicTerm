# SonicTerm Wiki

[简体中文](Home-zh-CN)

SonicTerm is a native, GPU-accelerated terminal for macOS, Windows, and Linux.
**Start with [Usage](Usage)** to install it and learn everyday actions.

### User guide

- [Usage](Usage) — install, open tabs, split panes, detect file references in terminal messages, and select text
- [Terminal Multiplexers](Terminal-Multiplexers) — set up tmux, rmux, GNU screen and Zellij so links, paths, keys and the clipboard work
- [Configuration](Configuration) — change defaults in `~/.sonicterm/sonicterm.toml`, reload, and save
- [Keybindings](Keybindings) — find a shortcut or write a binding
- [Themes](Themes) — choose or create a color palette
- [Logging](Logging) — find logs, investigate a problem, and prepare a bug report
- [Memory](Memory) — understand resource limits and retained-memory reports
- [Performance](Performance-History) — see how SonicTerm compares with other terminals
- [MCP Server](MCP-Server) — turn on the agent control server and connect Claude Code or Copilot CLI

### How SonicTerm works

Read [Architecture](Architecture) for the map, then
[From Keypress to Pixel](From-Keypress-to-Pixel) for one `A`'s round trip.
Use the references below for a particular subsystem.

- [Architecture](Architecture) — system shape and crate boundaries
- [From Keypress to Pixel](From-Keypress-to-Pixel) — input, child output, grid, glyph, and pixel
- [Runtime Lifecycle](Runtime-Lifecycle) — startup, ownership changes, tab transfers, and shutdown
- [Terminal IO and VT](Terminal-IO-and-VT) — PTYs, parser protocols, shell integration, and grid rules
- [OSC Support](OSC-Support) — every OSC WezTerm, Ghostty or kitty implements, and what SonicTerm does with it
- [Rendering Modes](Rendering-Modes) — adapter selection and frame pacing
- [Rendering and Fonts](Rendering-and-Fonts) — typography, atlases, GPU/CPU drawing, and damage
- [Platform Integration](Platform-Integration) — AppKit, Win32, X11, and Wayland boundaries
- [Architecture Internals](Architecture-Internals) — correctness, accounting, and lifetime invariants
- [Crate Reference](Crate-Reference) — all 24 crates, their interfaces, and dependencies

### Build and contribute

- [Packaging](Packaging) — build local packages and inspect their layouts
- [Development and Release](Development-and-Release) — the local gate table, coverage evidence, and the index of development pages
- [Repository and Toolchain](Repository-and-Toolchain) — layout, toolchain, build entry points, code conventions, and native dependencies
- [Local Gate](Local-Gate) — how the gate runner executes each step
- [CI and Coverage](CI-and-Coverage) — pull-request and `main` CI, gate blind spots, and the workflow supply chain
- [Release Process](Release-Process) — tag-driven releases, published assets, and resolved-issue provenance
- [Wiki Publication](Wiki-Publication) — wiki source rules and publication after every merge
- [Code Ownership](Code-Ownership) — the platform area of each path, and how agents claim work
- [Home](Home) — return to this index
