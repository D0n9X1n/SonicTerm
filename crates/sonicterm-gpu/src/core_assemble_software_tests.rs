//! Frames on the CPU presenter's path: the production planner, glyph seam, area rule and compositor
//! over a retained buffer, compared with frames assembled and composed whole.

use super::super::core_tests::*;
use super::*;
use crate::{cursor::RecolorRecord, software_frame::SoftwareFrame};

const CELL: (f32, f32) = (10.5, 20.3);
const CLEAR: [f32; 4] = [0.05, 0.05, 0.08, 1.0];
/// Pixels a pane's rectangle leaves around its cells.
const SLACK_PX: u32 = 4;

/// Size of terminal and composed text, which is what the rig's fonts rasterize at.
const FONT_PX: f32 = 14.0;

/// How the panes of a window share it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Split {
    Stacked,
    SideBySide,
}

/// One CPU-presented window: fonts and caches, ink records, last presented key, retained buffer,
/// recolor and missing-glyph state, for equal panes with ids from 1, and what an input method
/// composes at the active pane's cursor.
struct Window {
    rig: GlyphRig,
    ink: crate::row_ink::RowInkTable,
    key: Option<FrameKey>,
    frame: Option<SoftwareFrame>,
    recolor: RecolorRecord,
    missing: Vec<char>,
    rects: Vec<PixelRect>,
    surface: (u32, u32),
    padding: [f32; 4],
    cursor_shown: bool,
    composed: String,
    composed_ink: crate::cursor::RecolorBounds,
    composed_glyphs_right_px: f32,
}

/// How one presented frame was assembled and composed.
#[derive(Debug)]
struct Presented {
    mode: RenderMode,
    fell_back: bool,
    area: Option<PixelRect>,
    emitted: Vec<usize>,
    cells_hashed: u64,
    receipts: Vec<sonicterm_render_model::AckReceipt>,
}

impl Window {
    fn new(split: Split, panes: u32, cols: u16, rows: u16) -> Self {
        let width_px = (f32::from(cols) * CELL.0).ceil() as u32 + SLACK_PX;
        let height_px = (f32::from(rows) * CELL.1).ceil() as u32 + SLACK_PX;
        let rects = (0..panes)
            .map(|index| {
                let (right, down) = match split {
                    Split::Stacked => (0, index),
                    Split::SideBySide => (index, 0),
                };
                PixelRect {
                    x: (right * width_px) as i32,
                    y: (down * height_px) as i32,
                    w: width_px,
                    h: height_px,
                }
            })
            .collect::<Vec<_>>();
        let last = rects[rects.len() - 1];
        let surface = (last.right() as u32, last.bottom() as u32);
        let mut rig = GlyphRig::new(true);
        rig.atlas = GlyphAtlas::new(1024, 1024);
        rig.cell_size = CELL;
        rig.baseline_y_in_cell = 16.2;
        rig.surface = (surface.0 as f32, surface.1 as f32);
        Self {
            rig,
            ink: Default::default(),
            key: None,
            frame: None,
            recolor: Default::default(),
            missing: Vec::new(),
            rects,
            surface,
            padding: fallback_facts().padding,
            cursor_shown: true,
            composed: String::new(),
            composed_ink: Default::default(),
            composed_glyphs_right_px: 0.0,
        }
    }

    /// Draw `grids`, the pane at `active` with a block cursor and `tall` attached to a row. A frame
    /// that is not `presented` fails after composition, which drops its buffer, key and records.
    fn draw(
        &mut self,
        grids: &[Grid],
        active: usize,
        tall: Option<InjectedRowGlyph>,
        presented: bool,
    ) -> Presented {
        let panes: Vec<FramePane<'_>> = grids
            .iter()
            .zip(&self.rects)
            .enumerate()
            .map(|(index, (grid, rect))| FramePane {
                id: index as u64 + 1,
                rect_px: *rect,
                grid: GridRead::Live(grid),
                live_damage: None,
                viewport_top_abs: None,
                is_active: index == active,
                cursor_style: Default::default(),
                is_broadcast_participant: false,
                scrollbar_alpha: 0.0,
                inline_images: Default::default(),
                inline_media_revision: 0,
                colors: None,
            })
            .collect();
        let history = grids[active].scrollback_len() as u64;
        let shown = self.cursor_shown;
        let cursor =
            drawn_cursor_cell(&grids[active], panes[active].id, history, shown, true, false);
        let (width_px, height_px) = self.surface;
        let (surface_w, surface_h) = self.rig.surface;
        let (outcome, stats) = counted(|| {
            let mut fell_back = false;
            loop {
                let previous = self.key.as_ref().filter(|_| self.frame.is_some());
                let facts = FrameFacts {
                    window: WindowIdentity {
                        width: width_px,
                        height: height_px,
                        cursor_visible: shown,
                        window_focused: true,
                        cursor_cell: cursor,
                        ime_hash: self
                            .composed
                            .bytes()
                            .fold(0, |hash, byte| hash * 31 + u64::from(byte)),
                        overlay_active: !self.composed.is_empty(),
                        preedit: (!self.composed.is_empty()).then(|| {
                            terminal_cursor_cell((&grids[active]).into(), active as u64 + 1)
                        }),
                        ..Default::default()
                    },
                    cell_w: CELL.0,
                    cell_h: CELL.1,
                    vertical_ink_pad: CELL.1.ceil(),
                    degraded: true,
                    previous_recolor: self.recolor,
                    previous_preedit: self.composed_ink,
                    padding: self.padding,
                    ..fallback_facts()
                };
                let inputs = panes.iter().map(|pane| {
                    let top = pane.grid.scrollback_len() as u64;
                    let rows = pane.grid.rows();
                    let records = self.ink.valid_records(pane.id, pane.grid, top, rows, Vec::new());
                    PaneMetadata {
                        prior_ink: changed_ink(&self.ink, previous, pane, &records),
                        ..pane_metadata(pane, records, Vec::new())
                    }
                });
                let mut plan = FramePlan::build(facts, inputs, previous);
                if plan.mode == RenderMode::Noop {
                    // Production keeps the buffer and only remembers the key.
                    self.key = Some(plan.key);
                    return (RenderMode::Noop, false, None, Vec::new(), Vec::new());
                }
                if fell_back {
                    plan.force_full();
                }
                let drawn = panes.iter().zip(&plan.panes);
                let drawn = drawn.map(|(pane, planned)| (planned, pane.grid.cols()));
                begin_glyph_pass(&mut self.rig.cache, &mut self.ink, drawn);
                let (mut glyphs, mut spans, mut missing) = (Vec::new(), Vec::new(), Vec::new());
                let mut cursor_edges = Vec::new();
                for (index, (pane, planned)) in panes.iter().zip(&plan.panes).enumerate() {
                    let snapped = build_snapped_cell_x(planned.layout.x, CELL.0, pane.grid.cols());
                    assemble_pane_glyph_rows(
                        self.rig.shaping(),
                        PaneGlyphRows {
                            pane_id: planned.id,
                            grid: pane.grid,
                            planned,
                            origin: (planned.layout.x, planned.layout.y),
                            snapped_cell_x: &snapped,
                            pane_hovered_url: None,
                        },
                        GlyphFrame {
                            glyph_instances: &mut glyphs,
                            underlines: &mut Vec::new(),
                            missing_tofu: &mut Vec::new(),
                            missing_chars_this_frame: &mut missing,
                            row_spans: &mut spans,
                        },
                        PaneGlyphSinks {
                            row_ink: &mut self.ink,
                            ink_surface: plan.surface,
                            underline_owners: &mut Vec::new(),
                            injected_row_glyph: tall,
                            emitted_slots: None,
                            row_keys: &mut Vec::new(),
                            missing_rows: None,
                            fonts: None,
                        },
                    );
                    if index == active {
                        cursor_edges = snapped;
                    }
                }
                let top_px =
                    plan.panes[active].layout.y + f32::from(grids[active].cursor.row) * CELL.1;
                let sharp = |rect: (f32, f32, f32, f32), color| {
                    let (left, top, width, height) = rect;
                    QuadInstance::sharp(
                        px_to_ndc(left, top, width, height, surface_w, surface_h),
                        color,
                    )
                };
                // Translucent pane dividers show a pixel composed twice.
                let mut quads: Vec<QuadInstance> = self.rects[1..]
                    .iter()
                    .map(|rect| {
                        let (width, height) =
                            if rect.x > 0 { (2.0, surface_h) } else { (surface_w, 2.0) };
                        let rect = (rect.x as f32, rect.y as f32, width, height);
                        sharp(rect, [0.2, 0.0, 0.2, 0.4])
                    })
                    .collect();
                let layout = plan.panes[active].layout;
                let clip = |rect| clip_rect_to_pane(rect, layout.x, layout.y, layout.w, layout.h);
                let cursor_start = quads.len();
                let mut recolor = RecolorRecord::default();
                if let Some(cell) = cursor {
                    // Composed text moves the cursor to its end.
                    let left_px = cursor_edges[usize::from(cell.col)];
                    let cursor_w = cursor_edges[usize::from(cell.col + cell.span)] - left_px;
                    let left_px = left_px
                        + preedit_caret_advance(&self.composed, self.composed.len(), FONT_PX);
                    let block = clip((left_px, top_px, cursor_w, CELL.1));
                    quads.extend(block.map(|rect| sharp(rect, [0.9, 0.7, 0.1, 1.0])));
                    recolor = recolor_cursor_glyphs_in(
                        &mut glyphs,
                        &mut spans,
                        left_px,
                        top_px,
                        cursor_w,
                        CELL.1,
                        surface_w,
                        surface_h,
                        [0.0, 0.0, 0.0, 1.0],
                        true,
                    )
                    .record;
                }
                let (mut overlay_quads, mut overlay_glyphs) = (Vec::new(), Vec::new());
                if preedit_has_visible_ink(&self.composed) {
                    // The geometry the renderer draws composed text with, on a translucent
                    // background, which shows a pixel composed twice.
                    let start_px = cursor_edges[usize::from(grids[active].cursor.col)];
                    let width_px = estimate_badge_text_width(&self.composed, FONT_PX).max(CELL.0);
                    let back = clip(preedit_bg_rect(start_px, top_px, width_px, 2.0, CELL.1));
                    overlay_quads.extend(back.map(|rect| sharp(rect, [0.0, 0.1, 0.1, 0.8])));
                    let scope = crate::chrome_text::MissingChromeScope::enter();
                    let boxes = emit_overlay_text_glyphs(
                        &mut self.rig.atlas,
                        self.rig.stack.as_ref().unwrap(),
                        FONT_PX,
                        FONT_PX,
                        self.rig.raster.as_mut().unwrap(),
                        &self.composed,
                        ChromeColor::rgb(230, 230, 230),
                        ChromeAttrs::default(),
                        start_px + 2.0,
                        top_px + (CELL.1 + FONT_PX * 0.8) * 0.5,
                        [start_px, top_px, width_px, CELL.1],
                        surface_w,
                        surface_h,
                        &mut overlay_glyphs,
                        None,
                    );
                    overlay_quads.extend(boxes);
                    missing.extend(scope.finish());
                }
                self.composed_glyphs_right_px = overlay_glyphs
                    .iter()
                    .map(|glyph| crate::cursor::ndc_rect_px(glyph.rect, surface_w, surface_h))
                    .fold(0.0, |right, (left, _, width, _)| f32::max(right, left + width));
                let composed_ink = if self.composed.is_empty() {
                    crate::cursor::RecolorBounds::Empty
                } else {
                    crate::cursor::preedit_ink_bounds(
                        &quads[cursor_start..],
                        &overlay_quads,
                        &overlay_glyphs,
                        surface_w,
                        surface_h,
                    )
                };
                let stamp = GlyphContentStamp::capture(1, 1, &self.rig.atlas);
                let pass = PassEnd {
                    atlas_stamp_at_start: stamp,
                    atlas_stamp_now: stamp,
                    atlas_evictions_at_start: 0,
                    previous_recolor: self.recolor,
                    current_recolor: recolor,
                    previous_tab_ink: crate::cursor::RecolorBounds::Empty,
                    current_tab_ink: crate::cursor::RecolorBounds::Empty,
                    row_ink: &self.ink,
                    handoff: &mut contracts::HandoffScratch::default(),
                };
                let ended = GpuRenderer::finish_assembly_pass(&mut plan, &panes, pass);
                let fits = self.frame.as_ref().is_some_and(|frame| frame.fits(width_px, height_px));
                let area = plan.software_area(crate::frame_plan::SoftwareEvidence {
                    row_ink: &self.ink,
                    certified: fits && missing.is_empty() && self.missing.is_empty(),
                    drawn: [
                        self.recolor.software_bounds(),
                        recolor.software_bounds(),
                        self.composed_ink,
                        composed_ink,
                    ],
                });
                let receipts = match ended {
                    Ok(receipts) if plan.mode != RenderMode::Partial || area.is_some() => receipts,
                    _ => {
                        assert!(!fell_back, "a whole pass never falls back");
                        fell_back = true;
                        continue;
                    }
                };
                let mut frame = self
                    .frame
                    .take()
                    .unwrap_or_else(|| SoftwareFrame::new(width_px, height_px, CLEAR).unwrap());
                frame.prepare_area(width_px, height_px, CLEAR, area).unwrap();
                let fills = self.rects.iter().zip([[0.1, 0.0, 0.0, 0.9], [0.0, 0.1, 0.0, 0.8]]);
                let fills = fills.map(|(rect, color)| {
                    sharp((rect.x as f32, rect.y as f32, rect.w as f32, rect.h as f32), color)
                });
                frame.replace_quads(&fills.collect::<Vec<_>>());
                let atlas = &self.rig.atlas;
                frame.draw_layers(
                    atlas,
                    atlas,
                    &quads,
                    &[],
                    &glyphs,
                    &overlay_quads,
                    &overlay_glyphs,
                );
                let emitted = plan
                    .panes
                    .iter()
                    .map(|pane| pane.emit_rows.iter().filter(|emit| **emit).count())
                    .collect::<Vec<_>>();
                if presented {
                    self.frame = Some(frame);
                    self.rig.cache.commit_slots();
                    self.ink.commit(plan.drawn_row_counts().as_slice());
                    (self.recolor, self.missing) = (recolor, missing);
                    self.composed_ink = composed_ink;
                    let mode = plan.mode;
                    self.key = Some(plan.key);
                    return (mode, fell_back, area, emitted, receipts);
                }
                self.key = None;
                self.ink.begin_frame();
                self.rig.cache.discard_staged();
                return (plan.mode, fell_back, area, emitted, Vec::new());
            }
        });
        let (mode, fell_back, area, emitted, receipts) = outcome;
        let cells_hashed = stats.row_cells_hashed;
        Presented { mode, fell_back, area, emitted, cells_hashed, receipts }
    }

    /// Draw one frame, and compare its pixels with those of a frame `whole` assembles from nothing.
    fn draw_beside(&mut self, whole: &mut Self, grids: &mut [Grid], active: usize) -> Presented {
        let drawn = self.draw(grids, active, None, true);
        whole.key = None;
        (whole.composed, whole.cursor_shown) = (self.composed.clone(), self.cursor_shown);
        whole.draw(grids, active, None, true);
        let width_px = self.surface.0 as usize;
        let stale = self.pixels().into_iter().zip(whole.pixels()).enumerate();
        let stale = stale.filter(|(_, (kept, fresh))| kept != fresh);
        let stale: Vec<_> =
            stale.map(|(index, pixels)| ((index % width_px, index / width_px), pixels)).collect();
        assert!(stale.is_empty(), "{:?} {drawn:?} differs at {stale:?}", self.composed);
        acknowledge(grids, &drawn);
        drawn
    }

    fn pixels(&self) -> Vec<[u8; 4]> {
        let frame = self.frame.as_ref().expect("a presented buffer");
        (0..self.surface.1)
            .flat_map(|row_px| (0..self.surface.0).map(move |col_px| (col_px, row_px)))
            .map(|(col_px, row_px)| frame.pixel_bgra_at(col_px, row_px).unwrap())
            .collect()
    }
}

/// A grid of dense, mixed text with its dirt still set and room for five history rows.
fn dense(cols: u16, rows: u16) -> Grid {
    let mut grid = Grid::new(cols, rows);
    grid.set_scrollback_limit(5);
    for row in 0..rows {
        let text = "WgjQ│█=>中e\u{301}y".chars().cycle().skip(usize::from(row) % 7);
        write_row(&mut grid, row, &text.take(usize::from(cols) - 3).collect::<String>());
    }
    grid
}

/// Clear the dirt the receipts of a presented frame cover.
fn acknowledge(grids: &mut [Grid], drawn: &Presented) {
    for receipt in &drawn.receipts {
        assert!(receipt.try_apply(&mut grids[receipt.pane_id as usize - 1]));
    }
}

/// A repeatable stream of small numbers.
struct Random(u64);

impl Random {
    fn below(&mut self, bound: u64) -> u64 {
        self.0 =
            self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % bound
    }
}

/// Write one short edit at a random column of `grid`'s row `row`.
fn edit(grid: &mut Grid, row: u16, random: &mut Random) {
    grid.goto(row, random.below(u64::from(grid.cols) - 2) as u16);
    let text = ["M", " ", "中", "│", "█", "e\u{301}", "\u{c1}", "g"][random.below(8) as usize];
    let flags = if random.below(3) == 0 { CellFlags::ITALIC } else { CellFlags::empty() };
    for character in text.chars() {
        grid.put_char(character, Color::Default, Color::Default, flags);
    }
}

/// Seeded frames in one, two and three panes, stacked and side by side: edits in the active and
/// in another pane, a scroll of either through growing, full and cleared history, both at once,
/// rows moved at a fixed history length, ink that leaves its row or pane, and failed, lost and
/// resized buffers. Every presented buffer equals one assembled and composed whole, dirt stays
/// until its rows are shown, and most frames narrow.
#[test]
fn narrow_software_frames_match_whole_frames() {
    let mut all_fallbacks = 0;
    for (split, count) in
        [(Split::Stacked, 1), (Split::Stacked, 2), (Split::SideBySide, 2), (Split::Stacked, 3)]
    {
        let (cols, rows) = (9, 5);
        let mut grids: Vec<Grid> = (0..count).map(|_| dense(cols, rows)).collect();
        let mut window = Window::new(split, count, cols, rows);
        let mut whole = Window::new(split, count, cols, rows);
        let active = grids.len() - 1;
        grids[active].goto(2, 0);
        let first = window.draw(&grids, active, None, true);
        assert_eq!((first.mode, first.area), (RenderMode::Full, None));
        acknowledge(&mut grids, &first);
        let mut random = Random(0x2145);
        let (mut narrow, mut fallbacks, mut bounded_scrolls) = (0, 0, 0);
        let mut tall_row = None;
        for step in 0..250 {
            let target = random.below(u64::from(count)) as usize;
            let action = random.below(8);
            if matches!(action, 0..=3 | 5) {
                let row = if random.below(3) == 0 {
                    [0, rows - 1][random.below(2) as usize]
                } else {
                    grids[target].cursor.row
                };
                edit(&mut grids[target], row, &mut random);
            }
            let scrolled = matches!(action, 4 | 5);
            if scrolled {
                let grid = &mut grids[0];
                for _ in 0..=random.below(3) {
                    grid.goto(rows - 1, 0);
                    grid.linefeed();
                    edit(grid, rows - 1, &mut random);
                }
            }
            match action {
                6 if random.below(3) == 0 => grids[target].clear_scrollback(),
                6 => grids[target].scroll_up(1),
                7 => grids[active].goto(random.below(u64::from(rows)) as u16, 1),
                _ => {}
            }
            let rect = window.rects[target];
            let slot = random.below(u64::from(rows)) as u16;
            let tall = (random.below(6) == 0).then_some(InjectedRowGlyph {
                pane_id: target as u64 + 1,
                slot,
                rect_px: (
                    rect.x as f32 + 60.0,
                    rect.y as f32 + f32::from(slot) * CELL.1 - 30.0,
                    50.0,
                    80.0,
                ),
                color: [1.0, 0.0, 1.0, 1.0],
            });
            // Ink comes and goes only with its row's content, so that row changes with it.
            let owner = tall.map(|glyph| (target, glyph.slot));
            for (pane, slot) in [tall_row, owner].into_iter().flatten() {
                let cursor = grids[pane].cursor;
                edit(&mut grids[pane], slot, &mut random);
                grids[pane].goto(cursor.row, cursor.col);
            }
            tall_row = owner;
            let broken = random.below(20);
            if broken < 3 {
                // A frame can only fail, or lose or outgrow its buffer, when it draws.
                edit(&mut grids[active], 0, &mut random);
            }
            match broken {
                0 => {
                    let dirty = |grids: &[Grid]| -> Vec<Vec<usize>> {
                        grids.iter().map(|grid| grid.dirty_rows().collect()).collect()
                    };
                    let before = dirty(&grids);
                    assert!(window.draw(&grids, active, tall, false).receipts.is_empty());
                    assert_eq!(dirty(&grids), before, "step {step}");
                }
                1 => window.frame = None,
                2 => window.frame = Some(SoftwareFrame::new(40, 30, CLEAR).unwrap()),
                _ => {}
            }
            let drawn = window.draw(&grids, active, tall, true);
            let case = format!("{split:?} {count}, step {step}, action {action}: {drawn:?}");
            whole.key = None;
            let oracle = whole.draw(&grids, active, tall, true);
            assert_eq!((oracle.mode, oracle.area), (RenderMode::Full, None), "{case}");
            if broken < 3 {
                assert_eq!((drawn.mode, drawn.area), (RenderMode::Full, None), "{case}");
            }
            if drawn.mode == RenderMode::Partial {
                narrow += 1;
                assert!(drawn.area.is_some(), "{case}");
                bounded_scrolls += usize::from(scrolled);
            }
            fallbacks += usize::from(drawn.fell_back);
            assert!(window.pixels() == whole.pixels(), "{case}: the retained buffer differs");
            acknowledge(&mut grids, &drawn);
            assert!(grids.iter().all(|grid| grid.dirty_count() == 0), "{case}");
        }
        let seen = format!("{split:?} {count}: {narrow}, {fallbacks}, {bounded_scrolls}");
        println!("narrow, fallbacks, scrolls: {seen}");
        assert!(narrow > 70, "narrow, fallbacks, scrolls: {seen}");
        assert_eq!(bounded_scrolls > 15, count > 1, "narrow, fallbacks, scrolls: {seen}");
        all_fallbacks += fallbacks;
    }
    assert!(all_fallbacks > 8, "{all_fallbacks} fallbacks");
}

/// An edit in the same row hashes the same cells however many still rows the pane has, while a
/// whole frame hashes every one.
#[test]
fn a_one_row_edit_hashes_no_more_cells_in_a_taller_pane() {
    let cols = 12;
    let hashed = [14, 60].map(|rows| {
        let mut grids = [dense(cols, rows)];
        let mut window = Window::new(Split::Stacked, 1, cols, rows);
        grids[0].goto(5, 2);
        let whole = window.draw(&grids, 0, None, true);
        acknowledge(&mut grids, &whole);
        assert_eq!(whole.cells_hashed, u64::from(cols) * u64::from(rows));
        grids[0].put_char('x', Color::Default, Color::Default, CellFlags::empty());
        let edit = window.draw(&grids, 0, None, true);
        assert_eq!((edit.mode, edit.fell_back), (RenderMode::Partial, false));
        edit.cells_hashed
    });
    assert_eq!(hashed[0], hashed[1]);
}

/// Typing beside a still pane rewrites a few rows of the typing pane's width, and a pane that
/// scrolls beside a typing one rewrites no more than both panes' changed parts.
#[test]
fn a_split_rewrites_only_its_changed_part() {
    let (cols, rows) = (20, 12);
    for split in [Split::Stacked, Split::SideBySide] {
        let mut grids = [dense(cols, rows), dense(cols, rows)];
        let mut window = Window::new(split, 2, cols, rows);
        grids[1].goto(1, 0);
        let first = window.draw(&grids, 1, None, true);
        acknowledge(&mut grids, &first);
        let pixels = |area: PixelRect| u64::from(area.w) * u64::from(area.h);
        let surface = u64::from(window.surface.0) * u64::from(window.surface.1);
        grids[1].put_char('x', Color::Default, Color::Default, CellFlags::empty());
        let typed = window.draw(&grids, 1, None, true);
        acknowledge(&mut grids, &typed);
        assert_eq!(typed.mode, RenderMode::Partial);
        assert!(pixels(typed.area.unwrap()) * 5 < surface, "{split:?} {typed:?}");
        assert!(typed.emitted[1] < usize::from(rows), "{split:?} {typed:?}");
        grids[0].goto(rows - 1, 0);
        grids[0].linefeed();
        let scrolled = window.draw(&grids, 1, None, true);
        acknowledge(&mut grids, &scrolled);
        assert_eq!(scrolled.mode, RenderMode::Partial);
        assert_eq!(scrolled.emitted[0], usize::from(rows));
        assert!(pixels(scrolled.area.unwrap()) * 3 < surface * 2, "{split:?} {scrolled:?}");
    }
}

/// A pane smaller than one cell draws its cursor past its own rectangle. Each cursor move in it
/// still leaves the pixels of a whole frame, in a pane too narrow or too short for a cell or
/// without any size, also while the other pane changes.
#[test]
fn a_cursor_leaves_no_trail_beside_a_pane_smaller_than_a_cell() {
    let (cols, rows) = (6, 4);
    for (split, small_px) in
        [(Split::SideBySide, 8), (Split::SideBySide, 0), (Split::Stacked, 16), (Split::Stacked, 0)]
    {
        let small = match split {
            Split::SideBySide => Grid::new(1, rows),
            Split::Stacked => Grid::new(cols, 1),
        };
        let mut grids = [small, dense(cols, rows)];
        let [mut window, mut whole] = [(); 2].map(|()| {
            let mut window = Window::new(split, 2, cols, rows);
            match split {
                Split::SideBySide => {
                    (window.rects[0].w, window.rects[1].x) = (small_px, small_px as i32)
                }
                Split::Stacked => {
                    (window.rects[0].h, window.rects[1].y) = (small_px, small_px as i32)
                }
            }
            window
        });
        for step in 0..4 {
            match split {
                Split::SideBySide => grids[0].goto(step, 0),
                Split::Stacked => grids[0].goto(0, step),
            }
            // An edit of the other pane gives the frame damage of its own beside the cursor's.
            write_row(&mut grids[1], rows - 1, &step.to_string());
            let drawn = window.draw(&grids, 0, None, true);
            whole.key = None;
            whole.draw(&grids, 0, None, true);
            assert!(window.pixels() == whole.pixels(), "{split:?} {small_px} {step}: {drawn:?}");
            acknowledge(&mut grids, &drawn);
        }
    }
}

/// Negative padding moves a pane's cells, and so its cursor, over the pane before it. Each cursor
/// move still leaves the pixels of a whole frame.
#[test]
fn a_cursor_leaves_no_trail_before_a_pane_with_negative_padding() {
    let (cols, rows) = (6, 4);
    // Left, right, top and bottom padding.
    for (split, padding) in
        [(Split::SideBySide, [-4.0, 8.0, 2.0, 2.0]), (Split::Stacked, [2.0, 2.0, -6.0, 10.0])]
    {
        let mut grids = [dense(cols, rows), dense(cols, rows)];
        let [mut window, mut whole] =
            [(); 2].map(|()| Window { padding, ..Window::new(split, 2, cols, rows) });
        for step in 0..4 {
            match split {
                Split::SideBySide => grids[1].goto(step, 0),
                Split::Stacked => grids[1].goto(0, step),
            }
            let drawn = window.draw(&grids, 1, None, true);
            whole.key = None;
            whole.draw(&grids, 1, None, true);
            assert!(window.pixels() == whole.pixels(), "{split:?} {step}: {drawn:?}");
            acknowledge(&mut grids, &drawn);
        }
    }
}

#[cfg(test)]
#[path = "core_assemble_software_tests_preedit_tests.rs"]
mod preedit_tests;
