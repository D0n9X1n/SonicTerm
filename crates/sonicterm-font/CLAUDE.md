# sonicterm-font

## Purpose
Sonic-owned font stack: font database, platform locators, parsing,
HarfBuzz shaping, FreeType rasterization, color glyph handling, and cache
keys. New font behavior should land here instead of depending on
`vendor/` or WezTerm font paths.

## Key files
- `db.rs` - font database and family/style lookup.
- `locator/` - CoreText, GDI, and Fontconfig locators.
- `shaper/harfbuzz.rs` - shaping boundary. A result with one glyph per printable ASCII byte skips the
  cluster maps; the glyphs decide that, never the text, since ASCII can form ligatures.
- `rasterizer/` - FreeType, HarfBuzz, and COLR raster support.
- `parser.rs`, `rangeset.rs`, `units.rs`, `color.rs` - shared font helpers.
- `loaded_font.rs` - loaded-face shaping, fallback adoption and rasterizer lookup;
  `font_resolution.rs` resolves configured chains and style/size faces.
- `fcwrap.rs`, `ftwrap.rs`, `hbwrap.rs` - FFI-safe wrappers. FreeType face names,
  metrics and library/stream operations live in private `ftwrap_names.rs`,
  `ftwrap_metrics.rs` and `ftwrap_library.rs`; `hbwrap_paint.rs` owns paint callbacks and
  `hbwrap_extents.rs` the bounded glyph sizes `Font::shape` places marks by.
- `rasterizer/freetype_surface.rs` - COLR recording bounds, clip boxes and Cairo replay.
- `font_bytes.rs` - one shared, immutable buffer per generation of an on-disk font whose face
  lists `SVG `, `COLR` or `hvgl`; its FreeType memory streams and HarfBuzz blobs hold it.
  Ordinary fonts keep FreeType's callback stream; a HarfBuzz blob takes the shared buffer of any font.
  Share bytes, never faces. On macOS and Windows a file of at least 1 MiB is mapped
  (`FontBuffer::Mapped`); every other buffer is on the heap.

## Local gate
```bash
cargo build -p sonicterm-font
```

## Guardrails
- Cache keys must include family, size, weight, style, stretch, and glyph
  variation data that affects output.
- Keep platform discovery behind `locator/`; callers should not branch on
  CoreText/GDI/Fontconfig details.
- Do not introduce direct dependencies on vendor font modules.
- Map only bytes nothing can change. Windows maps only an installed font, through a
  handle that refuses writers but not a rename or delete. macOS maps a font on a volume mounted read-only, or a private, unlinked copy-on-write
  clone of any other. A path under `/System` proves nothing. Truncating a mapped file kills the process, so never map a user's font in place; when it
  cannot be cloned, read it.
- `FontConfiguration::face_epoch` moves whenever `fonts` is cleared:
  `config_changed` bumps it right after the clear and before the fallible reload,
  and `change_scaling` beside its clear. A fallback merge extends a face in place
  and never bumps it. Any new writer that clears or replaces `fonts` must bump it.

## Cross-references
- Consumes: `sonicterm-font-config`, `sonicterm-fontconfig`,
  `sonicterm-freetype`, `sonicterm-harfbuzz`.
- Consumed by: `sonicterm-engine`.
