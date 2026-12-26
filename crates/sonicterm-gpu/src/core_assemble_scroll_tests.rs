//! A scrolling pane among still ones, drawn through the production planner, glyph seam and
//! retained draw on the headless device and compared with a whole repaint.

use super::super::core_tests::*;
use super::*;

const COLS: u16 = 6;
const ROWS: u16 = 3;
const PANE_H_PX: u32 = 48;
const PANES: u64 = 3;
const SURFACE: (u32, u32) = (60, PANE_H_PX * PANES as u32);

/// One renderer's state over the shared grids: its fonts and caches, ink records, last presented
/// key and retained target.
struct Side {
    rig: GlyphRig,
    ink: crate::row_ink::RowInkTable,
    key: Option<FrameKey>,
    target: RetainedPixelFixture,
}

/// What one presented frame did.
struct Drawn {
    mode: RenderMode,
    fell_back: bool,
    emitted: Vec<usize>,
    receipts: Vec<sonicterm_render_model::AckReceipt>,
}

impl Side {
    fn new() -> Self {
        let mut rig = GlyphRig::new(false);
        rig.atlas = GlyphAtlas::new(1024, 1024);
        rig.cell_size = (10.0, 16.0);
        rig.baseline_y_in_cell = 12.0;
        rig.surface = (SURFACE.0 as f32, SURFACE.1 as f32);
        let mut target = RetainedPixelFixture::sized(SURFACE.0, SURFACE.1);
        target.upload_glyphs(&mut rig.atlas);
        Self { rig, ink: Default::default(), key: None, target }
    }

    /// Plan, assemble with the fallback, draw and settle one frame of `grids`. `overhang` attaches a
    /// tall glyph to the first pane's last row. A frame that is not `presented` settles as a
    /// failure: it draws nothing and keeps neither key nor records.
    fn draw(
        &mut self,
        grids: &[Grid],
        overhang: Option<InjectedRowGlyph>,
        presented: bool,
    ) -> Drawn {
        let panes: Vec<FramePane<'_>> = grids
            .iter()
            .enumerate()
            .map(|(index, grid)| FramePane {
                id: index as u64 + 1,
                rect_px: PixelRect {
                    x: 0,
                    y: (index as u32 * PANE_H_PX) as i32,
                    w: SURFACE.0,
                    h: PANE_H_PX,
                },
                grid: GridRead::Live(grid),
                live_damage: None,
                viewport_top_abs: None,
                is_active: index == 1,
                cursor_style: Default::default(),
                is_broadcast_participant: false,
                scrollbar_alpha: 0.0,
                inline_images: Default::default(),
                inline_media_revision: 0,
                colors: None,
            })
            .collect();
        let mut fell_back = false;
        loop {
            let previous = self.key.as_ref();
            let facts = FrameFacts {
                window: WindowIdentity {
                    width: SURFACE.0,
                    height: SURFACE.1,
                    ..Default::default()
                },
                cell_h: 16.0,
                padding: [0.0; 4],
                ..fallback_facts()
            };
            // Production gathers no records on the forced pass, so neither does this one.
            let gathers = partial_ink_possible(fell_back, false, false, previous);
            let inputs = panes.iter().map(|pane| {
                let top = pane.grid.scrollback_len() as u64;
                let rows = if gathers { pane.grid.rows() } else { 0 };
                let records = self.ink.valid_records(pane.id, pane.grid, top, rows, Vec::new());
                let prior_ink =
                    gathers.then(|| changed_ink(&self.ink, previous, pane, &records)).flatten();
                PaneMetadata { prior_ink, ..pane_metadata(pane, records, Vec::new()) }
            });
            let mut plan = FramePlan::build(facts, inputs, previous);
            if fell_back {
                plan.force_full();
            }
            let drawn =
                panes.iter().zip(&plan.panes).map(|(pane, planned)| (planned, pane.grid.cols()));
            begin_glyph_pass(&mut self.rig.cache, &mut self.ink, drawn);
            let mut glyphs = Vec::new();
            for (pane, planned) in panes.iter().zip(&plan.panes) {
                let snapped = build_snapped_cell_x(planned.layout.x, 10.0, COLS);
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
                        missing_chars_this_frame: &mut Vec::new(),
                        row_spans: &mut Vec::new(),
                    },
                    PaneGlyphSinks {
                        row_ink: &mut self.ink,
                        ink_surface: plan.surface,
                        underline_owners: &mut Vec::new(),
                        injected_row_glyph: overhang,
                        emitted_slots: None,
                        row_keys: &mut Vec::new(),
                        missing_rows: None,
                        fonts: None,
                    },
                );
            }
            let stamp = GlyphContentStamp::capture(1, 1, &self.rig.atlas);
            let mut handoff = contracts::HandoffScratch::default();
            let pass = PassEnd {
                atlas_stamp_at_start: stamp,
                atlas_stamp_now: stamp,
                atlas_evictions_at_start: 0,
                previous_recolor: Default::default(),
                current_recolor: Default::default(),
                previous_tab_ink: crate::cursor::RecolorBounds::Empty,
                current_tab_ink: crate::cursor::RecolorBounds::Empty,
                row_ink: &self.ink,
                handoff: &mut handoff,
            };
            let receipts = match GpuRenderer::finish_assembly_pass(&mut plan, &panes, pass) {
                Ok(receipts) => receipts,
                Err(exit) => {
                    assert!(matches!(exit, Assembled::PartialFallback) && !fell_back);
                    fell_back = true;
                    continue;
                }
            };
            let emitted = plan
                .panes
                .iter()
                .map(|pane| pane.emit_rows.iter().filter(|emit| **emit).count())
                .collect();
            if !presented {
                self.key = None;
                self.ink.begin_frame();
                self.rig.cache.discard_staged();
                return Drawn { mode: plan.mode, fell_back, emitted, receipts: Vec::new() };
            }
            // The texture made for the empty atlas keeps every earlier tile; only new ones upload.
            self.target.glyph_upload.sync(
                &self.target.device,
                &self.target.queue,
                &mut self.rig.atlas,
            );
            self.target.draw_glyphs(
                plan.first_frame,
                plan.damage,
                reset_background(1.0),
                &[],
                &glyphs,
            );
            self.rig.cache.commit_slots();
            self.ink.commit(plan.drawn_row_counts().as_slice());
            let mode = plan.mode;
            self.key = Some(plan.key);
            return Drawn { mode, fell_back, emitted, receipts };
        }
    }
}

/// Text whose glyphs are wide, italic, joined or combining, from a rotating start.
fn output_line(grid: &mut Grid, seed: usize) {
    let flags = if seed.is_multiple_of(2) { CellFlags::ITALIC } else { CellFlags::empty() };
    for character in "Wf=>jQ中gMe\u{301}y│█".chars().cycle().skip(seed % 13).take(5) {
        if grid.cursor.col + 2 <= COLS {
            grid.put_char(character, Color::Default, Color::Default, flags);
        }
    }
}

fn scroll_line(grid: &mut Grid, seed: usize) {
    grid.goto(ROWS - 1, 0);
    grid.carriage_return();
    grid.linefeed();
    output_line(grid, seed);
}

/// Clear the dirt a presented frame's receipts cover.
fn acknowledge(grids: &mut [Grid], drawn: &Drawn) {
    for receipt in &drawn.receipts {
        assert!(receipt.try_apply(&mut grids[receipt.pane_id as usize - 1]));
    }
}

/// Three stacked panes: the first scrolls through growing and full history, the second types now
/// and then, the third stands still, the scrolled row sometimes overhangs its pane and some frames
/// fail. After every presented frame the retained pixels match a whole repaint by a second
/// renderer; the third pane assembles no row for a scroll that does not fall back; a failed frame leaves
/// every dirty row dirty.
#[test]
fn scrolled_pane_frames_match_a_whole_repaint() {
    let mut grids: Vec<Grid> = (0..PANES)
        .map(|index| {
            let mut grid = Grid::new(COLS, ROWS);
            grid.set_scrollback_limit(5);
            for row in 0..ROWS {
                grid.goto(row, 0);
                output_line(&mut grid, index as usize + usize::from(row));
            }
            grid
        })
        .collect();
    let (mut candidate, mut oracle) = (Side::new(), Side::new());
    let first = candidate.draw(&grids, None, true);
    assert_eq!(first.mode, RenderMode::Full);
    acknowledge(&mut grids, &first);
    let (mut alone, mut fallbacks) = (0, 0);
    for step in 0..36usize {
        for line in 0..=step % 3 {
            scroll_line(&mut grids[0], step * 3 + line);
        }
        // The pane below types tall glyphs into its first row, whose ink reaches up into this one.
        let typed = step % 4 == 1;
        if typed {
            let tall = ['\u{c1}', '中', 'W'][step / 4 % 3];
            grids[1].goto((step / 12 % 2) as u16, (step % 5) as u16);
            grids[1].put_char(tall, Color::Default, Color::Default, CellFlags::ITALIC);
        }
        let overhang = (step % 6 == 2).then_some(InjectedRowGlyph {
            pane_id: 1,
            slot: ROWS - 1,
            rect_px: (12.0, 34.0, 9.0, 30.0),
            color: [1.0, 0.0, 1.0, 1.0],
        });
        let failed = step % 9 == 5;
        if failed {
            let dirty: Vec<_> = grids[0].dirty_rows().collect();
            assert!(candidate.draw(&grids, overhang, false).receipts.is_empty());
            assert_eq!(grids[0].dirty_rows().collect::<Vec<_>>(), dirty, "step {step}");
        }
        let drawn = candidate.draw(&grids, overhang, true);
        if failed || drawn.fell_back {
            assert_eq!(drawn.mode, RenderMode::Full, "step {step}");
            fallbacks += usize::from(drawn.fell_back);
        } else {
            assert_eq!(drawn.mode, RenderMode::Partial, "step {step}");
            assert_eq!(drawn.emitted[0], usize::from(ROWS), "step {step}");
            // Typing damages down to the third pane, whose first row's ink can reach up into it.
            assert!(typed || drawn.emitted[2] == 0, "step {step}");
            // A tall glyph typed earlier keeps the second pane's first row under this damage.
            alone += usize::from(drawn.emitted[1] <= 1 && drawn.emitted[2] == 0);
        }
        oracle.key = None;
        assert_eq!(oracle.draw(&grids, overhang, true).mode, RenderMode::Full);
        let (narrow, full) = (candidate.target.pixels(), oracle.target.pixels());
        // A partial frame draws the background a whole one clears, and an adapter may round the two
        // one step apart. Stale ink differs by far more.
        let differing: Vec<_> = (0..full.len())
            .filter(|index| !pixels_close(narrow[*index], full[*index]))
            .map(|index| {
                let (row_px, col_px) = (index / SURFACE.0 as usize, index % SURFACE.0 as usize);
                (col_px, row_px, narrow[index], full[index])
            })
            .take(6)
            .collect();
        assert!(differing.is_empty(), "step {step} {:?}: {differing:?}", drawn.emitted);
        acknowledge(&mut grids, &drawn);
        assert!(grids.iter().all(|grid| grid.dirty_count() == 0), "step {step}");
    }
    assert!(alone > 10 && fallbacks > 0, "{alone} alone, {fallbacks} fallbacks");
}

/// A tall glyph typed into, and then erased from, the first row of a pane reaches the pane above it.
/// Both frames repaint those pixels, whether the pane above scrolls in the same frame or stands
/// still, and a later unchanged pane keeps no trace.
#[test]
fn an_edit_beside_another_pane_repaints_its_overhang() {
    for scrolls in [true, false] {
        for tall in ['\u{c1}', '中', 'W'] {
            let mut grids: Vec<Grid> = (0..PANES).map(|_| Grid::new(COLS, ROWS)).collect();
            let (mut candidate, mut oracle) = (Side::new(), Side::new());
            let first = candidate.draw(&grids, None, true);
            acknowledge(&mut grids, &first);
            for (step, character) in [tall, ' ', tall].into_iter().enumerate() {
                if scrolls {
                    // The last pane scrolls, so only the edit can damage the first one.
                    scroll_line(&mut grids[2], step);
                }
                grids[1].goto(0, 2);
                grids[1].put_char(character, Color::Default, Color::Default, CellFlags::ITALIC);
                let drawn = candidate.draw(&grids, None, true);
                assert!(drawn.fell_back || drawn.mode == RenderMode::Partial);
                oracle.key = None;
                oracle.draw(&grids, None, true);
                let (narrow, full) = (candidate.target.pixels(), oracle.target.pixels());
                let stale = (0..full.len()).filter(|at| !pixels_close(narrow[*at], full[*at]));
                assert_eq!(stale.count(), 0, "scrolls {scrolls}, {tall} step {step}");
                acknowledge(&mut grids, &drawn);
            }
        }
    }
}

/// One edit erases a glyph that reached the pane above and draws one that reaches the pane below, so
/// the pass falls back. The forced pass knows no earlier ink and must still clear the erased glyph.
#[test]
fn a_fallback_clears_ink_the_forced_pass_has_no_record_of() {
    let mut grids: Vec<Grid> = (0..PANES).map(|_| Grid::new(COLS, ROWS)).collect();
    grids[1].goto(0, 2);
    grids[1].put_char('\u{c1}', Color::Default, Color::Default, CellFlags::ITALIC);
    grids[2].put_char('█', Color::Default, Color::Default, CellFlags::empty());
    let (mut candidate, mut oracle) = (Side::new(), Side::new());
    let first = candidate.draw(&grids, None, true);
    acknowledge(&mut grids, &first);
    grids[1].goto(0, 2);
    grids[1].put_char(' ', Color::Default, Color::Default, CellFlags::empty());
    grids[1].goto(ROWS - 1, 0);
    grids[1].put_char('g', Color::Default, Color::Default, CellFlags::empty());
    let descender = Some(InjectedRowGlyph {
        pane_id: 2,
        slot: ROWS - 1,
        rect_px: (0.0, 84.0, 9.0, 20.0),
        color: [1.0, 0.0, 1.0, 1.0],
    });
    let drawn = candidate.draw(&grids, descender, true);
    assert!(drawn.fell_back && drawn.mode == RenderMode::Full);
    oracle.draw(&grids, descender, true);
    let (narrow, full) = (candidate.target.pixels(), oracle.target.pixels());
    let stale = (0..full.len()).filter(|index| !pixels_close(narrow[*index], full[*index]));
    assert_eq!(stale.count(), 0);
}

/// Retiring a pane's caches, as a tab leaving its window does, drops its records but not the frame
/// key. If the pane then comes back, an erased glyph's old ink is unknown and everything repaints.
#[test]
fn an_edit_without_ink_records_repaints_the_surface() {
    let mut grids: Vec<Grid> = (0..PANES).map(|_| Grid::new(COLS, ROWS)).collect();
    grids[1].goto(0, 2);
    grids[1].put_char('\u{c1}', Color::Default, Color::Default, CellFlags::ITALIC);
    let (mut candidate, mut oracle) = (Side::new(), Side::new());
    let first = candidate.draw(&grids, None, true);
    acknowledge(&mut grids, &first);
    candidate.ink.drop_pane(2);
    grids[1].goto(0, 2);
    grids[1].put_char(' ', Color::Default, Color::Default, CellFlags::empty());
    let drawn = candidate.draw(&grids, None, true);
    assert_eq!((drawn.mode, drawn.fell_back), (RenderMode::Full, false));
    oracle.draw(&grids, None, true);
    let (narrow, full) = (candidate.target.pixels(), oracle.target.pixels());
    let stale = (0..full.len()).filter(|index| !pixels_close(narrow[*index], full[*index]));
    assert_eq!(stale.count(), 0);
}
