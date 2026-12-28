# sonicterm-types

## Purpose
Zero-dependency contracts shared across crates: cells, geometry, actions,
glyph keys, window keys, hyperlink IDs, resource classes and teardown outcomes.

## Key files
- `cell.rs`, `geom.rs`, `glyph_key.rs`, `hyperlink_id.rs` - value types.
- `cluster_text.rs` - a cell's trailing zero-width characters: stored inline up to 22 UTF-8 bytes, on the heap beyond.
- `action.rs`, `window_key.rs` - input/action contracts.
- `open_script.rs`, `launch_request.rs` - launch contracts: script drafts, terminal and
  direct-command launches, and the typed pane exit status.
- `process_name.rs` - executable-name normalization shared by process probes and tab-icon overrides.
- `resource.rs`, `resource_delivery.rs`, `lifecycle.rs` - governor value types, admission refusals, and
  cancellation and reaping outcomes with the native-worker seam.
- `lib.rs` - crate-level exports.

## Local gate
```bash
cargo test -p sonicterm-types
```

## Guardrails
- `UploadStaging`'s coverage figure is the in-sync ceiling; the staging buffer follows the shared release rule after each wgpu sync and is released on a covered-window trim.
- `Cell` stays at 24 bytes. Append a mark with `Cell::push_extra`, and price rare attributes with
  `Cell::rare_heap_bytes`, which counts cluster text only when it is outside the box.
- Keep this crate dependency-light and backend-free.
- Public API changes require a manual review of the cross-crate boundary in
  `Architecture-Internals` and updates to affected crate/user documentation.
  No snapshot, script, or CI job records or diffs the public API.
- Prefer small value types over leaking app, renderer, or platform types.

## Cross-references
- Consumed by: nearly every SonicTerm crate.
