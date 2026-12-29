//! Native transfers into a real window, read back from the window rather than from the frame, because only the
//! window shows a band that landed in the wrong place.

use super::*;
use sonicterm_render_model::geometry::PixelRect;
use std::sync::{Mutex, MutexGuard, PoisonError};
use windows::{
    core::w,
    Win32::{
        Graphics::Gdi::{
            GetPixel, RedrawWindow, UpdateWindow, RDW_INTERNALPAINT, RDW_INVALIDATE, RDW_UPDATENOW,
        },
        UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
        },
    },
};

/// An odd width, so a band whose rows were read with another stride would be skewed.
const WIDTH: u32 = 61;
const HEIGHT: u32 = 40;
const ROW_BYTES: usize = WIDTH as usize * 4;

/// A visible window of the frame's size. Its class paints over whatever Windows says was uncovered.
/// It holds the lock for as long as it is open, because every window sits at the same place on the screen.
struct TestWindow {
    hwnd: HWND,
    _alone: MutexGuard<'static, ()>,
}

static SCREEN: Mutex<()> = Mutex::new(());

impl TestWindow {
    fn new() -> Self {
        // A failed test leaves nothing behind that the next window could trip over.
        let alone = SCREEN.lock().unwrap_or_else(PoisonError::into_inner);
        let hwnd =
            // SAFETY: creates a window owned by this test thread; STATIC needs no class setup.
            unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST,
                w!("STATIC"),
                w!(""),
                WS_POPUP | WS_VISIBLE,
                40,
                40,
                WIDTH as i32,
                HEIGHT as i32,
                None,
                None,
                None,
                None,
            )
        };
        let hwnd = hwnd.expect("test window");
        let painted =
            // SAFETY: the window is live and owned by this thread.
            unsafe { UpdateWindow(hwnd) };
        // A new window owes its first paint, which would count as an uncovering in every test.
        assert!(painted.as_bool());
        Self { hwnd, _alone: alone }
    }

    /// Send a paint at once: one that uncovers the whole window, or one that only asks for a redraw.
    fn paint(&self, uncovering: bool) {
        let reason = if uncovering { RDW_INVALIDATE } else { RDW_INTERNALPAINT };
        let sent =
            // SAFETY: the window is live and owned by this thread.
            unsafe { RedrawWindow(Some(self.hwnd), None, None, reason | RDW_UPDATENOW) };
        assert!(sent.as_bool());
    }

    /// The rows at which the window shows other pixels than `frame`.
    fn differing_rows(&self, frame: &SoftwareFrame) -> Vec<u32> {
        let hdc =
            // SAFETY: the window is live; the device context is released below.
            unsafe { GetDC(Some(self.hwnd)) };
        let differs = |column: u32, row: u32| {
            let shown =
                // SAFETY: hdc is the device context of the live window.
                unsafe { GetPixel(hdc, column as i32, row as i32) };
            let [red, green, blue, _] = shown.0.to_le_bytes();
            frame.pixel_bgra_at(column, row).is_none_or(|pixel| pixel[..3] != [blue, green, red])
        };
        let rows =
            (0..HEIGHT).filter(|row| (0..WIDTH).any(|column| differs(column, *row))).collect();
        // SAFETY: releases exactly the context taken above.
        unsafe { ReleaseDC(Some(self.hwnd), hdc) };
        rows
    }
}

// Lifecycle: TestWindow drop calls DestroyWindow, which also ends the watch on it.
impl Drop for TestWindow {
    fn drop(&mut self) {
        let _ =
            // SAFETY: this thread created the window and still owns it.
            unsafe { DestroyWindow(self.hwnd) };
    }
}

/// Paint `rows` of `frame` in `color`.
fn edit(frame: &mut SoftwareFrame, rows: std::ops::Range<u32>, color: [f32; 4]) {
    let area = PixelRect { x: 0, y: rows.start as i32, w: WIDTH, h: rows.end - rows.start };
    frame.prepare_area(WIDTH, HEIGHT, color, Some(area)).unwrap();
}

const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];
const GREEN: [f32; 4] = [0.0, 1.0, 0.0, 1.0];
const BLUE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];

/// An edit of the first, last or inner rows sends just those, and the window then shows the whole frame.
#[test]
fn a_band_lands_on_its_own_rows() {
    let window = TestWindow::new();
    let mut frame = SoftwareFrame::new(WIDTH, HEIGHT, RED).unwrap();
    let whole = ROW_BYTES * HEIGHT as usize;
    assert_eq!(
        present_to_hwnd(&frame, window.hwnd, false).unwrap(),
        whole,
        "nothing was sent before"
    );
    assert_eq!(window.differing_rows(&frame), Vec::<u32>::new());
    for (rows, color) in [(0..1, GREEN), (HEIGHT - 1..HEIGHT, BLUE), (7..19, GREEN), (12..13, BLUE)]
    {
        edit(&mut frame, rows.clone(), color);
        assert_eq!(window.differing_rows(&frame), rows.clone().collect::<Vec<_>>(), "not sent yet");
        let sent = present_to_hwnd(&frame, window.hwnd, false).unwrap();
        assert_eq!(sent, rows.len() * ROW_BYTES);
        assert_eq!(window.differing_rows(&frame), Vec::<u32>::new(), "{rows:?}");
    }
    assert_eq!(
        present_to_hwnd(&frame, window.hwnd, true).unwrap(),
        whole,
        "a reblit composed nothing"
    );
}

/// A window that Windows uncovered lost its pixels. The next transfer sends them all, however long after the
/// paint it comes, and the one after that is a band again. A redraw that SonicTerm asked for uncovers nothing.
#[test]
fn an_uncovered_window_gets_every_row() {
    let window = TestWindow::new();
    let mut frame = SoftwareFrame::new(WIDTH, HEIGHT, RED).unwrap();
    present_to_hwnd(&frame, window.hwnd, false).unwrap();
    for (uncovering, color) in [(false, GREEN), (true, BLUE), (false, RED)] {
        window.paint(uncovering);
        window.paint(false);
        edit(&mut frame, 3..5, color);
        let sent_rows = if uncovering { HEIGHT } else { 2 };
        let sent = present_to_hwnd(&frame, window.hwnd, false).unwrap();
        assert_eq!(sent, sent_rows as usize * ROW_BYTES, "uncovering: {uncovering}");
        assert_eq!(window.differing_rows(&frame), Vec::<u32>::new());
    }
}
