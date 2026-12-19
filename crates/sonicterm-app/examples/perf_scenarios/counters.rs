//! Per-phase frame and lock counters in `result.json`'s contract shape.
//!
//! The contract types, the delta and the serializer compile in every build. Only the code
//! that reads the App's counter API sits behind `perf-counters`, so this harness also builds
//! against a tree whose App has no counters; such a run reports `"unsupported"`.
#![cfg_attr(not(feature = "perf-counters"), allow(dead_code))]

use std::collections::BTreeMap;

use serde::{Serialize, Serializer};
use serde_json::{json, Map, Value};

use crate::record::AtlasReading;

/// Whether a run's phases carry `frame_counters`: the top-level `"frame_counters"` value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CountersMode {
    /// Built without `perf-counters`; the App has no counter API.
    Unsupported,
    /// Built with it, run without `--counters`.
    Off,
    /// `--counters`: every phase carries its counter delta.
    On,
}

impl CountersMode {
    /// The mode for a run that did or did not pass `--counters`, in this build.
    pub(crate) fn for_run(requested: bool) -> Self {
        match (cfg!(feature = "perf-counters"), requested) {
            (false, _) => Self::Unsupported,
            (true, false) => Self::Off,
            (true, true) => Self::On,
        }
    }

    /// The mode's name in `result.json` and `progress.json`.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Unsupported => "unsupported",
            Self::Off => "off",
            Self::On => "on",
        }
    }
}

impl Serialize for CountersMode {
    fn serialize<Format: Serializer>(
        &self,
        serializer: Format,
    ) -> Result<Format::Ok, Format::Error> {
        serializer.serialize_str(self.as_str())
    }
}

/// A contract section.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Section {
    Window,
    App,
    VtParser,
    Renderer,
}

impl Section {
    /// Every section, in the order the object lists them.
    pub(crate) const ALL: [Self; 4] = [Self::Window, Self::App, Self::VtParser, Self::Renderer];

    /// The section's key in a phase's `frame_counters` object.
    pub(crate) fn key(self) -> &'static str {
        match self {
            Self::Window => "window",
            Self::App => "app",
            Self::VtParser => "vt",
            Self::Renderer => "renderer",
        }
    }
}

/// A histogram's unit in the contract.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Unit {
    Millis,
    Micros,
    /// Microseconds on the decode buckets, 1 ms to 128 ms with a 7.999 ms bound.
    Decode,
}

impl Unit {
    /// The unit's name, as the counter API and the contract both spell it.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Millis => "ms",
            Self::Micros => "us",
            Self::Decode => "dus",
        }
    }

    /// The bucket upper bounds; one more bucket holds the overflow.
    pub(crate) fn bounds(self) -> &'static [u64] {
        match self {
            Self::Millis => &[4, 7, 9, 12, 17, 25, 34, 50, 100],
            Self::Micros => &[10, 50, 100, 500, 1_000, 5_000],
            Self::Decode => &[1_000, 2_000, 4_000, 7_999, 16_000, 32_000, 64_000, 128_000],
        }
    }
}

/// What a contract field holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FieldKind {
    Count,
    Histogram(Unit),
}

/// One contract field: its section, contract name, kind and the counter API's name for it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct FieldSpec {
    pub(crate) section: Section,
    pub(crate) name: &'static str,
    pub(crate) kind: FieldKind,
    pub(crate) source: &'static str,
}

const fn count(section: Section, name: &'static str) -> FieldSpec {
    FieldSpec { section, name, kind: FieldKind::Count, source: name }
}

const fn histogram(
    section: Section,
    name: &'static str,
    unit: Unit,
    source: &'static str,
) -> FieldSpec {
    FieldSpec { section, name, kind: FieldKind::Histogram(unit), source }
}

/// Every contract field. Window and renderer fields come from window records, app and vt
/// fields from the App's record; a histogram's API name lacks the contract's unit suffix.
pub(crate) const FIELDS: &[FieldSpec] = &[
    count(Section::Window, "attempts"),
    count(Section::Window, "presented"),
    count(Section::Window, "cached"),
    count(Section::Window, "settled"),
    count(Section::Window, "retry"),
    count(Section::Window, "surface_retry"),
    count(Section::Window, "stopped"),
    count(Section::Window, "failed"),
    count(Section::Window, "snapshot_collections"),
    count(Section::Window, "snapshot_pending"),
    count(Section::Window, "snapshot_image_misses"),
    count(Section::Window, "contention_parser"),
    count(Section::Window, "contention_images"),
    count(Section::Window, "contention_budget_expired"),
    count(Section::Window, "miss_pane_0"),
    count(Section::Window, "miss_pane_1"),
    count(Section::Window, "miss_pane_2"),
    count(Section::Window, "miss_pane_3_plus"),
    count(Section::Window, "defer_timeout"),
    count(Section::Window, "defer_contention"),
    count(Section::Window, "defer_sync"),
    count(Section::Window, "defer_streaming"),
    count(Section::Window, "stream_clock_exempt"),
    count(Section::Window, "display_link_ticks"),
    count(Section::Window, "display_link_admissions"),
    count(Section::Window, "display_link_fallbacks"),
    count(Section::Window, "contention_retry_armed"),
    count(Section::Window, "dirt_ack_dropped"),
    count(Section::Window, "native_request_redraw"),
    count(Section::Window, "user_request_redraw"),
    count(Section::Window, "redraw_requested"),
    histogram(Section::Window, "present_interval_ms", Unit::Millis, "present_interval"),
    histogram(Section::Window, "handler_ms", Unit::Millis, "handler"),
    histogram(Section::Window, "flush_to_redraw_ms", Unit::Millis, "flush_to_redraw"),
    histogram(Section::Window, "parser_lock_wait_us", Unit::Micros, "parser_lock_wait"),
    count(Section::App, "wake_init"),
    count(Section::App, "wake_poll"),
    count(Section::App, "wake_wait_cancelled"),
    count(Section::App, "wake_resume_time"),
    count(Section::App, "wake_user"),
    count(Section::App, "ui_parser_locks"),
    count(Section::App, "fg_probe_calls"),
    count(Section::App, "fg_probe_panes"),
    count(Section::App, "fg_worker_probes"),
    count(Section::App, "fg_worker_panes"),
    count(Section::App, "fg_results_stale"),
    count(Section::App, "native_request_redraw_unregistered"),
    count(Section::App, "ui_guard_custody_ns"),
    count(Section::App, "ui_guard_custodies"),
    count(Section::App, "frame_dispatch_ns"),
    count(Section::App, "frame_dispatches"),
    count(Section::App, "frame_dispatch_failed_ns"),
    count(Section::App, "frame_dispatches_failed"),
    count(Section::App, "hover_lookups"),
    count(Section::App, "hover_detections"),
    count(Section::App, "hover_cache_hits"),
    count(Section::App, "hover_rows_read"),
    count(Section::App, "path_probes_submitted"),
    count(Section::App, "quick_select_rows_scanned"),
    count(Section::App, "search_query_edits"),
    count(Section::App, "search_edit_prepare_full_scans"),
    count(Section::App, "search_edit_prepare_stamp_checks"),
    count(Section::App, "search_edit_prepare_rebased_matches"),
    count(Section::App, "search_edit_prepare_rows_scanned"),
    count(Section::App, "search_edit_prepare_refreshes"),
    count(Section::App, "search_edit_apply_full_scans"),
    count(Section::App, "search_edit_apply_rows_scanned"),
    count(Section::App, "search_redraw_prepare_full_scans"),
    count(Section::App, "search_redraw_prepare_stamp_checks"),
    count(Section::App, "search_redraw_prepare_rebased_matches"),
    count(Section::App, "search_redraw_prepare_rows_scanned"),
    count(Section::App, "search_redraw_prepare_refreshes"),
    count(Section::App, "search_edits_after_refresh"),
    histogram(Section::App, "search_edit_parser_wait_us", Unit::Micros, "search_edit_parser_wait"),
    histogram(Section::App, "search_edit_parser_hold_us", Unit::Micros, "search_edit_parser_hold"),
    histogram(Section::App, "search_edit_dispatch_us", Unit::Micros, "search_edit_dispatch"),
    histogram(Section::App, "search_edit_prepare_us", Unit::Micros, "search_edit_prepare"),
    histogram(Section::App, "search_edit_apply_us", Unit::Micros, "search_edit_apply"),
    histogram(Section::App, "search_redraw_prepare_us", Unit::Micros, "search_redraw_prepare"),
    histogram(Section::App, "search_edit_to_present_ms", Unit::Millis, "search_edit_to_present"),
    count(Section::App, "status_line_samples"),
    count(Section::App, "status_line_wakes"),
    count(Section::App, "status_line_redraws"),
    count(Section::App, "status_line_sel_counts"),
    count(Section::App, "status_line_sel_cells"),
    count(Section::App, "status_line_history_shows"),
    count(Section::App, "status_line_held_shows"),
    count(Section::App, "status_line_glyph_shows"),
    count(Section::App, "program_progress_events"),
    count(Section::App, "program_notify_events"),
    count(Section::App, "program_toast_redraws"),
    count(Section::App, "taskbar_progress_deliveries"),
    count(Section::App, "status_line_tree_builds"),
    count(Section::App, "status_line_full_passes"),
    count(Section::App, "startup_window_ns"),
    count(Section::App, "startup_adapter_install_ns"),
    count(Section::App, "startup_renderer_ns"),
    count(Section::App, "startup_load_checks_ns"),
    count(Section::App, "startup_pane_spawn_ns"),
    histogram(Section::App, "about_to_wait_ms", Unit::Millis, "about_to_wait"),
    histogram(Section::App, "user_event_ms", Unit::Millis, "user_event"),
    histogram(Section::App, "new_events_ms", Unit::Millis, "new_events"),
    histogram(Section::App, "pane_create_ms", Unit::Millis, "pane_create"),
    histogram(Section::App, "ui_parser_wait_us", Unit::Micros, "ui_parser_wait"),
    histogram(Section::App, "fg_probe_us", Unit::Micros, "fg_probe"),
    histogram(Section::App, "fg_worker_probe_us", Unit::Micros, "fg_worker_probe"),
    count(Section::VtParser, "parse_bytes"),
    count(Section::VtParser, "batches"),
    count(Section::VtParser, "flushes"),
    count(Section::VtParser, "flushes_untargeted"),
    count(Section::VtParser, "flushes_coalesced"),
    count(Section::VtParser, "flushes_suppressed"),
    count(Section::VtParser, "output_notifications"),
    count(Section::VtParser, "output_queue_peak"),
    count(Section::VtParser, "ready_turns"),
    count(Section::VtParser, "sync_timeouts"),
    count(Section::VtParser, "parser_lock_wait_ns"),
    count(Section::VtParser, "parser_sections"),
    count(Section::VtParser, "media_decode_attempts"),
    count(Section::VtParser, "media_decode_under_8ms"),
    count(Section::VtParser, "media_decoded"),
    count(Section::VtParser, "media_decode_failed"),
    count(Section::VtParser, "media_refused_after_decode"),
    histogram(Section::VtParser, "parser_lock_wait_us", Unit::Micros, "parser_lock_wait"),
    histogram(Section::VtParser, "parser_lock_hold_us", Unit::Micros, "parser_lock_hold"),
    histogram(Section::VtParser, "parse_us", Unit::Micros, "parse"),
    histogram(Section::VtParser, "media_decode_dus", Unit::Decode, "media_decode"),
    histogram(Section::VtParser, "resize_hold_us", Unit::Micros, "resize_hold"),
    histogram(Section::VtParser, "kitty_store_hold_us", Unit::Micros, "kitty_store_hold"),
    count(Section::Renderer, "vertex_bytes"),
    count(Section::Renderer, "index_bytes"),
    count(Section::Renderer, "uniform_bytes"),
    count(Section::Renderer, "buffer_write_calls"),
    count(Section::Renderer, "glyph_vertex_bytes"),
    count(Section::Renderer, "glyph_upload_bytes"),
    count(Section::Renderer, "glyph_upload_calls"),
    count(Section::Renderer, "image_upload_bytes"),
    count(Section::Renderer, "image_upload_calls"),
    count(Section::Renderer, "upload_slot_uses"),
    count(Section::Renderer, "upload_slot_fallbacks"),
    count(Section::Renderer, "damage_permille_sum"),
    count(Section::Renderer, "damaged_frames"),
    count(Section::Renderer, "damage_waste_permille_sum"),
    count(Section::Renderer, "software_frames"),
    count(Section::Renderer, "software_clipped_frames"),
    count(Section::Renderer, "software_full_frames"),
    count(Section::Renderer, "software_clear_pixels"),
    count(Section::Renderer, "software_compose_pixels"),
    count(Section::Renderer, "software_blit_bytes"),
    count(Section::Renderer, "software_reblits"),
    count(Section::Renderer, "gpu_frames"),
    count(Section::Renderer, "row_cache_hits"),
    count(Section::Renderer, "row_cache_misses"),
    count(Section::Renderer, "shape_requests"),
    count(Section::Renderer, "full_frames"),
    count(Section::Renderer, "partial_frames"),
    count(Section::Renderer, "partial_fallbacks"),
    count(Section::Renderer, "row_cells_hashed"),
    count(Section::Renderer, "row_cache_invalidate_visits"),
    count(Section::Renderer, "row_cache_invalidate_us"),
    count(Section::Renderer, "recolor_glyphs_visited"),
    count(Section::Renderer, "font_fallback_applies"),
    count(Section::Renderer, "shape_ns"),
    count(Section::Renderer, "raster_ns"),
    count(Section::Renderer, "raster_calls"),
    count(Section::Renderer, "raster_tiles"),
    count(Section::Renderer, "font_generation_applies"),
    count(Section::Renderer, "font_prepare_ns"),
    count(Section::Renderer, "font_generation_prepare_ns"),
    count(Section::Renderer, "tab_title_reuses"),
    count(Section::Renderer, "tab_title_prepares"),
    count(Section::Renderer, "chrome_run_reuses"),
    count(Section::Renderer, "chrome_run_prepares"),
    count(Section::Renderer, "render_attempts"),
    count(Section::Renderer, "render_attempts_presented"),
    count(Section::Renderer, "render_attempt_ns"),
    count(Section::Renderer, "render_attempt_shape_ns"),
    count(Section::Renderer, "render_attempt_raster_ns"),
    count(Section::Renderer, "render_attempt_shape_requests"),
    count(Section::Renderer, "render_attempt_raster_calls"),
    count(Section::Renderer, "render_attempt_raster_tiles"),
    count(Section::Renderer, "apply_attempts"),
    count(Section::Renderer, "apply_attempts_presented"),
    count(Section::Renderer, "apply_attempt_ns"),
    count(Section::Renderer, "apply_attempt_shape_ns"),
    count(Section::Renderer, "apply_attempt_raster_ns"),
    count(Section::Renderer, "apply_attempt_shape_requests"),
    count(Section::Renderer, "apply_attempt_raster_calls"),
    count(Section::Renderer, "apply_attempt_raster_tiles"),
    histogram(Section::Renderer, "assembly_us", Unit::Micros, "assembly"),
    count(Section::Renderer, "glyph_atlas_growths"),
    count(Section::Renderer, "atlas_growth_abandoned"),
    histogram(
        Section::Renderer,
        "atlas_growth_to_present_ms",
        Unit::Millis,
        "atlas_growth_to_present",
    ),
];

/// One field's value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FieldValue {
    Count(u64),
    /// Per-bucket counts (overflow last) and the exact sum in microseconds.
    Histogram {
        counts: Vec<u64>,
        sum_us: u64,
    },
}

impl FieldValue {
    /// The zero value of a field of `kind`.
    fn zero(kind: FieldKind) -> Self {
        match kind {
            FieldKind::Count => Self::Count(0),
            FieldKind::Histogram(unit) => {
                Self::Histogram { counts: vec![0; unit.bounds().len() + 1], sum_us: 0 }
            }
        }
    }
}

/// What a source record holds for one field; a record without the field reads `Absent`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SourceValue {
    Absent,
    Count(u64),
    Histogram { unit: &'static str, bounds: Vec<u64>, counts: Vec<u64>, sum_us: u64 },
}

/// Every contract field's value, in [`FIELDS`] order. A supported field with no events is
/// zero; `None` is a field no record supplied, which an older base's App cannot read, and
/// its key is left out so a comparison shows it as n/a rather than as a measured zero.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CounterTotals {
    pub(crate) values: Vec<Option<FieldValue>>,
}

impl CounterTotals {
    /// Every field supported and zero.
    #[cfg(test)]
    pub(crate) fn zero() -> Self {
        Self { values: FIELDS.iter().map(|field| Some(FieldValue::zero(field.kind))).collect() }
    }

    /// Every field unsupported until a record supplies it.
    pub(crate) fn unsupported() -> Self {
        Self { values: vec![None; FIELDS.len()] }
    }

    /// The value of contract field `name`.
    pub(crate) fn get(&self, name: &str) -> Option<&FieldValue> {
        let index = FIELDS.iter().position(|field| field.name == name)?;
        self.values[index].as_ref()
    }

    /// Add one record's fields in `sections`; `read` looks a field up by its API name. A field
    /// of the wrong kind, unit or bounds is refused rather than coerced.
    pub(crate) fn add_record(
        &mut self,
        sections: &[Section],
        read: impl Fn(&str) -> SourceValue,
    ) -> Result<(), String> {
        for (field, total) in FIELDS.iter().zip(&mut self.values) {
            if !sections.contains(&field.section) {
                continue;
            }
            let source = read(field.source);
            if source == SourceValue::Absent {
                // the record lacks the field, so it adds nothing and supports nothing.
                continue;
            }
            // A record that supplies the field makes it supported, starting from zero.
            let total = total.get_or_insert_with(|| FieldValue::zero(field.kind));
            match (field.kind, source, total) {
                (FieldKind::Count, SourceValue::Count(value), FieldValue::Count(sum)) => {
                    *sum += value;
                }
                (
                    FieldKind::Histogram(unit),
                    SourceValue::Histogram { unit: source_unit, bounds, counts, sum_us },
                    FieldValue::Histogram { counts: total_counts, sum_us: total_sum },
                ) if source_unit == unit.name()
                    && bounds == unit.bounds()
                    && counts.len() == total_counts.len() =>
                {
                    for (slot, value) in total_counts.iter_mut().zip(counts) {
                        *slot += value;
                    }
                    *total_sum += sum_us;
                }
                (_, found, _) => {
                    // When: the API's field does not match the contract's kind, unit or bounds.
                    return Err(format!(
                        "{} reads {found:?}, not the contract's shape",
                        field.name
                    ));
                }
            }
        }
        Ok(())
    }

    /// What grew since `start`. Totals sum live and closed windows, so they never fall; a
    /// field that did would read zero rather than wrap. A field `start` lacked counts from zero,
    /// as when no window existed yet; a field the end lacks stays unsupported.
    pub(crate) fn delta_since(&self, start: &Self) -> Self {
        let values = self
            .values
            .iter()
            .zip(&start.values)
            .zip(FIELDS)
            .map(|((end, begin), field)| match (end.as_ref()?, begin.as_ref()) {
                // The largest sampled backlog through this phase is a level, not a sum.
                (end, _) if field.name == "output_queue_peak" => Some(end.clone()),
                (end, None) => Some(end.clone()),
                (FieldValue::Count(end), Some(FieldValue::Count(begin))) => {
                    Some(FieldValue::Count(end.saturating_sub(*begin)))
                }
                (
                    FieldValue::Histogram { counts, sum_us },
                    Some(FieldValue::Histogram { counts: begin_counts, sum_us: begin_sum }),
                ) => Some(FieldValue::Histogram {
                    counts: counts
                        .iter()
                        .zip(begin_counts)
                        .map(|(end, begin)| end.saturating_sub(*begin))
                        .collect(),
                    sum_us: sum_us.saturating_sub(*begin_sum),
                }),
                // Both totals are built from FIELDS, so kinds always match.
                (end, Some(_)) => Some(end.clone()),
            })
            .collect();
        Self { values }
    }

    /// The phase's `frame_counters` object: each section maps a field to a count or to
    /// `{"unit", "bounds", "counts", "sum_us"}`.
    pub(crate) fn to_json(&self) -> Value {
        let mut document = Map::new();
        for section in Section::ALL {
            let mut fields = Map::new();
            for (field, value) in FIELDS.iter().zip(&self.values) {
                let Some(value) = value.as_ref().filter(|_| field.section == section) else {
                    // When: another section's field, or an unsupported one, whose key is left out.
                    continue;
                };
                let entry = match (field.kind, value) {
                    (FieldKind::Histogram(unit), FieldValue::Histogram { counts, sum_us }) => {
                        json!({
                            "unit": unit.name(),
                            "bounds": unit.bounds(),
                            "counts": counts,
                            "sum_us": sum_us,
                        })
                    }
                    (_, FieldValue::Count(value)) => json!(value),
                    (_, FieldValue::Histogram { sum_us, .. }) => json!(sum_us),
                };
                fields.insert(field.name.to_owned(), entry);
            }
            document.insert(section.key().to_owned(), Value::Object(fields));
        }
        Value::Object(document)
    }
}

impl Serialize for CounterTotals {
    fn serialize<Format: Serializer>(
        &self,
        serializer: Format,
    ) -> Result<Format::Ok, Format::Error> {
        self.to_json().serialize(serializer)
    }
}

/// The renderer counter that counts glyph atlas size doublings.
const GLYPH_ATLAS_GROWTHS: &str = "glyph_atlas_growths";

#[cfg(test)]
#[path = "counters_tests.rs"]
mod counters_tests;

#[path = "counters_api.rs"]
mod api;
#[cfg(any(target_os = "macos", target_os = "linux", windows))]
pub(crate) use api::atlas_reading;
#[cfg(all(feature = "perf-counters", any(target_os = "macos", target_os = "linux", windows)))]
pub(crate) use api::gate_on;
#[cfg(feature = "perf-counters")]
pub(crate) use api::{enable, snapshot_totals};

#[cfg(all(test, feature = "perf-counters"))]
pub(crate) use api::read_field;

/// Why the App's counter gate disagrees with the mode the run reports, if it does.
pub(crate) fn gate_mismatch(mode: CountersMode, gate_on: bool) -> Option<String> {
    match (mode, gate_on) {
        (CountersMode::Off, true) => {
            Some("the App's counter gate is on in a run that reports off".to_owned())
        }
        (CountersMode::On, false) => {
            Some("the App's counter gate is off in a run that reports on".to_owned())
        }
        _ => None,
    }
}
