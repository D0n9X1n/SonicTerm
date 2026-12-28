//! Cases for the existing integration target; native event-loop ownership stays in its root.

use super::*;

/// The pane that scrolls most and overhangs its neighbours, at the top left.
const SCROLL_ID: u64 = 11;
/// The pane the seeded sequence types in, at the top right.
const TYPING_ID: u64 = 12;
/// History rows each pane keeps, few enough that the sequence fills them and evicts.
const HISTORY_ROWS: usize = 12;
/// Seeded steps each run draws.
const STEPS: u32 = 90;

/// Four panes in a two by two split with short histories, the typing pane active.
fn quad_scene(layout: &Layout) -> Scene {
    let (left_px, top_px) = (layout.pane.w / 2, layout.pane.h / 2);
    let (right_px, bottom_px) = (layout.pane.w - left_px, layout.pane.h - top_px);
    let rects = [
        PixelRect { x: 0, y: 0, w: left_px, h: top_px },
        PixelRect { x: left_px as i32, y: 0, w: right_px, h: top_px },
        PixelRect { x: 0, y: top_px as i32, w: left_px, h: bottom_px },
        PixelRect { x: left_px as i32, y: top_px as i32, w: right_px, h: bottom_px },
    ];
    let mut scene = single(layout);
    scene.panes = rects
        .into_iter()
        .zip(SCROLL_ID..)
        .map(|(rect, id)| {
            let cols = (rect.w as f32 / layout.cell_w) as u16;
            let rows = (rect.h as f32 / layout.cell_h) as u16;
            let mut grid = Grid::new(cols, rows);
            grid.set_scrollback_limit(HISTORY_ROWS);
            for row in 0..rows {
                write(&mut grid, row, 0, &"MW".repeat(usize::from(cols) / 2));
            }
            ScenePane {
                id,
                rect,
                grid,
                images: Vec::new(),
                active: id == TYPING_ID,
                scrollbar_alpha: 0.0,
            }
        })
        .collect();
    scene.cursor_visible = true;
    scene
}

/// Deterministic numbers, so a failure names a step that fails again.
struct Steps(u64);

impl Steps {
    /// The next number below `bound`.
    fn below(&mut self, bound: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % bound
    }
}

/// Write one styled row at the cursor: wide, combining, italic, underlined and colored cells.
fn styled_line(grid: &mut Grid, seed: u64) {
    let flags = if seed.is_multiple_of(3) { CellFlags::ITALIC } else { CellFlags::empty() };
    let background =
        if seed.is_multiple_of(4) { Color::Indexed((seed % 6) as u8 + 1) } else { Color::Default };
    let skip = (seed % 7) as usize;
    for character in WARM_TEXT.chars().skip(skip).chain("MW".repeat(9).chars()) {
        if usize::from(grid.cursor.col) + 2 >= usize::from(grid.cols) {
            break;
        }
        grid.put_char(character, Color::Default, background, flags);
    }
}

/// Scroll `grid` by `lines` new styled rows from its last row, as output does.
fn scroll_output(grid: &mut Grid, lines: u64, seed: u64) {
    grid.goto(grid.rows - 1, 0);
    for line in 0..lines {
        grid.carriage_return();
        grid.linefeed();
        styled_line(grid, seed.wrapping_add(line));
    }
}

/// What a step changes, applied alike to the candidate's and the oracle's scene and renderer.
#[derive(Clone, Copy, Debug)]
enum Step {
    /// The first pane scrolls, and the glyph attached to its last row overhangs by `overhang`.
    Scroll { lines: u64, seed: u64, overhang: u64 },
    /// The first pane scrolls and the second takes typed text.
    ScrollAndType { lines: u64, seed: u64, col: u16 },
    /// Both left panes scroll at once.
    ScrollTwo { lines: u64, seed: u64 },
    /// The second pane takes typed text alone.
    Type { col: u16 },
    /// The scrollbars of the two left panes take this opacity in tenths while the first pane scrolls. With
    /// those on the right as well, the change would reach from edge to edge and repaint everything.
    Scrollbar { tenths: u8, seed: u64 },
    /// The window gains or loses focus while the first pane scrolls.
    Focus { focused: bool, seed: u64 },
    /// The pane `ahead` places after the active one becomes active.
    Activate { ahead: usize },
    /// The split between the two rows of panes moves.
    Resize { shift_px: u32 },
    /// The first pane scrolls in a frame whose presentation fails; the next one retries.
    Fail { lines: u64, seed: u64 },
}

impl Step {
    fn choose(steps: &mut Steps) -> Self {
        let (lines, seed) = (steps.below(4) + 1, steps.below(1 << 20));
        match steps.below(20) {
            0..=5 => Self::Scroll { lines, seed, overhang: steps.below(3) },
            6..=10 => Self::ScrollAndType { lines, seed, col: steps.below(12) as u16 },
            11 | 12 => Self::ScrollTwo { lines, seed },
            13 | 14 => Self::Type { col: steps.below(12) as u16 },
            15 => Self::Scrollbar { tenths: steps.below(11) as u8, seed },
            16 => Self::Focus { focused: steps.below(2) == 0, seed },
            17 => Self::Activate { ahead: steps.below(3) as usize + 1 },
            18 => Self::Resize { shift_px: steps.below(40) as u32 },
            _ => Self::Fail { lines, seed },
        }
    }

    /// Whether the step scrolls a pane and changes nothing that repaints the whole surface.
    fn narrows(self) -> bool {
        !matches!(self, Self::Type { .. } | Self::Activate { .. } | Self::Resize { .. })
    }

    fn apply(self, renderer: &mut GpuRenderer, scene: &mut Scene, layout: &Layout) {
        if !matches!(self, Self::Type { .. }) {
            // The seam is no part of the frame key, so it may change only when its row is redrawn.
            renderer.__inject_row_glyph(None);
        }
        match self {
            Self::Scroll { lines, seed, overhang } => {
                let pane = &mut scene.panes[0];
                scroll_output(&mut pane.grid, lines, seed);
                // A tall glyph on the last row reaches the pane below, and one on the right edge
                // reaches the pane beside; the next scroll must erase whichever was drawn.
                let bottom_px = pane.rect.bottom() as f32;
                let rect_px = match overhang {
                    0 => None,
                    1 => Some((20.0, bottom_px - layout.cell_h, 9.0, 2.5 * layout.cell_h)),
                    _ => Some((pane.rect.right() as f32 - 5.0, bottom_px - 30.0, 14.0, 12.0)),
                };
                renderer.__inject_row_glyph(rect_px.map(|rect_px| InjectedRowGlyph {
                    pane_id: SCROLL_ID,
                    slot: pane.grid.rows - 1,
                    rect_px,
                    color: INJECTED_COLOR,
                }));
            }
            Self::ScrollAndType { lines, seed, col } => {
                scroll_output(&mut scene.panes[0].grid, lines, seed);
                write(&mut scene.panes[1].grid, 3, col, "edit");
            }
            Self::ScrollTwo { lines, seed } => {
                scroll_output(&mut scene.panes[0].grid, lines, seed);
                scroll_output(&mut scene.panes[2].grid, 1, seed);
            }
            Self::Type { col } => write(&mut scene.panes[1].grid, 5, col, "xyz"),
            Self::Scrollbar { tenths, seed } => {
                for pane in scene.panes.iter_mut().step_by(2) {
                    pane.scrollbar_alpha = f32::from(tenths) / 10.0;
                }
                scroll_output(&mut scene.panes[0].grid, 1, seed);
            }
            Self::Focus { focused, seed } => {
                renderer.set_window_focused(focused);
                scroll_output(&mut scene.panes[0].grid, 1, seed);
            }
            Self::Activate { ahead } => {
                let active = scene.panes.iter().position(|pane| pane.active).unwrap_or(0);
                let index = (active + ahead) % scene.panes.len();
                for (at, pane) in scene.panes.iter_mut().enumerate() {
                    pane.active = at == index;
                }
            }
            Self::Resize { shift_px } => {
                let top_px = layout.pane.h / 2 - shift_px;
                for (at, pane) in scene.panes.iter_mut().enumerate() {
                    let height_px = if at < 2 { top_px } else { layout.pane.h - top_px };
                    pane.rect.y = if at < 2 { 0 } else { top_px as i32 };
                    pane.rect.h = height_px;
                    let rows = (height_px as f32 / layout.cell_h) as u16;
                    pane.grid.resize(pane.grid.cols, rows);
                }
                // A move back to the same split still draws a frame.
                write(&mut scene.panes[1].grid, 2, 0, "edit");
            }
            Self::Fail { lines, seed } => scroll_output(&mut scene.panes[0].grid, lines, seed),
        }
    }
}

/// A seeded sequence over four panes keeps a renderer that narrows equal, after every presented
/// frame, to one that repaints the whole surface: one or two panes scroll through growing and full
/// history with wide, italic and colored text and overhanging glyphs, while another pane takes
/// typed text, scrollbars fade, focus, the active pane and the split move, and presentations fail.
/// A scroll keeps the still panes' pixels unless its ink reaches a row the plan skipped.
pub(super) fn scrolling_pane_repaints_alone(
    _renderer: &mut GpuRenderer,
    _layout: &Layout,
    active: &ActiveEventLoop,
) -> Result<(), String> {
    seeded_panes_match_a_whole_repaint(active, SoftwareRenderMode::Off)
}

/// The same sequence through the GDI presenter, which narrows by the same rules and composes only
/// the changed area of its retained buffer.
pub(super) fn degraded_panes_match_a_whole_repaint(
    _renderer: &mut GpuRenderer,
    _layout: &Layout,
    active: &ActiveEventLoop,
) -> Result<(), String> {
    seeded_panes_match_a_whole_repaint(active, SoftwareRenderMode::Force)
}

/// The presented frame as BGRA bytes and its width: the retained texture, or the GDI buffer.
fn presented_pixels(renderer: &mut GpuRenderer) -> Result<(Vec<u8>, u32), String> {
    if renderer.is_software_render_degraded() {
        let width_px = renderer.surface_size().0;
        return Ok((super::rows::gdi_pixels(renderer)?.concat(), width_px));
    }
    retained_pixels(renderer)
}

fn seeded_panes_match_a_whole_repaint(
    active: &ActiveEventLoop,
    mode: SoftwareRenderMode,
) -> Result<(), String> {
    let (window, mut candidate) = renderer_in_mode(active, mode)?;
    let (_oracle_window, mut oracle) = renderer_in_mode(active, mode)?;
    let degraded = candidate.is_software_render_degraded();
    check(
        degraded == matches!(mode, SoftwareRenderMode::Force),
        &format!("{mode:?} chose its presenter"),
    )?;
    let layout = layout(&candidate, &window);
    for renderer in [&mut candidate, &mut oracle] {
        renderer.set_scrollbar_mode(ScrollbarMode::Auto);
        // Upright and italic text can need different fallback faces, so both are drawn first.
        let mut styled = quad_scene(&layout);
        for seed in 0..6 {
            scroll_output(&mut styled.panes[seed as usize % 4].grid, 3, seed);
        }
        settle_scene(renderer, &mut styled)?;
    }
    let (mut scene, mut full_scene) = (quad_scene(&layout), quad_scene(&layout));
    baseline(&mut candidate, &mut scene)?;
    let generation = scene.font_generation;
    let mut steps = Steps(0x5ca1_ab1e);
    let mut narrowed = 0;
    let mut alone = 0;
    for index in 0..STEPS {
        let step = Step::choose(&mut steps);
        let case = format!("step {index} {step:?}");
        step.apply(&mut candidate, &mut scene, &layout);
        step.apply(&mut oracle, &mut full_scene, &layout);
        if matches!(step, Step::Fail { .. }) {
            let dirty = scene.panes[0].grid.dirty_rows().count();
            candidate.__fail_next_present();
            let (outcome, receipts) = frame_with_receipts(&mut candidate, &mut scene);
            check(
                matches!(outcome, PresentOutcome::Failed(_))
                    && receipts.is_empty()
                    && scene.panes[0].grid.dirty_rows().count() == dirty,
                &format!("{case}: a failed frame keeps every dirty row: {outcome:?}"),
            )?;
        }
        candidate.__enable_emitted_rows();
        let before = counts(&candidate);
        let damage = present(&mut candidate, &mut scene)?;
        let moved = delta(before, counts(&candidate));
        let emitted = candidate.__take_emitted_rows();
        check(scene.font_generation == generation, &format!("{case}: the fonts held still"))?;
        if step.narrows() && !damage.first_frame {
            // The CPU presenter repaints whole for a focus or scrollbar change, which some of
            // these steps carry; the total below still requires most scrolls to narrow.
            check(
                degraded || moved.partial_frames + moved.partial_fallbacks == 1,
                &format!("{case}: the scroll plans a partial frame: {moved:?}"),
            )?;
            narrowed += moved.partial_frames;
            if moved.partial_frames == 1 && damage.is_narrow() {
                let still_rows: usize = emitted
                    .iter()
                    // The active pane's cursor row is always drawn, for the glyphs it recolors.
                    .filter(|(pane_id, _)| *pane_id != SCROLL_ID && *pane_id != TYPING_ID)
                    .map(|(_, slots)| slots.len())
                    .sum();
                // The CPU area's snap margin reaches the first rows of the two panes below.
                alone += u64::from(still_rows <= if degraded { 4 } else { 0 });
            }
        }
        let (narrow_pixels, width_px) = presented_pixels(&mut candidate)?;
        baseline(&mut oracle, &mut full_scene)?;
        let (full_pixels, _) = presented_pixels(&mut oracle)?;
        check(
            first_difference(&narrow_pixels, &full_pixels, width_px).is_none(),
            &format!(
                "{case}: damage {:?}, {moved:?} differs from a full repaint in {:?}",
                damage.damage,
                differing_pixels(&narrow_pixels, &full_pixels, width_px, None)
            ),
        )?;
    }
    println!("{mode:?} scroll frames narrowed={narrowed} alone={alone} of {STEPS}");
    check(
        narrowed > u64::from(STEPS) / 3 && alone > narrowed / 2,
        &format!("most scrolls narrow: {narrowed}, {alone} of them to the scrolled pane alone"),
    )
}
