//! Text an input method composes at the terminal cursor, on the CPU presenter's path: each step
//! rewrites only what the text drew before and draws now, with the pixels of a whole frame.

use super::*;

/// Two windows of `count` equal panes over the same content, with the cursor of the last pane at
/// `cursor`: one keeps its buffer, the other is the whole-frame oracle.
fn composing(split: Split, count: u32, size: (u16, u16), cursor: (u16, u16)) -> Composing {
    let (cols, rows) = size;
    let mut grids: Vec<Grid> = (0..count).map(|_| dense(cols, rows)).collect();
    let active = grids.len() - 1;
    grids[active].goto(cursor.0, cursor.1);
    let [mut window, mut whole] = [(); 2].map(|()| Window::new(split, count, cols, rows));
    window.draw_beside(&mut whole, &mut grids, active);
    Composing { window, whole, grids, active }
}

struct Composing {
    window: Window,
    whole: Window,
    grids: Vec<Grid>,
    active: usize,
}

impl Composing {
    /// Present a frame while `text` is composed.
    fn step(&mut self, text: &str) -> Presented {
        self.window.composed = text.to_owned();
        self.window.draw_beside(&mut self.whole, &mut self.grids, self.active)
    }

    /// The pixels `drawn` rewrote.
    fn rewritten(&self, drawn: &Presented) -> u64 {
        let (width_px, height_px) = self.window.surface;
        let whole = PixelRect { x: 0, y: 0, w: width_px, h: height_px };
        let area = drawn.area.unwrap_or(whole);
        u64::from(area.w) * u64::from(area.h)
    }
}

/// Composed text that starts, grows, shrinks, is replaced by wide characters, is only blank, and is
/// cancelled, in one pane and in either kind of split. Every step is a partial frame that leaves
/// the pixels of a whole one and rewrites no more than two lines of text high.
#[test]
fn each_composing_step_rewrites_only_the_text() {
    for (split, count) in [(Split::Stacked, 1), (Split::Stacked, 2), (Split::SideBySide, 2)] {
        let mut scene = composing(split, count, (24, 6), (2, 3));
        for text in ["n", "ni", "nihao", "你好", "你好中", "你", "g", "  ", "ñj", ""] {
            let drawn = scene.step(text);
            let case = format!("{split:?} {count} {text:?} {drawn:?}");
            assert_eq!((drawn.mode, drawn.fell_back), (RenderMode::Partial, false), "{case}");
            let area = drawn.area.unwrap();
            assert!(area.h as f32 <= CELL.1 * 2.0, "{case}");
            assert!(area.w as f32 <= CELL.0 * 9.0, "{case}");
        }
    }
}

/// One line of composed text in an 80 by 24 window rewrites under a fiftieth of the pixels that a
/// whole frame composes.
#[test]
fn a_composing_step_composes_a_small_part_of_the_window() {
    let mut scene = composing(Split::Stacked, 1, (80, 24), (12, 10));
    let surface = u64::from(scene.window.surface.0) * u64::from(scene.window.surface.1);
    for text in ["n", "ni", "ni'h", "ni'hao", "你好", ""] {
        let drawn = scene.step(text);
        let pixels = scene.rewritten(&drawn);
        println!("composing {text:?}: {pixels} of {surface} pixels");
        assert!(pixels * 50 < surface, "{text:?}: {pixels} of {surface}");
    }
}

/// Glyphs that reach past the estimated text width, past their pane into the next one and past the
/// window's edge leave nothing behind when the text shrinks or goes away.
#[test]
fn ink_past_the_estimated_width_or_the_pane_is_erased() {
    let (cols, rows) = (24, 6);
    for (active, col) in [(0, 2), (0, cols - 1), (1, cols - 1)] {
        let mut scene = composing(Split::SideBySide, 2, (cols, rows), (2, 0));
        scene.active = active;
        scene.grids[active].goto(2, col);
        scene.step("");
        let mut past_estimate = false;
        for text in ["mmmmmmmm", "mm", "你好你好", "你", "mmmmmmmmmmmm", ""] {
            let drawn = scene.step(text);
            assert_eq!(drawn.mode, RenderMode::Partial, "{active} {col} {text:?} {drawn:?}");
            let right = scene.window.composed_glyphs_right_px;
            let start = scene.window.rects[active].x as f32 + 2.0 + f32::from(col) * CELL.0;
            past_estimate |= right > start + 1.0 + estimate_badge_text_width(text, FONT_PX) + 2.0;
        }
        assert!(past_estimate, "{active} {col}: no text drew past its estimated width");
    }
}

/// Text with a character no font has is never bounded: its frame and the one that removes it are
/// whole, and the step after them is partial again.
#[test]
fn text_without_a_glyph_repaints_whole() {
    let mut scene = composing(Split::Stacked, 1, (24, 6), (2, 3));
    let modes = ["n", "\u{10fffd}", "n", "ni"].map(|text| scene.step(text).mode);
    let [partial, whole] = [RenderMode::Partial, RenderMode::Full];
    assert_eq!(modes, [partial, whole, whole, partial]);
}

/// Committed text replaces the composed text in one frame, or in two when the echo comes later, and
/// output that arrives while text is composed draws under it. A cursor that moves along the row, to
/// another row or onto a wide character takes the text with it, also while it is hidden and so has
/// no cell in the frame's identity.
#[test]
fn text_follows_a_moving_cursor_and_gives_way_to_its_echo() {
    for shown in [true, false] {
        let mut scene = composing(Split::SideBySide, 2, (24, 6), (2, 3));
        scene.window.cursor_shown = shown;
        scene.step("");
        scene.step("nihao");
        for character in "你好".chars() {
            scene.grids[1].put_char(character, Color::Default, Color::Default, CellFlags::empty());
        }
        assert_eq!(scene.step("").mode, RenderMode::Partial, "commit with its echo");
        scene.step("ma");
        assert_eq!(scene.step("").mode, RenderMode::Partial, "commit before its echo");
        scene.grids[1].put_char('中', Color::Default, Color::Default, CellFlags::empty());
        assert_eq!(scene.step("").mode, RenderMode::Partial, "the echo");
        scene.step("wide 中文");
        for (row, col) in [(2, 12), (4, 12), (0, 0), (5, 23), (3, 9), (3, 8), (3, 7)] {
            scene.grids[1].goto(row, col);
            let drawn = scene.step("wide 中文");
            assert_eq!(drawn.mode, RenderMode::Partial, "{shown} {row} {col} {drawn:?}");
        }
        write_row(&mut scene.grids[1], 3, "output under the text");
        write_row(&mut scene.grids[0], 3, "output beside it");
        assert_eq!(scene.step("wide 中文").mode, RenderMode::Partial, "output");
    }
}

/// Seeded frames that mix composing with edits, cursor moves, scrolls, a hidden cursor and a lost
/// buffer in either pane of both kinds of split. Every buffer equals a whole frame's.
#[test]
fn mixed_composing_frames_match_whole_frames() {
    for split in [Split::Stacked, Split::SideBySide] {
        let (cols, rows) = (12, 5);
        let mut scene = composing(split, 2, (cols, rows), (2, 3));
        let mut random = Random(0x2256);
        let mut narrow = 0;
        for _ in 0..300 {
            let target = random.below(2) as usize;
            let row = random.below(u64::from(rows)) as u16;
            match random.below(12) {
                0 | 1 => edit(&mut scene.grids[target], row, &mut random),
                2 => {
                    let col = random.below(u64::from(cols)) as u16;
                    scene.grids[scene.active].goto(row, col);
                }
                3 => {
                    scene.grids[target].goto(rows - 1, 0);
                    scene.grids[target].linefeed();
                }
                4 => scene.window.cursor_shown = !scene.window.cursor_shown,
                5 if random.below(4) == 0 => scene.window.frame = None,
                _ => {}
            }
            let text = match random.below(8) {
                0 => "",
                1 => "n",
                2 => "ni'hao",
                3 => "你好",
                4 => "mmmmmmmmmm",
                5 => " ",
                _ => &scene.window.composed.clone(),
            };
            narrow += usize::from(scene.step(text).mode == RenderMode::Partial);
        }
        println!("{split:?}: {narrow} narrow frames");
        assert!(narrow > 150, "{split:?}: {narrow}");
    }
}

/// The renderer measures composed text from the cursor, overlay quads and glyphs its own phases
/// pushed, hands the last presented measurement to the planner, and keeps a new one only when its
/// frame presents.
#[test]
fn the_renderer_measures_what_its_phases_drew() {
    let source = crate::core::CORE_SOURCE;
    let assembly = method_body(source, "    pub(super) fn assemble_frame(");
    let order = [
        "previous_preedit: self.last_preedit_ink,",
        "let cursor_start = scratch.quads.len();",
        "self.assemble_selection(",
        "let cursor_quads = cursor_start..scratch.quads.len();",
        "(scratch.overlay_quads.len(), scratch.overlay_glyphs.len());",
        "self.assemble_preedit(",
        "crate::cursor::preedit_ink_bounds(",
        "self.assemble_transients(",
    ]
    .map(|step| assembly.find(step).unwrap_or_else(|| panic!("missing {step}")));
    assert!(order.is_sorted(), "{order:?}");
    let present = method_body(source, "    pub(super) fn present_layers(");
    let refused = present.find("if !matches!(outcome, PresentOutcome::Presented) {").unwrap();
    let kept = present.find("self.last_preedit_ink = preedit_ink;").expect("kept");
    assert!(refused < kept, "an unpresented frame's text is not on screen");
}
