//! Renderer assemble contracts, sharing one root fixture owner.

use super::super::core_tests::*;
use super::*;

/// Device-free measurements exercise the predicate separately. Check its inputs and that the
/// only record lookup in assembly stays inside the measured branch, not before it.
#[test]
fn overlay_ink_gate_controls_the_assembly_lookup() {
    let assembly = method_body(crate::core::CORE_SOURCE, "    pub(super) fn assemble_frame(");
    let compact: String = assembly.split_whitespace().collect();
    assert!(compact.contains("letprevious=self.last_frame_key.as_ref();"));
    assert!(compact.contains(
        "letpartial_possible=partial_ink_possible(force_full,self.software_render_degrade,\
         overlay_active,previous"
    ));
    assert_eq!(compact.matches(".valid_records(").count(), 1);
    assert!(compact.contains("letrecords=ifpartial_possible{row_ink.valid_records("));
}

/// Count only the per-pane record list. Even a cold table returns one entry per slot, so the
/// clean hardware pass proves the counter sees a real allocation without a renderer or device.
#[test]
fn overlay_ink_gate_skips_record_lists_when_partial_is_impossible() {
    let grid = text_grid(8, &["one", "two", "three", "four"]);
    let ink = crate::row_ink::RowInkTable::default();
    let clean = FramePlan::build(fallback_facts(), [fallback_pane(1, vec![], vec![])], None).key;
    let mut active = clean.clone();
    active.window.overlay_active = true;
    let measure = |force_full, degraded, overlay, previous| {
        let (records, calls) = crate::lib_tests::allocations_of(|| {
            if partial_ink_possible(force_full, degraded, overlay, previous) {
                ink.valid_records(7, &grid, 0, grid.rows, Vec::new())
            } else {
                Vec::new()
            }
        });
        (records.len(), calls)
    };
    let (slots, calls) = measure(false, false, false, Some(&clean));
    assert_eq!(slots, 4);
    assert!(calls > 0);
    assert_eq!(measure(true, false, false, Some(&clean)), (0, 0));
    assert_eq!(measure(false, true, false, Some(&clean)), (0, 0));
    assert_eq!(measure(false, false, false, None), (0, 0));
    let transitions = [(true, &clean), (true, &active), (false, &active)];
    let observed = transitions.map(|(overlay, key)| measure(false, false, overlay, Some(key)));
    assert_eq!(observed, [(0, 0); 3], "(slots, allocations) opening, active, closing");
}

/// Edit one stamped row. Without either overlay the clean rows need their records for Partial;
/// with either overlay, omitting those records must preserve the full draw and unchanged retry.
#[test]
fn overlay_ink_omission_preserves_plans_and_presented_receipts() {
    use sonicterm_render_model::{AckReceipt, AckRows};
    let mut grid = text_grid(8, &["one", "two", "three", "four"]);
    let mut ink = crate::row_ink::RowInkTable::default();
    ink.begin_frame();
    let mut records = strip_records(4);
    for (slot, strip) in (0..4).zip(&records) {
        ink.stage_row(7, slot, &grid, 0, strip.unwrap());
    }
    ink.commit([(7_u64, 4_u16)]);
    let metadata = |read: GridRead<'_>, row_ink| PaneMetadata {
        grid_identity: read.identity(),
        dirty_generation: read.dirty_generation(),
        screen_epoch: read.screen_epoch(),
        size_generation: read.size_generation(),
        ..fallback_pane(read.revision(), read.dirty_rows().collect(), row_ink)
    };
    let warm = metadata(GridRead::Live(&grid), vec![]);
    grid.row_mut(1)[0].ch = 'X';
    let read = GridRead::Live(&grid);
    let valid = ink.valid_records(7, read, 0, read.rows(), Vec::new());
    records[1] = None;
    assert_eq!(valid, records);
    let panes = [FramePane {
        id: warm.id,
        rect_px: warm.rect,
        grid: read,
        viewport_top_abs: None,
        is_active: true,
        cursor_style: Default::default(),
        is_broadcast_participant: false,
        scrollbar_alpha: 0.0,
        inline_images: Default::default(),
        inline_media_revision: 0,
        colors: None,
        live_damage: None,
    }];
    for (prior, current) in [(false, false), (false, true), (true, true), (true, false)] {
        let mut facts = fallback_facts();
        facts.window.overlay_active = prior;
        let previous = FramePlan::build(facts.clone(), [warm.clone()], None).key;
        facts.window.overlay_active = current;
        let plan = |key: &FrameKey, row_ink| {
            FramePlan::build(facts.clone(), [metadata(read, row_ink)], Some(key))
        };
        let eager = plan(&previous, valid.clone());
        let omitted = plan(&previous, vec![]);
        assert_eq!(omitted.mode, RenderMode::Full);
        if !prior && !current {
            assert_eq!(eager.mode, RenderMode::Partial);
            assert_ne!(eager.damage, eager.surface);
            assert!(!eager.panes[0].emit_rows[3]);
            let rows = AckRows::Rows([1].into_iter().collect());
            assert_eq!(presented_receipts(&eager, &panes), [AckReceipt::of(0, 7, &grid, rows)]);
            continue;
        }
        assert_eq!(eager.damage, eager.surface);
        assert_eq!(presented_receipts(&eager, &panes), [AckReceipt::of(0, 7, &grid, AckRows::All)]);
        let repeat = plan(&eager.key, valid.clone());
        let repeat_omitted = plan(&eager.key, vec![]);
        assert_eq!(repeat.mode, RenderMode::Noop);
        assert!(presented_receipts(&repeat, &panes).is_empty());
        for (with, without) in [(eager, omitted), (repeat, repeat_omitted)] {
            assert_eq!(with.key, without.key);
            assert_eq!(with.unchanged, without.unchanged);
            assert_eq!(with.mode, without.mode);
            assert_eq!(with.damage, without.damage);
            assert_eq!(with.damage_parts, without.damage_parts);
            assert_eq!(with.damaged_rows, without.damaged_rows);
            assert_eq!(with.software_damage, without.software_damage);
            assert_eq!(with.panes[0].emit_rows, without.panes[0].emit_rows);
            assert_eq!(presented_receipts(&with, &panes), presented_receipts(&without, &panes));
        }
    }
}

/// Both outputs must refresh once before either draw-free exit, not just on frames that draw.
#[test]
fn pane_layout_storage_refreshes_before_both_early_exits() {
    let assembly = method_body(crate::core::CORE_SOURCE, "    pub(super) fn assemble_frame(");
    let compact: String = assembly.split_whitespace().collect();
    let call = "record_pane_layout(&mutself.last_emit_origins,&mutself.last_pane_layout,\
                &plan,self.cell_w,self.cell_h,);";
    assert_eq!(compact.matches("record_pane_layout(").count(), 1);
    let refresh = compact.find(call).expect("both renderer vectors use the measured helper");
    assert!(refresh < compact.find("ifplan.unchanged{").unwrap());
    assert!(refresh < compact.find("ifplan.mode==RenderMode::Noop{").unwrap());
}

/// Descending ids distinguish layout order from key order. Change every projected field at the
/// same pane count so reusing storage cannot silently reuse the contents.
fn pane_layout_plan(count: u16, edit: u16) -> FramePlan {
    let mut facts = fallback_facts();
    facts.window.width = 4096;
    let panes = (0..count).map(|slot| PaneMetadata {
        id: u64::from(count - slot) + 100 * u64::from(edit),
        rect: PixelRect {
            x: 120 * i32::from(slot) + i32::from(edit),
            y: 3 * i32::from(edit),
            w: 90 + u32::from(edit),
            h: 84 + 20 * u32::from(edit),
        },
        cols: 8 + edit,
        rows: 4 + edit,
        is_active: slot == 0,
        ..fallback_pane(1, Vec::new(), Vec::new())
    });
    FramePlan::build(facts, panes, None)
}

/// Exclude plan construction and all assertions from the thread-local allocation count.
fn measure_pane_layout(
    origins: &mut Vec<(u64, [f32; 2])>,
    layout: &mut Vec<PaneLayoutSnapshot>,
    count: u16,
    edit: u16,
) -> usize {
    let plan = pane_layout_plan(count, edit);
    let cell_w = 8.25 + f32::from(edit);
    let cell_h = 17.5 + f32::from(edit);
    let ((), allocations) = crate::lib_tests::allocations_of(|| {
        record_pane_layout(origins, layout, &plan, cell_w, cell_h);
    });
    assert_eq!(origins.len(), usize::from(count));
    assert_eq!(layout.len(), usize::from(count));
    for (index, pane) in plan.panes.iter().enumerate() {
        let saved = layout[index];
        assert_eq!(origins[index], (pane.id, [pane.layout.x, pane.layout.y]));
        assert_eq!(saved.id, pane.id);
        assert_eq!(
            (saved.origin_x_logical, saved.origin_y_logical),
            (pane.layout.x, pane.layout.y)
        );
        assert_eq!((saved.w_logical, saved.h_logical), (pane.layout.w, pane.layout.h));
        assert_eq!((saved.cell_w_logical, saved.cell_h_logical), (cell_w, cell_h));
        assert_eq!((saved.cols, saved.rows), (pane.cols, pane.row_count));
    }
    allocations
}

/// Empty vectors must allocate both outputs. Rewriting an equal-size plan, including after a
/// layout-only invalidation, must not allocate either output again.
#[test]
fn pane_layout_storage_reuses_warm_vectors() {
    let counts = [1, 4, 32].map(|count| {
        let mut origins = Vec::new();
        let mut layout = Vec::new();
        let cold = measure_pane_layout(&mut origins, &mut layout, count, 0);
        assert_eq!(cold, 2, "one cold allocation per output for {count} panes");
        let edited = measure_pane_layout(&mut origins, &mut layout, count, 1);
        let diagnostics = origins.clone();
        layout.clear();
        assert_eq!(origins, diagnostics);
        let restored = measure_pane_layout(&mut origins, &mut layout, count, 2);
        (edited, restored)
    });
    assert_eq!(counts, [(0, 0); 3], "warm (edited, restored) allocations at 1, 4 and 32 panes");
}

/// A smaller plan must shed obsolete entries and the wide layout's capacity. Empty input
/// exercises the helper directly; the renderer normally exits before assembly.
#[test]
fn pane_layout_storage_drops_stale_entries_on_shrink() {
    let mut origins = Vec::new();
    let mut layout = Vec::new();
    measure_pane_layout(&mut origins, &mut layout, 32, 0);
    let peak = (origins.capacity(), layout.capacity());
    measure_pane_layout(&mut origins, &mut layout, 1, 1);
    assert!(origins.capacity() < peak.0 && layout.capacity() < peak.1);
    measure_pane_layout(&mut origins, &mut layout, 0, 2);
    assert_eq!((origins.capacity(), layout.capacity()), (0, 0));
}

/// Frame assembly starts one glyph cache pass before the pane loop; each pane's pin phase pins
/// every emitted row's key before its first admission; the cache-hit and miss paths of
/// `emit_row_glyphs` each record exactly one span, through the shared projection; and the tab
/// titles are appended after the cursor recolors and before search recolor.
#[test]
fn row_spans_viewports_and_title_order_follow_the_assembly() {
    let core: String = crate::core::CORE_SOURCE.split_whitespace().collect();
    let glyph_phase: String =
        include_str!("core_assemble_glyph_rows.rs").split_whitespace().collect();
    let begin = glyph_phase
        .find("begin_glyph_pass(&mutself.row_glyph_cache,&mutself.row_ink,")
        .expect("one pass start");
    let pane_loop = glyph_phase
        .find("for(pane_index,pv)inpane_views.iter().enumerate().filter(|(_,pane)|pane.planned.full_clip.is_some()){")
        .expect("per-pane loop");
    assert!(begin < pane_loop, "the pass starts before any pane pins or admits");
    let seam = core.find("pub(crate)fnassemble_pane_glyph_rows(").expect("pane seam");
    let pin = seam + core[seam..].find("shaping.row_cache.pin(pane_id,keys);").expect("pin");
    let first_emit = seam + core[seam..].find("emit_row_glyphs(").expect("emit");
    assert!(pin < first_emit, "every key is pinned before the first admission");
    // One projection site records a row's span; the other is the test row-glyph seam's own.
    assert_eq!(core.matches("row_spans.push(RowGlyphSpan::new(").count(), 2);
    let injected = core.find("fnpush_injected_row_glyph(").expect("row glyph seam");
    assert!(core[injected..].find("row_spans.push(RowGlyphSpan::new(").is_some());
    let project = core.find("pub(crate)fnproject_cached_row(").expect("shared projection");
    assert!(core[project..].find("frame.row_spans.push(RowGlyphSpan::new(").is_some());
    let emit = core.find("pub(crate)fnemit_row_glyphs(").expect("emit_row_glyphs");
    let body = &core[emit..];
    let hit = body.find("project_cached_row(cached,&at,").expect("hit projection");
    let hit_return = body.find("returntrue;").expect("hit return");
    let miss = body.find("project_cached_row(&records,&at,").expect("miss projection");
    let insert = body.find("row_cache.insert(").expect("miss admission");
    assert!(hit < hit_return && hit_return < miss && miss < insert, "one span on each path");
    let calls: Vec<usize> = core
        .match_indices("recolor_cursor_glyphs_in(&mut*glyph_instances")
        .map(|(at, _)| at)
        .collect();
    let assembly = method_body(crate::core::CORE_SOURCE, "    pub(super) fn assemble_frame(");
    let selection = assembly.find("self.assemble_selection(").unwrap();
    let titles = assembly.find("self.assemble_tabs(").unwrap();
    let search = assembly.find("self.assemble_search(").unwrap();
    assert!(include_str!("core_assemble_tabs.rs")
        .contains("glyph_instances.extend(final_layout.glyphs);"));
    assert_eq!(calls.len(), 3);
    assert!(selection < titles && titles < search, "cursor recolors, titles, then search");
}

/// The test glyph seam is appended after every terminal row and the scrollbar and before the
/// selection, copy-mode and block-cursor recolors, so those recolors see it as a real glyph; the
/// presented-damage readout is written beside the frame key, so it describes presented pixels.
/// Line endings are normalized before scanning.
#[test]
fn the_injected_glyph_precedes_every_cursor_recolor_and_damage_is_read_beside_the_key() {
    let source = crate::core::CORE_SOURCE.replace("\r\n", "\n");
    let assembly =
        source.split_once("    pub(super) fn assemble_frame(").expect("assemble_frame exists").1;
    let backgrounds = include_str!("core_assemble_backgrounds.rs").replace("\r\n", "\n");
    let scrollbar = backgrounds.find("emit_pane_scrollbar(").expect("scrollbar emit");
    let inject = backgrounds.find("self.push_injected_test_glyph(").expect("the seam is called");
    let selection = assembly.find("self.assemble_selection(").expect("selection phase");
    let first_recolor = include_str!("core_assemble_selection.rs")
        .find("recolor_cursor_glyphs_in(")
        .expect("a cursor recolor");
    let background_call = assembly.find("self.assemble_backgrounds(").unwrap();
    assert!(scrollbar < inject && background_call < selection);
    assert!(first_recolor > 0);
    let finish =
        source.split_once("    pub(super) fn finish_successful_frame(").expect("finish exists").1;
    let readout = finish.find("self.presented_damage.record(").expect("damage readout");
    // The key is kept by the settlement seam, which finishing calls right after the readout.
    let key = finish.find("settle_retained_frame(").expect("key settled");
    assert!(readout < key, "the readout is written beside the frame key");
}

/// Production wiring of tab-title ink: assembly measures the glyphs the tab bar emitted, widens
/// the plan's damage by the last presented and the current title ink before the layers carry it,
/// and keeps the current ink only after the `Presented` guard, beside the recolor record. Line
/// endings are normalized before scanning.
#[test]
fn tab_title_ink_is_measured_widened_and_kept_only_by_a_presented_frame() {
    let source = crate::core::CORE_SOURCE.replace("\r\n", "\n");
    let assembly =
        source.split_once("    pub(super) fn assemble_frame(").expect("assemble_frame exists").1;
    let tabs = include_str!("core_assemble_tabs.rs").replace("\r\n", "\n");
    let start = tabs.find("let tab_glyph_start = glyph_instances.len();").expect("start");
    let bar = tabs.find("        if self.tab_bar_visible {\n").expect("tab bar block");
    let measure = tabs.find("glyph_ink_bounds(&glyph_instances[tab_glyph_start..]").expect("ink");
    let search = assembly.find("self.assemble_search(").expect("search phase");
    let tab_phase = assembly.find("self.assemble_tabs(").unwrap();
    assert!(start < bar && bar < measure && tab_phase < search);
    let handoff = assembly.find("previous_tab_ink: self.last_tab_ink,").expect("handed off");
    assert!(assembly.contains("current_tab_ink: tab_ink,"));
    let call = assembly.find("Self::finish_assembly_pass(&mut plan, panes, pass_end)").unwrap();
    assert!(handoff < call, "the title ink reaches the shared pass-end helper");
    let helper = method_body(&source, "    pub(super) fn finish_assembly_pass(");
    let widen = helper
        .find("plan.widen_for_tab_ink(pass.previous_tab_ink, pass.current_tab_ink);")
        .expect("widen");
    let receipts = helper
        .find("Ok(fill_receipts(plan, panes, pass.handoff.take_receipts()))")
        .expect("receipts");
    assert!(widen < receipts, "damage is widened before the layers carry it");
    let present = source.split_once("    pub(super) fn present_layers(").expect("present_layers").1;
    let guard = present.find("if !matches!(outcome, PresentOutcome::Presented)").expect("guard");
    let kept = present.find("self.last_tab_ink = tab_ink;").expect("ink kept");
    assert!(guard < kept, "only a presented frame keeps its title ink");
}

/// A Partial plan whose widened damage reaches an unemitted row falls back through the
/// production orchestration and production pass helpers (`begin_glyph_pass` and
/// `finish_assembly_pass`), with real admissions, real atlas checks and real receipts, for the
/// last frame's cursor recolor and for its tab-title ink over slot 0. The
/// first pass admits and stages the edited row but commits nothing; the second pass's own
/// start discards that stage; its layers carry the forced-Full plan and `presented_receipts`
/// gives that plan's `All` receipt for the fixture grid; and the one settlement commits the
/// second pass's keys. A real atlas reset or growth during the first pass (one assembly call)
/// or the second (two calls) settles as `AtlasRetry`: no receipt, committed keys unchanged and
/// no surviving stage.
#[test]
fn a_partial_fallback_never_commits_its_first_pass() {
    use sonicterm_render_model::{AckReceipt, AckRows};
    for widening in [Widening::Recolor, Widening::TabInk] {
        let mut fixture = FallbackFixture::new();
        assert_eq!(fixture.plan(false).mode, RenderMode::Partial, "{widening:?}: plans Partial");
        let mut calls = 0;
        let assembled = assemble_with_fallback(|force_full| {
            calls += 1;
            fixture.assemble(force_full, AtlasChange::Unchanged, widening)
        });
        assert_eq!(calls, 2, "{widening:?}: the partial pass fell back and was assembled again");
        let Ok(Assembled::Layers(layers)) = assembled else {
            panic!("{widening:?}: the forced-Full pass presents layers");
        };
        let AssembledLayers { mut plan, receipts, .. } = layers.expect("assembled layers");
        assert_eq!(plan.mode, RenderMode::Full, "{widening:?}: the layers carry the Full plan");
        assert_eq!(fixture.stages_at_pass_start[0], vec![0; 6], "{widening:?}: starts empty");
        assert_ne!(fixture.staged()[2], 0, "{widening:?}: the second pass staged the edit");
        assert_eq!(
            fixture.stages_at_pass_start[1],
            vec![0; 6],
            "{widening:?}: the second start discards the first stage"
        );
        for (pass, committed) in fixture.committed_after_pass.iter().enumerate() {
            assert_eq!(*committed, fixture.committed_before, "{widening:?}: pass {pass} commits");
        }
        let expected_receipts = vec![AckReceipt::of(0, 7, &fixture.grid, AckRows::All)];
        assert_eq!(receipts, expected_receipts, "{widening:?}: the Full plan acknowledges all");
        let staged = fixture.staged();
        let mut key = Some(fixture.warm.key.clone());
        let settled = settle_retained_frame(
            &mut key,
            &mut fixture.ink,
            &mut fixture.rig.cache,
            &PresentOutcome::Presented,
            Some(&mut plan),
            receipts,
        );
        assert_eq!(settled, expected_receipts, "{widening:?}: one settlement returns them");
        assert_eq!(fixture.committed(), staged, "{widening:?}: the second pass's keys commit");
        assert_ne!(fixture.committed()[2], fixture.committed_before[2]);
        assert_eq!(fixture.staged(), vec![0; 6], "{widening:?}: no stage survives the commit");
    }

    for retry_pass in [1usize, 2] {
        for change in [AtlasChange::Reset, AtlasChange::Growth] {
            let case = format!("{change:?} in pass {retry_pass}");
            let mut fixture = FallbackFixture::new();
            let mut calls = 0;
            let assembled = assemble_with_fallback(|force_full| {
                calls += 1;
                let pass_change = if calls == retry_pass { change } else { AtlasChange::Unchanged };
                fixture.assemble(force_full, pass_change, Widening::TabInk)
            });
            assert_eq!(calls, retry_pass, "{case}: assembly calls");
            assert!(matches!(assembled, Ok(Assembled::AtlasRetry { .. })), "{case}: AtlasRetry");
            let mut key = Some(fixture.warm.key.clone());
            let settled = settle_retained_frame(
                &mut key,
                &mut fixture.ink,
                &mut fixture.rig.cache,
                &PresentOutcome::AtlasRetry,
                None,
                Vec::new(),
            );
            assert!(settled.is_empty() && key.is_none(), "{case}: no receipt and no key");
            assert_eq!(fixture.committed(), fixture.committed_before, "{case}: unchanged");
            assert_eq!(fixture.staged(), vec![0; 6], "{case}: no surviving stage");
        }
    }
}

/// The pane seam records each slot at the moment its row is emitted, in ascending order and
/// exactly as the plan's mask says: every slot for a Full plan, and only the masked slots for
/// the Partial edits of F0 and F20. The record comes from the emission loop, not the plan, so a
/// loop that skips, adds or reorders a row fails here on every host.
#[test]
fn the_pane_seam_records_exactly_the_slots_it_emits() {
    for (pad, mask) in [(0.0, vec![2u16]), (20.0, vec![0, 1, 2, 3, 4])] {
        let mut grid = text_grid(8, &["row0", "row1", "row2", "row3", "row4", "row5"]);
        let mut rig = GlyphRig::new(false);
        let mut ink = crate::row_ink::RowInkTable::default();
        let warm = policy_plan(6, pad, 1, Vec::new(), Vec::new(), None);
        begin_pass(&mut rig, &mut ink, &grid, &warm);
        let (_, _, full_slots) = emit_pass_recording(&mut rig, &mut ink, &grid, &warm);
        assert_eq!(full_slots, (0..6).collect::<Vec<u16>>(), "pad {pad}: Full emits every slot");
        present_pass(&mut rig, &mut ink, &warm);
        write_row(&mut grid, 2, "EDIT");
        let edit = policy_plan(6, pad, 2, vec![2], strip_records(6), Some(&warm.key));
        assert_eq!(edit.mode, RenderMode::Partial, "pad {pad}");
        begin_pass(&mut rig, &mut ink, &grid, &edit);
        let (_, _, partial_slots) = emit_pass_recording(&mut rig, &mut ink, &grid, &edit);
        assert_eq!(partial_slots, mask, "pad {pad}: Partial emits exactly the mask");
    }
}

/// Both direct `Err` exits discard the staged glyph slot keys: the assembly error arm and the
/// presenter `Err` handled where `present_layers` returns, besides the partial-fallback arm.
/// The assembly fault fires after the pane loop staged its rows. Exercised on a real renderer
/// in the Windows partial-assembly suite.
#[test]
fn both_error_exits_discard_staged_glyph_slots() {
    let source = crate::core::CORE_SOURCE.replace("\r\n", "\n");
    let releasing = method_body(&source, "    fn render_from_read(");
    assert_eq!(releasing.matches("self.row_glyph_cache.discard_staged();").count(), 3);
    let error_arm = releasing.find("Err(error) => {").unwrap();
    assert!(releasing[error_arm..error_arm + 400].contains("discard_staged()"));
    let layers = releasing.find("self.present_layers(layers).unwrap_or_else(|error| {").unwrap();
    assert!(releasing[layers..layers + 200].contains("discard_staged()"));
    let assemble = method_body(&source, "    pub(super) fn assemble_frame(");
    let staged = assemble.find("self.assemble_glyph_rows(").unwrap();
    assert!(include_str!("core_assemble_glyph_rows.rs").contains("staged_ranges.push((pv.pane_id,"));
    let fault = assemble.find("std::mem::take(&mut self.fault_assembly_error)").unwrap();
    assert!(staged < fault, "the assembly fault fires after rows were staged");
}

/// Plans ignore the glyph cache: the same facts, inputs and previous key give the same plan
/// whatever the cache holds, and the planner's source never names the cache.
#[test]
fn plans_ignore_the_glyph_cache() {
    let warm = policy_plan(6, 20.0, 1, Vec::new(), Vec::new(), None);
    let before = policy_plan(6, 20.0, 2, vec![2], strip_records(6), Some(&warm.key));
    let mut rig = GlyphRig::new(false);
    let mut ink = crate::row_ink::RowInkTable::default();
    let grid = text_grid(8, &["row0", "row1", "row2", "row3", "row4", "row5"]);
    assemble_pass(&mut rig, &mut ink, &grid, &warm);
    let after = policy_plan(6, 20.0, 2, vec![2], strip_records(6), Some(&warm.key));
    assert_eq!(before.key, after.key);
    assert_eq!(before.mode, after.mode);
    assert_eq!(before.damage, after.damage);
    assert_eq!(before.panes[0].emit_rows, after.panes[0].emit_rows);
    let planner = include_str!("frame_plan.rs").replace("\r\n", "\n");
    assert!(!planner.contains("row_glyph_cache") && !planner.contains("RowGlyphCache"));
}

/// Count the unconditional allocating edge builds in the assembly coordinator. The glyph pass
/// already fills the active slot for visible panes, including partial plans with no emitted rows.
#[test]
fn active_overlay_edges_need_no_second_build_in_assembly() {
    let assembly = method_body(crate::core::CORE_SOURCE, "    pub(super) fn assemble_frame(");
    let glyphs = include_str!("core_assemble_glyph_rows.rs");
    assert_eq!(glyphs.matches("frame_scratch::fill_snapped_slot(").count(), 1);
    let start = assembly.find("self.assemble_glyph_rows(").unwrap();
    let end = assembly.find("self.assemble_transients(").unwrap();
    let overlays = &assembly[start..end];
    for phase in ["assemble_selection", "assemble_search", "assemble_preedit"] {
        let call = overlays.split_once(phase).unwrap().1.split_once(';').unwrap().0;
        assert!(call.contains("active_snapped_cell_x"), "{phase} consumes the shared edges");
    }
    assert_eq!(overlays.matches("build_snapped_cell_x(").count(), 0, "duplicate edge builds");
    assert_eq!(overlays.matches(".overlay_parts(").count(), 1, "one loan for all overlays");
}

#[test]
fn run_flush_clones_no_cells() {
    // Style runs borrow the grid's cells: the row walk records runs as slices of borrowed cells
    // and the run builder finds a cluster's lead cell by column without a cloned lookup table.
    let source = crate::core::CORE_SOURCE.replace("\r\n", "\n");
    let emit = item_body(&source, "pub(crate) fn emit_row_glyphs(");
    assert!(!emit.contains("(*cell).clone()"), "emit_row_glyphs clones no cell into a run");
    assert!(!emit.contains("Vec<(u16, Cell)>"), "emit_row_glyphs keeps no owned run");
    let build = item_body(&source, "fn build_shape_run(");
    assert!(!build.contains("cell_by_col"), "build_shape_run builds no column-to-cell table");
    assert!(!build.contains("c.clone()"), "build_shape_run clones no cell");
}

/// Production order of the selection colors: the highlight is pushed, then selected glyphs take
/// the program selection foreground, then copy mode's selected range takes it too, then the
/// copy-mode and block cursors recolor their glyphs, so cursor text wins over the selection
/// foreground on the cursor cell. Both selection recolors read only the active pane's glyph rows and
/// move every row span past the parts they cut.
/// The active pane's colors come from a checked lookup, and the palette and search fields never
/// read a pane's program colors, so an OSC cannot recolor them (their pixels are pinned in
/// `wezterm_pipeline_pane_colors_tests`). Line endings are normalized before scanning.
#[test]
fn selection_colors_apply_before_cursor_text_and_never_reach_ui_fields() {
    let selection = include_str!("core_assemble_selection.rs").replace("\r\n", "\n");
    let highlight = selection.find("push_selection_quads(").expect("the highlight");
    let selected = selection.find("recolor_selected_glyphs(").expect("the selected glyphs");
    let copy_selected = selection.find("recolor_copy_mode_glyphs(").expect("copy mode's range");
    let first_cursor = selection.find("recolor_cursor_glyphs_in(").expect("a cursor recolor");
    assert!(highlight < selected && selected < copy_selected && copy_selected < first_cursor);
    // Both selection recolors read the active pane's rows and move every row span by their cuts.
    assert_eq!(
        selection.matches("&mut *row_spans,\n").count(),
        2,
        "both selection recolors take every row span"
    );
    assert_eq!(selection.matches("active_rows.clone(),").count(), 2, "and the active rows");
    assert!(selection.contains("pane_views.get(plan.active_index)"));
    assert!(!selection.contains("pane_views[plan.active_index]"));
    for field_source in
        [include_str!("core_assemble_palette.rs"), include_str!("core_assemble_search.rs")]
    {
        assert!(!field_source.contains("PaneColors"));
        assert!(!field_source.contains(".overrides"));
    }
}

// Match the four-row fallback geometry so the same ink records can drive partial planning.
fn projected_pane(grid: GridRead<'_>) -> FramePane<'_> {
    FramePane {
        id: 7,
        rect_px: PixelRect { x: 0, y: 0, w: 80, h: 80 },
        grid,
        live_damage: None,
        viewport_top_abs: None,
        is_active: true,
        cursor_style: Default::default(),
        is_broadcast_participant: false,
        scrollbar_alpha: 0.0,
        inline_images: Default::default(),
        inline_media_revision: 0,
        colors: None,
    }
}

/// A frozen producer can retain all dirty bits after a presentation. Both presenters must
/// plan only the outstanding live mask and must not skip an unacknowledged same-key row.
#[test]
fn projected_damage_replaces_frozen_dirt_in_both_presenters() {
    use sonicterm_render_model::boundary::grid::grid::{Grid, RowSet};
    let mut grid = Grid::new(8, 4);
    let view = grid.freeze_view(None);
    let clean = RowSet::new();
    let remaining: RowSet = [2].into_iter().collect();
    let mut pane = projected_pane(GridRead::Frozen(&view));
    for degraded in [false, true] {
        let mut facts = fallback_facts();
        facts.degraded = degraded;
        let build = |pane: &FramePane<'_>, previous: Option<&FrameKey>| {
            FramePlan::build(
                facts.clone(),
                [pane_metadata(pane, strip_records(4), Vec::new())],
                retained_key(previous, std::slice::from_ref(pane)),
            )
        };
        pane.live_damage = Some(&clean);
        let warm = build(&pane, None);
        let settled = build(&pane, Some(&warm.key));
        assert!(settled.panes[0].dirty_live_rows.is_empty());
        assert!(settled.unchanged);
        pane.live_damage = Some(&remaining);
        let retry = build(&pane, Some(&warm.key));
        assert_eq!(retry.panes[0].dirty_live_rows, [2]);
        assert!(!retry.unchanged);
        assert_ne!(retry.mode, RenderMode::Noop);
        assert!(retry.panes[0].emit_rows[2]);
        assert_eq!(view.dirty_rows().count(), 4);
    }
}

// Check the actual assembly inputs and planner output against the same retained key. Raw
// live dirt remains available for cache invalidation; only displayed slots force presentation.
fn check_damage_projection(
    pane: &FramePane<'_>,
    expected_live: &[usize],
    expected_slots: &[u16],
    reuse: bool,
) {
    let metadata = pane_metadata(pane, strip_records(4), Vec::new());
    assert_eq!(metadata.dirty_rows, expected_live);
    let prior = FramePlan::build(fallback_facts(), [metadata.clone()], None);
    let retained = retained_key(Some(&prior.key), std::slice::from_ref(pane));
    assert_eq!(retained.is_some(), reuse);
    let plan = FramePlan::build(fallback_facts(), [metadata], retained);
    assert_eq!(plan.panes[0].dirty_live_rows, expected_live);
    assert_eq!(plan.panes[0].dirty_slots, expected_slots);
    assert_eq!(plan.unchanged, reuse);
    assert_eq!(plan.mode == RenderMode::Noop, reuse);
}

/// A nonempty mask past the screen is still empty damage. Mixed masks must not lose valid
/// rows, and the no-override path must keep the source's own dirty bits and legacy key reuse.
#[test]
fn projected_damage_respects_live_bounds_on_both_grid_sources() {
    use sonicterm_render_model::boundary::grid::grid::{Grid, RowSet};
    let mut grid = Grid::new(8, 4);
    let view = grid.freeze_view(None);
    let outside: RowSet = [4, 65].into_iter().collect();
    let mixed: RowSet = [0, 3, 64].into_iter().collect();
    let clean = RowSet::new();
    for read in [GridRead::Live(&grid), GridRead::Frozen(&view)] {
        let mut pane = projected_pane(read);
        check_damage_projection(&pane, &[0, 1, 2, 3], &[0, 1, 2, 3], true);
        pane.live_damage = Some(&clean);
        check_damage_projection(&pane, &[], &[], true);
        pane.live_damage = Some(&mixed);
        check_damage_projection(&pane, &[0, 3], &[0, 3], false);
        pane.live_damage = Some(&outside);
        check_damage_projection(&pane, &[], &[], true);
    }
}

/// At a two-row pin only live rows zero and one reach the screen. A later follow-tail
/// request must not reinterpret a frozen viewport, or the hidden suffix would trigger redraws.
#[test]
fn projected_damage_reuses_the_key_for_hidden_pinned_rows_only() {
    use sonicterm_render_model::boundary::grid::grid::{Grid, RowSet};
    let mut grid = Grid::new(8, 4);
    grid.scroll_up(2);
    let view = grid.freeze_view(Some(0));
    let hidden: RowSet = [2].into_iter().collect();
    let visible: RowSet = [1].into_iter().collect();
    let mixed: RowSet = [0, 3, 64].into_iter().collect();
    for read in [GridRead::Live(&grid), GridRead::Frozen(&view)] {
        let mut pane = projected_pane(read);
        pane.viewport_top_abs = Some(0);
        check_damage_projection(&pane, &[0, 1, 2, 3], &[2, 3], true);
        pane.live_damage = Some(&visible);
        check_damage_projection(&pane, &[1], &[3], false);
        pane.live_damage = Some(&mixed);
        check_damage_projection(&pane, &[0, 3], &[2], false);
        pane.live_damage = Some(&hidden);
        check_damage_projection(&pane, &[2], &[], true);
        pane.viewport_top_abs = None;
        match read {
            GridRead::Live(_) => check_damage_projection(&pane, &[2], &[2], false),
            GridRead::Frozen(_) => check_damage_projection(&pane, &[2], &[], true),
        }
    }
}

/// A partial receipt can leave damage at the exact retained grid generation. Only that case
/// must disqualify key reuse; ordinary new dirt must still permit a partial plan.
#[test]
fn projected_damage_at_the_retained_generation_cannot_use_the_unchanged_exit() {
    use sonicterm_render_model::boundary::grid::grid::{Grid, RowSet};
    let mut grid = Grid::new(8, 4);
    let view = grid.freeze_view(None);
    let remaining: RowSet = [1].into_iter().collect();
    let mut pane = projected_pane(GridRead::Frozen(&view));
    pane.live_damage = Some(&remaining);
    let prior =
        FramePlan::build(fallback_facts(), [pane_metadata(&pane, vec![], Vec::new())], None);
    assert!(retained_key(Some(&prior.key), std::slice::from_ref(&pane)).is_none());
    // A fully clipped pane cannot issue a receipt; it must not force endless full repaints.
    pane.rect_px.x = 300;
    let clipped =
        FramePlan::build(fallback_facts(), [pane_metadata(&pane, vec![], Vec::new())], None);
    assert!(retained_key(Some(&clipped.key), std::slice::from_ref(&pane)).is_some());
    pane.rect_px.x = 0;
    pane.live_damage = None;
    assert!(retained_key(Some(&prior.key), std::slice::from_ref(&pane)).is_some());
    grid.mark_all_dirty();
    let later = grid.freeze_view(None);
    pane.grid = GridRead::Frozen(&later);
    pane.live_damage = Some(&remaining);
    let retained = retained_key(Some(&prior.key), std::slice::from_ref(&pane));
    assert!(retained.is_some());
    let edit = FramePlan::build(
        fallback_facts(),
        [pane_metadata(&pane, strip_records(4), Vec::new())],
        retained,
    );
    assert_eq!(edit.mode, RenderMode::Partial);
    let receipts = presented_receipts(&edit, std::slice::from_ref(&pane));
    assert_eq!(receipts[0].rows, sonicterm_render_model::AckRows::Rows(remaining));
}

/// A single frozen edit drives both passes even if the producer advances. A failed present
/// discards both stages, and an atlas change on the retry never yields a receipt.
#[test]
fn frozen_fallback_reuses_one_lend_and_discards_failed_or_retried_ink() {
    use sonicterm_render_model::{FramePane, GridRead};
    for retry in [false, true] {
        let mut fixture = FallbackFixture::new();
        let view = fixture.grid.freeze_view(None);
        let panes = [FramePane {
            id: 7,
            rect_px: PixelRect { x: 0, y: 0, w: 80, h: 120 },
            grid: GridRead::Frozen(&view),
            live_damage: None,
            viewport_top_abs: None,
            is_active: true,
            cursor_style: Default::default(),
            is_broadcast_participant: false,
            scrollbar_alpha: 0.,
            inline_images: Default::default(),
            inline_media_revision: 0,
            colors: None,
        }];
        let mut passes = 0;
        let assembled = lend_and_assemble(panes.as_slice(), true, |lent| {
            assemble_with_fallback(|full| {
                passes += 1;
                if full {
                    write_row(&mut fixture.grid, 2, "LATE");
                }
                let change =
                    if full && retry { AtlasChange::Growth } else { AtlasChange::Unchanged };
                fixture.assemble_read(lent, full, change, Widening::TabInk)
            })
        })
        .unwrap();
        assert_eq!(passes, 2);
        let (outcome, mut plan, receipts) = match assembled {
            Assembled::AtlasRetry { .. } if retry => (PresentOutcome::AtlasRetry, None, Vec::new()),
            Assembled::Layers(layers) if !retry => {
                let layers = layers.expect("assembled layers");
                assert_eq!(layers.plan.mode, RenderMode::Full);
                assert_eq!(layers.receipts[0].dirty_generation, view.dirty_generation());
                assert_ne!(layers.receipts[0].dirty_generation, fixture.grid.dirty_generation());
                (
                    PresentOutcome::Failed(anyhow!("present failed")),
                    Some(layers.plan),
                    layers.receipts,
                )
            }
            _ => panic!("unexpected frozen pass result"),
        };
        let mut key = Some(fixture.warm.key.clone());
        assert!(settle_retained_frame(
            &mut key,
            &mut fixture.ink,
            &mut fixture.rig.cache,
            &outcome,
            plan.as_mut(),
            receipts
        )
        .is_empty());
        assert!(key.is_none());
        assert_eq!(fixture.ink.staged_len(), 0);
        assert_eq!(fixture.committed(), fixture.committed_before);
        assert_eq!(fixture.staged(), vec![0; 6]);
    }
}

/// The measured view feeds the real drawing phases, not a parallel test-only projection.
#[test]
fn pane_view_storage_feeds_assembly_after_both_early_exits() {
    let assembly = method_body(crate::core::CORE_SOURCE, "    pub(super) fn assemble_frame(");
    let compact: String = assembly.split_whitespace().collect();
    let projection = compact.find("letpane_views=assembly_pane_views(panes,&plan);").unwrap();
    assert_eq!(compact.matches("assembly_pane_views(").count(), 1);
    assert!(compact.find("ifplan.unchanged{").unwrap() < projection);
    assert!(compact.find("ifplan.mode==RenderMode::Noop{").unwrap() < projection);
    let geometry = compact.find("AssemblyGeometry{").unwrap();
    assert!(projection < geometry);
    assert!(compact[geometry..].contains("pane_views"));
}

/// Descending ids, distinct grids, program colors and nonempty media expose cross-pane swaps.
/// Build all owners and the plan before measuring either construction or repeated reads.
fn measure_pane_views(count: u16, frozen: bool) -> (usize, usize) {
    use sonicterm_types::{ColorOverrides, DynamicColor};

    let mut grids: Vec<_> = (0..count).map(|_| Grid::new(8, 4)).collect();
    let snapshots: Vec<_> = grids.iter_mut().map(|grid| grid.freeze_view(None)).collect();
    let colors: Vec<_> = (0..count)
        .map(|slot| {
            let mut overrides = ColorOverrides::default();
            overrides.set_dynamic(DynamicColor::Foreground, Some((slot as u8, 40, 80)));
            overrides
        })
        .collect();
    let active = usize::from(count / 2);
    let panes: Vec<_> = (0..count)
        .map(|slot| {
            let index = usize::from(slot);
            let id = u64::from(count - slot);
            let mut image = striped_inline_image(1, 1);
            image.id = 100 + id;
            FramePane {
                id,
                rect_px: PixelRect {
                    x: 120 * i32::from(slot),
                    y: i32::from(slot),
                    w: 88 + u32::from(slot),
                    h: 84,
                },
                grid: if frozen {
                    GridRead::Frozen(&snapshots[index])
                } else {
                    GridRead::Live(&grids[index])
                },
                live_damage: None,
                viewport_top_abs: None,
                is_active: index == active,
                cursor_style: Default::default(),
                is_broadcast_participant: false,
                scrollbar_alpha: f32::from(slot) / 32.0,
                inline_images: Arc::new(vec![image]),
                inline_media_revision: id,
                colors: (index != 0 || index == active).then_some(&colors[index]),
            }
        })
        .collect();
    let mut facts = fallback_facts();
    facts.window.width = 4096;
    let metadata = panes.iter().map(|pane| PaneMetadata {
        id: pane.id,
        rect: pane.rect_px,
        grid_identity: pane.grid.identity(),
        is_active: pane.is_active,
        scrollbar_alpha: pane.scrollbar_alpha,
        ..fallback_pane(1, Vec::new(), Vec::new())
    });
    let plan = FramePlan::build(facts, metadata, None);
    assert_eq!(plan.active_index, active);
    let (views, construction) =
        crate::lib_tests::allocations_of(|| assembly_pane_views(&panes, &plan));
    // An intentionally owned result proves the counter sees a nonempty per-pane allocation.
    let (ids, cold) = crate::lib_tests::allocations_of(|| {
        views.iter().map(|view| view.pane_id).collect::<Vec<_>>()
    });
    assert!(cold > 0);
    assert_eq!(ids.len(), panes.len());
    let ((), visits) = crate::lib_tests::allocations_of(|| {
        for _ in 0..3 {
            let mut seen = 0;
            for (index, view) in views.iter().enumerate() {
                let pane = &panes[index];
                let planned = &plan.panes[index];
                assert_eq!(view.pane_id, pane.id);
                assert!(std::ptr::eq(view.planned, planned));
                assert_eq!((view.origin_x, view.origin_y), (planned.layout.x, planned.layout.y));
                assert_eq!((view.rect_w, view.rect_h), (planned.layout.w, planned.layout.h));
                assert_eq!(view.scrollbar_alpha, pane.scrollbar_alpha);
                match view.grid {
                    GridRead::Frozen(grid) => {
                        assert!(frozen && std::ptr::eq(grid, &snapshots[index]))
                    }
                    GridRead::Live(grid) => assert!(!frozen && std::ptr::eq(grid, &grids[index])),
                }
                assert_eq!(
                    view.overrides.map(std::ptr::from_ref),
                    pane.colors.map(std::ptr::from_ref)
                );
                assert!(std::ptr::eq(view.inline_images, pane.inline_images.as_slice()));
                assert_eq!(view.inline_images[0].id, 100 + pane.id);
                assert_eq!(Arc::strong_count(&pane.inline_images), 1);
                assert_eq!(Arc::strong_count(&view.inline_images[0].bgra), 1);
                seen += 1;
            }
            assert_eq!(seen, panes.len());
            let selected = views.get(plan.active_index).expect("active pane");
            assert_eq!(selected.pane_id, panes[active].id);
            assert_eq!(selected.grid.identity(), panes[active].grid.identity());
            assert!(std::ptr::eq(selected.planned, &plan.panes[active]));
            assert!(std::ptr::eq(selected.overrides.unwrap(), &colors[active]));
            assert!(std::ptr::eq(selected.inline_images, panes[active].inline_images.as_slice()));
            assert_eq!(Arc::strong_count(&panes[active].inline_images), 1);
            assert_eq!(Arc::strong_count(&selected.inline_images[0].bgra), 1);
            assert!(views.get(panes.len()).is_none());
        }
    });
    (construction, visits)
}

/// All supported split counts must lend live panes without allocating a per-frame view list.
#[test]
fn pane_view_storage_live_borrows_without_scratch() {
    let calls = [1, 2, 4, 8, 16, 32].map(|count| measure_pane_views(count, false));
    assert_eq!(calls, [(0, 0); 6], "(construction, visits) for live panes");
}

/// Frozen viewports must preserve the same layout and media borrows across assembly passes.
#[test]
fn pane_view_storage_frozen_borrows_without_scratch() {
    let calls = [1, 2, 4, 8, 16, 32].map(|count| measure_pane_views(count, true));
    assert_eq!(calls, [(0, 0); 6], "(construction, visits) for frozen panes");
}

/// Distinguish the text cache's pane table from the per-draw opacity table. A cold
/// text cache must reserve both panes, but starting an unchanged pass must reuse them.
#[test]
fn steady_redraw_text_table_reuses_both_pane_reservations() {
    let mut cache = sonicterm_text::row_glyph_cache::RowGlyphCache::new();
    let drawn = [(7, 26, 80), (9, 26, 80)];
    let ((), cold) = crate::lib_tests::allocations_of(|| cache.begin_frame(&drawn));
    assert!(cold > 0);
    let tracked = cache.tracking_bytes();
    let ((), warm) = crate::lib_tests::allocations_of(|| cache.begin_frame(&drawn));
    assert_eq!((warm, cache.tracking_bytes()), (0, tracked));
    assert!(cache.is_tracked(7) && cache.is_tracked(9));
}

/// Prepare the source and draw lease outside the counter. Repeated handoffs of a
/// one-row edit must issue the current receipt without reallocating either container.
#[test]
fn steady_redraw_edit_handoff_reuses_layers_and_receipts() {
    use sonicterm_render_model::{AckReceipt, AckRows};
    let mut grid = Grid::new(8, 4);
    let home = frame_scratch::ScratchHome::new();
    let mut costs = Vec::new();
    let mut handoff = contracts::HandoffScratch::default();
    for row in [1, 2, 1] {
        grid.clear_dirty();
        grid.row_mut(row)[0].ch = 'X';
        let row = usize::from(row);
        let pane = projected_pane(GridRead::Live(&grid));
        let previous = fallback_pane(grid.revision().wrapping_sub(1), vec![], vec![]);
        let prior = FramePlan::build(fallback_facts(), [previous], None);
        let edit = fallback_pane(grid.revision(), vec![row], strip_records(4));
        let plan = FramePlan::build(fallback_facts(), [edit], Some(&prior.key));
        assert_eq!(plan.mode, RenderMode::Partial);
        let scratch = home.lease();
        let (receipts, receipt_calls) = crate::lib_tests::allocations_of(|| {
            fill_receipts(&plan, std::slice::from_ref(&pane), std::mem::take(&mut handoff.receipts))
        });
        let layers = AssembledLayers {
            surface_width: 240.0,
            surface_height: 160.0,
            subpixel_aa: SubpixelAaMode::Off,
            scratch,
            field_candidates: PresentedFields::default(),
            missing_chars: Vec::new(),
            missing_chrome_chars: Vec::new(),
            gpu_timing: None,
            plan,
            receipts,
            recolor: crate::cursor::RecolorRecord::default(),
            tab_ink: crate::cursor::RecolorBounds::Empty,
        };
        let (assembled, layer_calls) = crate::lib_tests::allocations_of(|| handoff.pack(layers));
        let Assembled::Layers(layers) = assembled else { panic!("missing edit layers") };
        // While the payload travels, neither in-flight allocation counts as retained.
        assert_eq!(handoff.retained(), amount(0, 0));
        let layers = handoff.unpack(layers);
        let slot_bytes = std::mem::size_of::<Option<AssembledLayers>>();
        assert_eq!(handoff.retained(), amount(slot_bytes, 1));
        let expected = AckReceipt::of(0, 7, &grid, AckRows::Rows([row].into_iter().collect()));
        assert_eq!(layers.receipts, [expected]);
        let receipt_bytes = layers.receipts.capacity() * std::mem::size_of::<AckReceipt>();
        handoff.recycle_receipts(layers.receipts);
        assert_eq!(handoff.retained(), amount(slot_bytes + receipt_bytes, 2));
        assert!(handoff.receipts.is_empty());
        costs.push((receipt_calls, layer_calls));
    }
    assert_eq!(costs, [(1, 1), (0, 0), (0, 0)]);
}
