# sonicterm-gpu

## Purpose
`core::GpuRenderer` assembles borrowed `FramePane` snapshots and explicit UI state
into quads and glyph batches. Its private presenter dispatches wgpu or Windows
GDI presentation.

## Key files
- `core.rs` - renderer owner and compatibility exports; private `core_*` siblings hold its
  constructors, settings, surface, row emission and frame lifecycle methods.
- `core_assemble.rs` - CPU assembly coordinator, scratch lease, retry decisions and receipts;
  `core_assemble_*` phases emit in the same painter order through borrowed `core_assembly_context`.
- `core_source.rs` - test-only complete renderer source corpus for structural contracts;
  extracted phases remain in the device-gate reachability graph. Every `core_*` part `core.rs`
  declares belongs in it; a contract test fails on a missing one.
- `core_pane_colors.rs` - a pane's colors: the theme under the program's OSC overrides and DECSCNM swap, one resolver
  for cells, fills, decorations, cursor and selection, and the frame key's color digest.
- `atlas_lifecycle.rs` - private atlas reset, promotion/demotion, gated upload rebuild and retry settlement.
- `device_errors.rs` - per-device wgpu error and loss state, the GPU-work gate,
  the frame-outcome decision, and the test fault kinds.
- `frame_plan.rs` - owned metadata-only key, mode, damage, clips, viewport slots, and revision expectations; damage is classified per changed identity field; `Partial` mode and per-pane emitted rows. `frame_plan_scroll.rs` decides when a pane that scrolled with live output repaints alone; anything it cannot prove safe is a full change. `frame_plan_software.rs` says which plans the Windows CPU presenter may bound (edited rows, scrolled panes, the cursor and composed text that is the only overlay, by the hardware path's damage and row rules) and the area of its retained buffer they rewrite.
- `completeness.rs` - the perf-end glyph completeness certificate: stored at each presented `Full` frame with its scene (`FrameKey::scene`, the key without dirt fields) and atlas stamp, extended by same-scene frames (so the counts are an upper bound after partial updates), read by `GpuRenderer::completeness_checkpoint` only while scene and atlas still match.
- `row_ink.rs` - per-row ink records of the presented frame, valid only for the absolute row and content stamp they were drawn from; a partial plan emits by them.
- `present.rs` - the presentation seam: the wgpu and Windows GDI presenters and the typed `PresentOutcome`.
- `software_frame.rs` - co-located CPU pixel loops, sampling, blending and shared color encoding; flat sibling pixel tests.
- `software_windows.rs` - Windows-only HWND/HDC presentation of the rows a validated borrowed frame changed.
- `software_exposure.rs` - Windows-only: whether a window was uncovered since its last complete transfer, read by a subclass before winit validates the update region.
- `recovery.rs`, `recovery_context.rs`, `rebind.rs` - pure recovery coordinator, owned context negotiation, and same-callback renderer rebind driven by the App.
- `quad.rs` - the quad instance: cursor, selection, underline, pane border, and UI quads.
- `wezterm_pipeline.rs` - production glyph and geometry presentation via the shared atlas.
- `atlas_upload.rs` - glyph and image atlas uploads: painted tiles on a device with mapped uploads, queue writes elsewhere.
- `mapped_upload.rs` - uploads that record no copy, for Apple silicon Macs: the per-window vertex ring, buffers created with their contents, and the pass that paints tiles into an atlas.
- `wezterm_pipeline_buffers.rs` - present buffer creation, growth, shrink, upload slices and ledger records.
- `graphics_ledger.rs` - per-renderer requested GPU bytes by class (surface x drawable count, frame texture, both atlas textures, present buffers, the mapped vertex ring included); requests, not residency.
- `row_quad_cache.rs` - row background/quad caching.
- `row_runs.rs` - a row's visible cells cut into bold/italic style runs as borrowed slices, and the one text-and-column materializer the emitter calls only for a run it shapes; the doc-hidden `__row_shape_runs` test inspector reuses both.
- `chrome_text.rs`, `cursor.rs`, `color.rs` - UI text/cursor/color helpers; prepared chrome runs share shaping between field geometry and glyph emission.
- `field_geometry.rs` - clipped query caret/selection geometry and hit testing bound to the last presented field.
- `tab_title_font.rs` - device-free tab-title font state (stack, raster size, width key) that `set_font`, the scale rebuild and `measure_tab_widths` share.
- `frame_scratch.rs` - renderer-owned per-frame draw vectors; a pass leases them after its unchanged and no-op exits, the lease or presentation restores them on every exit, and every restoration clears each vector and holds it within its cap; only a completed assembly also shrinks by the vertex-scratch rule and drops column-edge slots above its peak, so a failed or retried frame keeps its warm capacity.
- `caption_buttons.rs` - the self-drawn Windows caption buttons as stroke rectangles on whole pixels.
- `chrome_cache.rs` - device-free tab-title (64 slots by position), search-overlay and status line strip run (32 slots) and UI palette caches; `chrome_cache_seam.rs` is the hidden integration-test seam over them.

## Local gate
```bash
cargo build -p sonicterm-gpu
```

## Guardrails
- `trim_for_occlusion` releases only what the next frame rebuilds, inside the device gate. It may shrink a glyph atlas that grew past `start_dim` for the current scale (`shrink_glyph_atlas_to_start`), only between attempts and with no atlas retry or growth timing pending; it never changes the retry, its eviction mode or the counters. `trim_idle_frame_texture` is the texture-only idle trim: it releases only the retained frame texture through the shared, gated and idempotent `release_frame_texture`, clears the frame key, and keeps the atlas and every cache. A trimmed frame texture is restored by `ensure_frame_texture`, the first step of the wgpu present, and every other texture install clears the mark.
- `core.rs` is a hot file; keep changes narrow.
- CPU composition stays in `software_frame`, compiled for Windows and every host's
  unit tests; its shared color encoding also compiles on every host. Keep pixel loops and
  their color math together for non-LTO builds, with no native imports or unsafe code. Preserve pixel assertions and
  tolerances, including the headless wgpu comparisons. Only the Windows bridge
  receives a borrowed `BgraFrame`; non-Windows production has no CPU presenter.
- Production consumes `FramePlan` decisions once; keep grids, UI controllers, native handles, and copied rows out of the plan.
- Native assembly, source release and presentation happen in one `render_snapshot_releasing` call. Assembly never reaches the device or a presenter. `render_releasing` remains available for borrowed live inputs.
- The renderer clears no grid dirt. `Presented` issues metadata `AckReceipt`s; the App validates tickets immediately and the owning producer clears eligible dirt separately. The `render_with_outcome` compatibility wrapper applies receipts through its borrowed grids. Retry and failure paths issue none.
- Only `PresentOutcome::Presented` acknowledges a plan. A stopped device is always
  `RenderingUnavailable`, never a surface retry or a presented frame; `render`
  keeps its `Result<()>` by mapping the outcome.
- Preserve per-cell foreground/background, inverse, underline, and 256-color
  semantics when moving data through the renderer.
- A concealed (`HIDDEN`) cell shows only its background: `visible_cells`, `underline_key` and `bar_key`
  leave it out, and every presenter and the row cache draw from their results.
- Row glyph cache reads and writes use the atlas content identity; eviction
  counts remain diagnostic and must not become UV-bearing cache keys. Settling an
  atlas retry keeps the rows it admitted and drops only the preedit cache.
- The row glyph cache is keyed by content, never by absolute row, slot, origin,
  surface or selection. Hit and miss both project position-free records through
  `project_cached_row`, in the order cell origin, raster offset, shaping offset,
  marker fit, snap, NDC. Admit only complete rows: an atlas refusal (read before
  `drawable_or_tofu`), an empty block, a failed shaping run or a missing shaper
  or rasterizer keeps the row out. Software block rows are revalidated per
  position. Call `begin_frame` once per assembly pass, pin every emitted key with
  the committed slots before the first admission, stage slot keys, and commit
  them only through `settle_retained_frame` on `Presented`; every `Err` exit
  discards the stage. Nothing drops a glyph row for dirt; only the quad cache does.
- Only the glyph atlas is built growable (`start_dim`: 1024 at scale 1, 512
  above 1.5, 256 for a warm spare; then doubling to 2048);
  the promoted image atlas stays fixed. A growth-only stamp change retries
  through `retry_after_glyph_atlas_growth`, reached only from the retry arm
  after `lend`, and never resets the atlas or disables eviction.
- Multi-row hover fragments share one frame-key identity and one underline pass.
  Active recolor salts only the intersecting row cache key; hint-only fragments
  reuse ordinary glyph rows, and offscreen or out-of-column spans emit nothing.
- Drop `wgpu::SurfaceTexture` before reconfiguring the surface after a
  suboptimal frame.
- The renderer's retained figures are reported per window and summed across
  the process. A per-window buffer that is never released shows as a
  staircase across window open/close, which is what the churn baseline
  measures; keep new renderer-owned allocations reported through
  `retained_amounts` so they stay visible there. The frame scratch and the chrome
  caches report as the `frame_scratch` and `chrome_cache` parts.
- A face replacement that can keep a title key (`adopt_font_stacks`,
  `rebuild_for_sf`, `clear_shape_cache`) clears both chrome run caches beside the
  row-cache invalidation; an applied fallback generation empties the chrome-run
  cache through `FontApplyTargets.chrome_runs`, and titles miss by their epoch.
- Every new GPU resource the renderer owns records its request in the graphics ledger where it is
  created, rebuilt or trimmed, and every `surface.configure` is followed by
  `record_surface_request`; the renderer's drop releases the whole ledger.
- On a device with `mapped_upload::supported`, an ordinary frame records no copy command: one copy of any size
  makes the Metal driver keep a much larger memory pool. Give new vertex, index, uniform or texture data a mapped
  path beside its queue write, and never rewrite a buffer a frame in flight may read. Only a screenshot copies.
  `VertexRing` takes a buffer the GPU has finished with or creates one; it never waits. Report its size through
  `WeztermPipeline::submitted`.
- `retained_amounts()` answers about the instance you ask, and every instance
  reports the same atlas capacity. It cannot tell you whether the *previous*
  renderer was released — comparing it across open/close cycles compares a
  constant to itself. `live_renderer_count()` is the reading a leak moves; it
  is what the churn baseline asserts on, and its increment in `new` must stay
  paired with the decrement in `Drop`.
- Upgrade `wgpu` and the `sonicterm-font`/`sonicterm-text` glyph stack as a
  tested set, not one at a time.
- Production instance creation honors `WGPU_BACKEND`; Linux package smokes force
  Vulkan/lavapipe and require a native presentation after the PTY marker arrives.
- Retain packaged font directories across live font reloads; dropping them can
  make a fresh Linux install resolve a different or missing face.
- GPU work runs only through the device gate, while the device is `Usable`.
  Production code pushes no error scopes, never polls the device or instance,
  and uses no render bundles or `wgpu::util` buffer-init helpers: wgpu treats
  poll and bundle errors as fatal, and `create_buffer_init` panics on an
  invalid buffer. Only the test fault hook scopes; it and `retire_cpu_device`, whose device has nothing
  behind it, poll.
- A Windows window the CPU draws on a host without a GPU has wgpu's no-op device (`cpu_device.rs`). Configure a
  surface only through `configure_surface`, which skips it there, and never read pixels back from that device.

## Cross-references
- Consumes: `sonicterm-render-model`, `sonicterm-text`, `sonicterm-types`,
  `sonicterm-engine`, `sonicterm-block-glyph`. Terminal-grid, config/theme, and
  UI-state types are reached only through `render_model::boundary::{grid, cfg, ui}`
  — the renderer no longer depends on `sonicterm-cfg`/`sonicterm-ui`/`sonicterm-grid`
  directly, so `render-model` is the single declared vt/grid -> gpu and ui -> gpu seam.
- Consumed by: `sonicterm-app`.
