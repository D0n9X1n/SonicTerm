# sonicterm-text

## Purpose
Text shaping data and glyph cache support for rendering. It owns the shaping
run model, row glyph caching, and glyph atlas data consumed by the GPU renderer.
It holds no shape-result cache.

## Key files
- `shape.rs` - the ASCII fast-path predicate (generic over owned or borrowed cells), `RunStyle` and `ShapedGlyph`.
- `glyph_atlas.rs` - atlas pages and glyph placement.
- `glyph_atlas_pixels.rs` - tile insertion: owned `RasterTile`s and borrowed BGRA image pixels
  share one row copy; the borrowed insert refuses a wrong-length slice before reserving a slot.
- `row_glyph_cache.rs` - content-keyed row glyph cache: position-free records, pins, staged slots, quotas and budgets.
- `face_content.rs` - a face's content identity: the namespaced SHA-256 of the bytes it was loaded from.
- `recording_image.rs` - the runner image each platform's helper rows were recorded on, and
  the drift policy for a host on another image.
- `start_size_inputs.rs` - atlas sizing policy and raster-refusal accounting;
  `start_size_inputs_recorded.rs` holds the unchanged working-set rows and provenance checks.
- `lib.rs` - public exports.

## Local gate
```bash
cargo build -p sonicterm-text
```

## Guardrails
- `RowGlyphCache::release_all` frees every pane record and the tables but keeps the hasher, budgets and frame clock, so the same row keeps its content key after a release.
- Cache keys must account for font identity, size, weight, style, DPI, and
  glyph variants that change output.
- Avoid atlas allocation or eviction surprises on the hottest draw path.
- `RowGlyphCache` keys rows by content (SipHash with per-cache random keys; 0
  marks an empty slot), stores position-free `RowGlyph` records, and holds every
  public mutation within its two budgets: payload (448 MiB) by refusing
  admission, tracking (64 MiB) by leaving a pane untracked. A pane holds at most
  `4 × rows` entries and `4 × rows × cols` cells of payload; eviction removes only
  that pane's unpinned rows, oldest first, to three quarters of each quota.
  Payload is measured by `cached_row_payload_bytes` after shrinking, and every
  running sum and report uses that one function.
- UV-bearing caches use `GlyphAtlas::identity()`, not the resettable eviction
  counter, and still clear promptly when their owning seam changes.
- `GlyphAtlas::shrink_to` empties a grown growable atlas to a smaller power of two (at or above
  `MIN_ATLAS_DIM`), replacing the pixel buffer so its capacity falls, and keeps the growth and
  eviction counts, the eviction permission, `ever_evicted` and the cap.
- Pixels live in `buffer::AtlasPixels`: from 1 MiB on macOS an anonymous `memmap2` mapping,
  unmapped when dropped (the system allocator keeps a freed large block's pages in the
  footprint), else a vector. Growth and shrink each replace the buffer.
- A `GlyphAtlas::growable` atlas doubles up to its maximum before it evicts;
  `new` and `default_size` stay fixed. `grow_to` accepts only the policy's
  next doubling and refuses anything else without changing the atlas. Growth
  copies resident tiles, keeps their positions, recomputes UVs, queues one
  typed re-upload rect per tile, advances the identity and counts one growth
  that a reset does not clear; it never rasterizes again.
  `retained_amount().bytes` is the pixel capacity plus the dirty list's
  capacity. Pixels move only with growth and shrink; the dirty list grows with inserts
  and a drain shrinks it to 64 rects once it exceeds 1,024, so even a fixed
  atlas's figure varies. A test bounding memory must assert the term it means.
- `START_ATLAS_DIM_1X` is 1024 and `START_ATLAS_DIM_2X` is 512, each equal to
  `start_size_inputs::ruled_start` over `START_SIZE_INPUTS` at its scale; a unit
  test checks the equality, because `validate_table_start` accepts the maximum
  unconditionally. At `PERF_SCALE` (1) every row sizes the start; elsewhere only
  rows `decides_start` admits (not `Helper`) do, and helper rows only bound growth:
  one incomplete or not fitting selects the maximum. The working-set step and its
  fallback check helpers through `helper_bound` (start at 1x, maximum at 2x). Warm spares start at `MIN_ATLAS_DIM`. The table holds 64 CI
  rows, each with its `Provenance` (run, attempt, measured SHA, side, pull
  request, set and origin): 32 perf-end rows from a Performance comparison's
  base side, 8 helper rows and 24 Windows real-renderer rows, kept apart by
  `source`. `check_provenance` holds each source's rows to one run, attempt and
  commit; helper and real-renderer rows come from a `push` run on `main` or a
  `pull_request` run for the change to the working set, which names its PR.
  Record the actual checkout SHA, including a PR merge ref, and verify its tree
  corresponds to the reviewed change. To re-record, copy the `glyph_atlas_working_set` lines of one
  run with their job ids and log lines; the working-set step prints every row
  before it fails once, and its drift check is exact on the image the rows were recorded on
  (`recording_image::RECORDING_IMAGES`: runner image, `ImageVersion` and `RUNNER_ARCH` per
  platform; a host matches on `ImageVersion` and case-insensitive `RUNNER_ARCH`). On CI it is
  exact on any image: a difference fails with "re-record the helper rows on <host image>" and
  names the recording image, while identical rows on another image pass with a note. Off CI
  another image prints differences as advisory. Completeness, unapproved raster failures and the
  live fit stay mandatory everywhere. Re-recording also updates the image. `SIZING_ORACLE_COMPLETE` is true; `ruled_start` still refuses a
  scale missing any `required_inputs` row, and a row with nonzero
  `incomplete_glyphs` always selects 2048. Changing a start constant means new
  rows and the rule's new answer, never an edited constant alone. `RASTER_EXCEPTIONS` (empty) exempts a raster
  failure only by exact platform, role, face content (`face_content`: the
  namespaced SHA-256 of the face's bytes, never its file name) and index, glyph
  id, style and strike, with a reviewed reason; `incomplete_glyphs` counts unresolved
  characters, oversize required tiles and unapproved raster failures.
- Eviction is what keeps the index bounded. With eviction disabled the index
  still stops growing, because a full atlas stops admitting — memory looks
  flat while every later glyph goes missing. Assert that eviction ran, not
  only that memory stayed bounded.
- Keep shaping/raster behavior aligned with `sonicterm-font`; do not add
  vendor font dependencies.

## Cross-references
- Consumes: `sonicterm-types` plus external headless text/image utilities.
- Consumed by: `sonicterm-engine`, `sonicterm-gpu`, `sonicterm-app`.
