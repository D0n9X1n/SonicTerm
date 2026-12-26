//! One-row edits on the CPU presenter's path: the production planner, glyph seam, band rule and
//! compositor over a retained buffer, compared with a frame assembled and composed whole.

use super::super::core_tests::*;
use super::*;
use crate::{cursor::RecolorRecord, software_frame::SoftwareFrame};

const COLS: u16 = 12;
const CELL: (f32, f32) = (10.5, 20.3);
const CLEAR: [f32; 4] = [0.05, 0.05, 0.08, 1.0];
const WIDTH_PX: u32 = 130;

/// One CPU-presented window: fonts and caches, ink records, last presented key, retained buffer,
/// recolor and missing-glyph state, for a pane of `rows` rows.
struct Window {
    rig: GlyphRig,
    ink: crate::row_ink::RowInkTable,
    key: Option<FrameKey>,
    frame: Option<SoftwareFrame>,
    recolor: RecolorRecord,
    missing: Vec<char>,
    height_px: u32,
}

/// How one presented frame was assembled and composed.
#[derive(Debug)]
struct Presented {
    mode: RenderMode,
    fell_back: bool,
    band: Option<std::ops::Range<u32>>,
    cells_hashed: u64,
    receipts: Vec<sonicterm_render_model::AckReceipt>,
}

impl Window {
    fn new(rows: u16) -> Self {
        let mut rig = GlyphRig::new(true);
        rig.atlas = GlyphAtlas::new(1024, 1024);
        rig.cell_size = CELL;
        rig.baseline_y_in_cell = 16.2;
        let height_px = (f32::from(rows) * CELL.1).ceil() as u32 + 4;
        rig.surface = (WIDTH_PX as f32, height_px as f32);
        Self {
            rig,
            ink: Default::default(),
            key: None,
            frame: None,
            recolor: Default::default(),
            missing: Vec::new(),
            height_px,
        }
    }

    /// Draw `grid` with a block cursor, `tall` attached to a row. A frame that is not `presented`
    /// fails after composition, which drops its buffer, key and staged records.
    fn draw(&mut self, grid: &Grid, tall: Option<InjectedRowGlyph>, presented: bool) -> Presented {
        let cursor = drawn_cursor_cell(grid, 7, grid.scrollback_len() as u64, true, true, false);
        let pane = FramePane {
            id: 7,
            rect_px: PixelRect { x: 0, y: 0, w: WIDTH_PX, h: self.height_px },
            grid: GridRead::Live(grid),
            live_damage: None,
            viewport_top_abs: None,
            is_active: true,
            cursor_style: Default::default(),
            is_broadcast_participant: false,
            scrollbar_alpha: 0.0,
            inline_images: Default::default(),
            inline_media_revision: 0,
            colors: None,
        };
        let surface = self.rig.surface;
        let (outcome, stats) = counted(|| {
            let mut fell_back = false;
            loop {
                let previous = self.key.as_ref().filter(|_| self.frame.is_some());
                let facts = FrameFacts {
                    window: WindowIdentity {
                        width: WIDTH_PX,
                        height: self.height_px,
                        cursor_visible: true,
                        window_focused: true,
                        cursor_cell: cursor,
                        ..Default::default()
                    },
                    cell_w: CELL.0,
                    cell_h: CELL.1,
                    vertical_ink_pad: CELL.1.ceil(),
                    degraded: true,
                    previous_recolor: self.recolor,
                    ..fallback_facts()
                };
                let top = grid.scrollback_len() as u64;
                let records = self.ink.valid_records(7, grid, top, grid.rows, Vec::new());
                let metadata = pane_metadata(&pane, records, Vec::new());
                let mut plan = FramePlan::build(facts, [metadata], previous);
                if fell_back {
                    plan.force_full();
                }
                begin_pass(&mut self.rig, &mut self.ink, grid, &plan);
                let planned = &plan.panes[0];
                let snapped = build_snapped_cell_x(planned.layout.x, CELL.0, COLS);
                let (mut glyphs, mut spans, mut missing) = (Vec::new(), Vec::new(), Vec::new());
                assemble_pane_glyph_rows(
                    self.rig.shaping(),
                    PaneGlyphRows {
                        pane_id: 7,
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
                let cell = cursor.expect("the cursor is drawn");
                let left_px = snapped[usize::from(cell.col)];
                let top_px = planned.layout.y + f32::from(cell.slot) * CELL.1;
                let cursor_w = snapped[usize::from(cell.col + cell.span)] - left_px;
                let block = QuadInstance::sharp(
                    px_to_ndc(left_px, top_px, cursor_w, CELL.1, surface.0, surface.1),
                    [0.9, 0.7, 0.1, 1.0],
                );
                let recolor = recolor_cursor_glyphs_in(
                    &mut glyphs,
                    &mut spans,
                    left_px,
                    top_px,
                    cursor_w,
                    CELL.1,
                    surface.0,
                    surface.1,
                    [0.0, 0.0, 0.0, 1.0],
                    true,
                )
                .record;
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
                let ended =
                    GpuRenderer::finish_assembly_pass(&mut plan, std::slice::from_ref(&pane), pass);
                let certified = missing.is_empty() && self.missing.is_empty();
                let band = plan.software_rows(crate::frame_plan::SoftwareEvidence {
                    row_ink: &self.ink,
                    certified,
                    recolors: [self.recolor.bounds, recolor.bounds],
                });
                let receipts = match ended {
                    Ok(receipts) if plan.mode != RenderMode::Partial || band.is_some() => receipts,
                    _ => {
                        assert!(!fell_back, "a whole pass never falls back");
                        fell_back = true;
                        continue;
                    }
                };
                let mut frame = self.frame.take().unwrap_or_else(|| {
                    SoftwareFrame::new(WIDTH_PX, self.height_px, CLEAR).unwrap()
                });
                frame.prepare_band(WIDTH_PX, self.height_px, CLEAR, band.clone()).unwrap();
                frame.draw_layers(
                    &self.rig.atlas,
                    &self.rig.atlas,
                    &[block],
                    &[],
                    &glyphs,
                    &[],
                    &[],
                );
                if presented {
                    self.frame = Some(frame);
                    self.rig.cache.commit_slots();
                    self.ink.commit(plan.drawn_row_counts().as_slice());
                    (self.recolor, self.missing) = (recolor, missing);
                    let mode = plan.mode;
                    self.key = Some(plan.key);
                    return (mode, fell_back, band, receipts);
                }
                self.key = None;
                self.ink.begin_frame();
                self.rig.cache.discard_staged();
                return (plan.mode, fell_back, band, Vec::new());
            }
        });
        let (mode, fell_back, band, receipts) = outcome;
        Presented { mode, fell_back, band, cells_hashed: stats.row_cells_hashed, receipts }
    }

    fn pixels(&self) -> Vec<[u8; 4]> {
        let frame = self.frame.as_ref().expect("a presented buffer");
        (0..self.height_px)
            .flat_map(|row_px| (0..WIDTH_PX).map(move |col_px| (col_px, row_px)))
            .map(|(col_px, row_px)| frame.pixel_bgra_at(col_px, row_px).unwrap())
            .collect()
    }
}

/// A grid of dense, mixed text with its dirt still set.
fn dense(rows: u16) -> Grid {
    let mut grid = Grid::new(COLS, rows);
    for row in 0..rows {
        let start = usize::from(row) % 7;
        write_row(
            &mut grid,
            row,
            &"WgjQ│█=>中e\u{301}y".chars().cycle().skip(start).take(9).collect::<String>(),
        );
    }
    grid
}

fn present_and_acknowledge(window: &mut Window, grid: &mut Grid) -> Presented {
    let drawn = window.draw(grid, None, true);
    for receipt in &drawn.receipts {
        assert!(receipt.try_apply(grid));
    }
    drawn
}

/// Seeded edits at every kind of row, with wide, box, combining and erased text, cursor moves
/// inside and between rows, tall ink that leaves the row, a scroll, and failed frames. After every
/// presented frame the retained buffer equals one assembled and composed whole; an edit inside the
/// cursor's row assembles fewer rows than the pane has; a failed frame keeps its dirt and the next
/// one is whole.
#[test]
fn narrow_software_edits_match_whole_frames() {
    let rows = 14;
    let mut grid = dense(rows);
    let mut window = Window::new(rows);
    let mut whole = Window::new(rows);
    grid.goto(5, 0);
    present_and_acknowledge(&mut window, &mut grid);
    let (mut narrow, mut fallbacks) = (0, 0);
    let mut random = 0x2145_u64;
    let mut below = |bound: u64| {
        random =
            random.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        (random >> 33) % bound
    };
    for step in 0..160 {
        let row = grid.cursor.row;
        let moved = match below(10) {
            0 => Some([0, rows - 1, 5, 9][below(4) as usize]).filter(|target| *target != row),
            _ => None,
        };
        grid.goto(moved.unwrap_or(row), below(u64::from(COLS) - 2) as u16);
        let text = ["M", " ", "中", "│", "█", "e\u{301}", "=>", "g"][below(8) as usize];
        for character in text.chars() {
            grid.put_char(character, Color::Default, Color::Default, CellFlags::empty());
        }
        let scrolled = below(25) == 0;
        if scrolled {
            grid.scroll_up(1);
        }
        let tall = (below(8) == 0).then_some(InjectedRowGlyph {
            pane_id: 7,
            slot: grid.cursor.row,
            rect_px: (30.0, f32::from(grid.cursor.row) * CELL.1 - 90.0, 9.0, 190.0),
            color: [1.0, 0.0, 1.0, 1.0],
        });
        let failed = below(12) == 0;
        if failed {
            let dirty: Vec<_> = grid.dirty_rows().collect();
            assert!(window.draw(&grid, tall, false).receipts.is_empty());
            assert_eq!(grid.dirty_rows().collect::<Vec<_>>(), dirty, "step {step}");
        }
        let drawn = window.draw(&grid, tall, true);
        let case = format!("step {step} {:?} {:?} {:?}", drawn.mode, drawn.band, drawn.fell_back);
        whole.key = None;
        let oracle = whole.draw(&grid, tall, true);
        assert_eq!((oracle.mode, oracle.band), (RenderMode::Full, None), "{case}");
        if failed || scrolled || moved.is_some() {
            assert_eq!((drawn.mode, &drawn.band), (RenderMode::Full, &None), "{case}");
        } else if drawn.mode == RenderMode::Partial {
            narrow += 1;
            assert!(drawn.band.is_some(), "{case}");
            assert!(drawn.cells_hashed < u64::from(COLS) * u64::from(rows), "{case}");
        } else {
            fallbacks += usize::from(drawn.fell_back);
            assert!(drawn.fell_back, "{case}");
        }
        assert!(window.pixels() == whole.pixels(), "{case}: the retained buffer differs");
        for receipt in &drawn.receipts {
            assert!(receipt.try_apply(&mut grid));
        }
        assert_eq!(grid.dirty_count(), 0, "{case}");
    }
    assert!(narrow > 60 && fallbacks > 3, "{narrow} narrow, {fallbacks} fallbacks");
}

/// An edit in the same row hashes the same cells however many still rows the pane has, while a
/// whole frame hashes every one.
#[test]
fn a_one_row_edit_hashes_no_more_cells_in_a_taller_pane() {
    let hashed = [14, 60].map(|rows| {
        let mut grid = dense(rows);
        let mut window = Window::new(rows);
        grid.goto(5, 2);
        let whole = present_and_acknowledge(&mut window, &mut grid);
        assert_eq!(whole.cells_hashed, u64::from(COLS) * u64::from(rows));
        grid.put_char('x', Color::Default, Color::Default, CellFlags::empty());
        let edit = present_and_acknowledge(&mut window, &mut grid);
        assert_eq!((edit.mode, edit.fell_back), (RenderMode::Partial, false));
        edit.cells_hashed
    });
    assert_eq!(hashed[0], hashed[1]);
}
