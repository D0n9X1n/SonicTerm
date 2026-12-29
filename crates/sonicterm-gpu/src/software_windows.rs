//! Windows-only HWND/HDC bridge for an already-composed CPU frame.

#![cfg(target_os = "windows")]

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::{
    Foundation::HWND,
    Graphics::Gdi::{
        GetDC, ReleaseDC, SetDIBitsToDevice, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
        HDC, RGBQUAD,
    },
};
use winit::window::Window;

use crate::{software_exposure, software_frame::SoftwareFrame};

/// Present a CPU frame through the Windows native bridge, and return how many bytes that sent.
///
/// The window still shows the frame before, so the rows that the last composition wrote are enough. All rows go
/// out for a `reblit`, which composed nothing, and after Windows uncovered any part of the window.
pub(crate) fn present_frame(
    frame: &SoftwareFrame,
    window: &Window,
    reblit: bool,
) -> anyhow::Result<usize> {
    present_to_hwnd(frame, hwnd_for_window(window)?, reblit)
}

fn present_to_hwnd(frame: &SoftwareFrame, hwnd: HWND, reblit: bool) -> anyhow::Result<usize> {
    let uncovered = software_exposure::take(hwnd);
    let rows = if reblit || uncovered {
        0..frame.height()
    } else {
        // When: neither reblit nor uncovered holds, the window shows every row that was not written.
        frame.written_rows()
    };
    let band = Band { width: frame.width(), pixels: frame.row_bytes(rows.clone()), rows };
    let sent =
        // SAFETY: hwnd belongs to the live window; row_bytes returns exactly the initialized pixels of `rows`.
        unsafe { blit_bgra_to_hwnd(hwnd, &band) };
    if sent.is_err() {
        // The window may show anything now, so the next transfer is a complete one.
        software_exposure::note(hwnd);
    }
    sent.map(|()| band.pixels.len())
}

/// Whole rows of a frame, as top-down BGRA pixels.
struct Band<'frame> {
    width: u32,
    rows: std::ops::Range<u32>,
    pixels: &'frame [u8],
}

fn hwnd_for_window(window: &Window) -> anyhow::Result<HWND> {
    let handle = window.window_handle()?;
    match handle.as_raw() {
        RawWindowHandle::Win32(h) => Ok(HWND(h.hwnd.get() as *mut _)),
        _ => anyhow::bail!("window is not a Win32 HWND"),
    }
}

// SAFETY: hwnd must be live; band keeps validated dimensions and initialized storage borrowed through the blit.
unsafe fn blit_bgra_to_hwnd(hwnd: HWND, band: &Band<'_>) -> anyhow::Result<()> {
    let hdc =
        // SAFETY: GetDC only reads hwnd, and reports failure as a null HDC rather than
        // by trapping, which the null check below rejects before any drawing use.
        unsafe { GetDC(Some(hwnd)) };
    if hdc.0.is_null() {
        anyhow::bail!("GetDC failed");
    }
    let result =
        // SAFETY: hdc came from the live hwnd; band preserves its validated extent and storage through this call.
        unsafe { blit_bgra_to_hdc(hdc, band) };
    let _ =
        // SAFETY: releases exactly the hdc GetDC returned, paired with the same hwnd, on
        // every path that reached the acquisition.
        unsafe { ReleaseDC(Some(hwnd), hdc) };
    result
}

// SAFETY: hdc must be valid; band must hold exactly width * rows * 4 initialized BGRA bytes.
unsafe fn blit_bgra_to_hdc(hdc: HDC, band: &Band<'_>) -> anyhow::Result<()> {
    let width = band.width;
    let height = band.rows.len() as u32;
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        bmiColors: [RGBQUAD::default(); 1],
    };
    let rows =
        // SAFETY: bmi describes height rows of width BGRA texels, the same extent the
        // caller guaranteed in pixels; biHeight is negated to read the slice top-down. The band is
        // a bitmap of its own, so its scan lines count from zero wherever it lands in the window.
        unsafe {
        SetDIBitsToDevice(
            hdc,
            0,
            band.rows.start as i32,
            width,
            height,
            0,
            0,
            0,
            height,
            band.pixels.as_ptr() as *const std::ffi::c_void,
            &bmi,
            DIB_RGB_COLORS,
        )
    };
    if rows == 0 {
        anyhow::bail!("SetDIBitsToDevice failed");
    }
    Ok(())
}

#[cfg(test)]
#[path = "software_windows_tests.rs"]
mod software_windows_tests;
