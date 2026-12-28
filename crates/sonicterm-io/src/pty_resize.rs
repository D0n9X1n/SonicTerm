use super::*;

/// A PTY's resize: columns, rows, and a cell's width and height in pixels, zero while unknown.
pub type ResizePty = dyn Fn(u16, u16, (u16, u16)) -> Result<()> + Send + Sync;

/// Native resize plus the last size it accepted, under one lock.
struct ResizeState {
    apply: Box<dyn FnMut(PtySize) -> Result<()> + Send>,
    last_applied: Option<PtySize>,
}

/// The size a terminal of `cols` by `rows` cells of `cell_px` pixels reports. A program divides the
/// pixels by the cells, so both come from whole cells; a cell of zero pixels leaves them unknown.
pub(super) fn window_size(cols: u16, rows: u16, cell_px: (u16, u16)) -> PtySize {
    PtySize {
        rows,
        cols,
        pixel_width: cols.saturating_mul(cell_px.0),
        pixel_height: rows.saturating_mul(cell_px.1),
    }
}

/// Build the pty resize callback over the native `apply`, skipping repeat sizes.
///
/// The returned callback holds the `ResizeState` lock across `apply`, so native
/// resizes are serialized and the stored size cannot disagree with the pty.
pub(super) fn resize_callback(
    apply: Box<dyn FnMut(PtySize) -> Result<()> + Send>,
) -> Box<ResizePty> {
    let state = Mutex::new(ResizeState { apply, last_applied: None });
    Box::new(move |cols, rows, cell_px| {
        if cols == 0 || rows == 0 {
            // When: `cols` or `rows` is zero, refuse before `apply` and before `last_applied` moves.
            return Err(anyhow::Error::new(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                format!("refusing pty resize to {cols}x{rows}"),
            )));
        }
        let cell_px = if cfg!(windows) {
            // When: windows has no pixel size to set, a new cell_px alone must not cause a reflow.
            (0, 0)
        } else {
            // When: not windows, the kernel keeps the pixel size beside the cells.
            cell_px
        };
        let size = window_size(cols, rows, cell_px);
        let mut state = state.lock();
        if state.last_applied == Some(size) {
            // When: the request equals `last_applied`, skip a native reflow that would change nothing.
            return Ok(());
        }
        (state.apply)(size)?;
        state.last_applied = Some(size);
        Ok(())
    })
}

#[cfg(test)]
#[path = "pty_resize_tests.rs"]
mod pty_resize_tests;
