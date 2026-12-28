# sonicterm-engine

## Purpose
Small engine seam for font-facing data that is not terminal state.
Today it exposes `FontStack` and `CellMetricsPx` while the font pipeline
continues moving into Sonic-owned crates.

Terminal parsing and grid state live in `sonicterm-vt` and
`sonicterm-grid`, not here.

## Key files
- `fontstack.rs` - font stack selection and cell metrics. Each stack memoizes its four
  bold/italic faces until the shared configuration's `face_epoch` moves; clones and
  `with_font_size` views keep their own memo against that one epoch.
- `fontstack_weight.rs` - checked monochrome weight coverage transforms, privately re-used by the stack.
- `fontstack_tests_frame_fixture_tests.rs` - test-only gated fallback fixtures and frame-shaping tests.
- `lib.rs` - public re-exports.

## Local gate
```bash
cargo build -p sonicterm-engine
```

## Guardrails
- Do not grow this into a second app core; keep it focused on engine seams.
- Prefer moving stable contracts into `sonicterm-types` when multiple
  crates need them.
- Do not depend on vendor font modules; use Sonic-owned font crates.
- Preserve configured packaged font directories alongside native discovery; every
  package relies on the bundled Symbols Nerd Font Mono loading from them without
  installation, ahead of system fallback. The text face is the platform default
  (`config::DEFAULT_MONOSPACE_FAMILIES`), and a missing configured family falls back to it.
- `FontChoice` carries the user's `[font]` family, fallbacks and features to every stack. A family
  name converts to one, so code that needs no additions passes the name alone. Listed fallbacks
  come before the built-in chain, except that a missing primary takes the platform face first.

## Cross-references
- Consumes: `sonicterm-font-config`, `sonicterm-font`, `sonicterm-text`,
  `sonicterm-types`.
- Consumed by: `sonicterm-gpu`, `sonicterm-linux`.
