# sonicterm-cfg

## Purpose
Configuration, themes, keymaps, bundled/user asset lookup,
and target safety. This crate is the only place that should parse
`sonicterm.toml`, theme TOML, keymap TOML, and clickable URI/path text.

## Key files
- `config.rs` - user config schema, defaults, load/fallback behavior; private siblings
  `config_persist.rs`, `config_status_save.rs`, and `config_template.rs` own atomic persistence,
  comment-preserving status-list edits, and the starter template.
- `tab_icons.rs` - raw icon override validation, normalized-key collision checks, and per-entry warnings.
- `theme.rs` - theme schema and named/path loading; `theme_choice.rs` - the `theme` key's plain and
  light/dark forms.
- `keymap.rs` - keymap schema and action binding resolution.
- `file_problem.rs` - how the three loaders read and parse a file, and the file, line and reason a
  failed load shows; never put the file's text in them.
- `assets.rs` - bundled and user asset directory lookup.
- `url_scan.rs` / `url_open.rs` - typed URL/path detection and safe URI-open policy;
  `url_open/windows.rs`, `url_open/macos.rs`, and `url_open/linux.rs` (every Unix
  except macOS) hold each OS's dispatch.
- `launch_url.rs` - `ssh:`/`x-man-page:` link grammar: split, decode each component
  once, validate, then build the fixed client argv. Rejections carry no link text.

## Local gate
```bash
cargo test -p sonicterm-cfg
```

## Guardrails
- Startup may fall back to defaults, but an explicit reload should surface
  parse errors clearly instead of silently accepting bad config.
- Preserve unknown/future TOML keys when possible.
- Theme/keymap loading must check both bundled assets and user override
  directories under `~/.sonicterm/`.
- URI/path handling is security-sensitive. Preserve `Uri`, `PathCandidate`, and
  `BareName` provenance; contextual candidate lookup stays separate from explicit
  scanning, spaced-candidate enumeration stays bounded, and filesystem targets
  must never enter the URI opener. `url_open::validate` enforces that by refusing
  every `file:` URI; detection in `url_scan` checks its own scheme list, which
  still recognises `file://` for classification.
- Path and URL detection is one component for every operating system: a Windows
  pane can show POSIX paths, for example from a WSL shell. Keep both `PathStyle`
  grammars in `url_scan.rs` free of OS gates and tested on every host;
  `PathStyle::native()` is the only read of the build target there. Opening is
  the per-OS part, in `url_open/{macos,linux,windows}.rs`.

## Cross-references
- Consumed by: `sonicterm-app`, `sonicterm-mac`, `sonicterm-windows`,
  `sonicterm-linux`, `sonicterm-ui`, `sonicterm-gpu`, `sonicterm-block-glyph`.
