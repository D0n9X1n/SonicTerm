//! Whether Windows uncovered part of a window since its last complete transfer.
//!
//! A frame that changed a few rows sends only those, so the rest of the window must still show the frame before.
//! Windows says that it does not by an update region, which winit validates without passing it on. It does so
//! also when it only notes a paint for later, or when the frame that follows is put off. A comctl32 subclass
//! therefore reads the region first, and the answer waits here for the next transfer.

#![cfg(target_os = "windows")]

use std::{cell::RefCell, collections::HashMap};

use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, WPARAM},
    Graphics::Gdi::GetUpdateRect,
    UI::{
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::{WM_NCDESTROY, WM_PAINT},
    },
};

/// The id this subclass is installed under.
const SUBCLASS_ID: usize = 0x4558_504F;

thread_local! {
    /// This thread's watched windows by HWND value, and whether each was uncovered. No window procedure runs
    /// while it is borrowed.
    static UNCOVERED: RefCell<HashMap<isize, bool>> = RefCell::new(HashMap::new());
}

/// Whether `hwnd` needs all its pixels again, which the caller now sends. The first call starts the watch.
pub(crate) fn take(hwnd: HWND) -> bool {
    let key = hwnd.0 as isize;
    if let Some(uncovered) = UNCOVERED.with_borrow_mut(|windows| windows.insert(key, false)) {
        // When: `uncovered` is known, the window was watched since its last transfer.
        return uncovered;
    }
    let watched =
        // SAFETY: hwnd is a live window of this thread; watch_proc is valid for the whole process and removes
        // itself on WM_NCDESTROY.
        unsafe { SetWindowSubclass(hwnd, Some(watch_proc), SUBCLASS_ID, 0) }.as_bool();
    if !watched {
        // Without a watch every transfer stays complete.
        UNCOVERED.with_borrow_mut(|windows| windows.remove(&key));
    }
    true
}

/// Note that a watched `hwnd` needs all its pixels again.
pub(crate) fn note(hwnd: HWND) {
    UNCOVERED.with_borrow_mut(|windows| {
        if let Some(uncovered) = windows.get_mut(&(hwnd.0 as isize)) {
            *uncovered = true;
        }
    });
}

// SAFETY: Windows calls this only as the subclass procedure of a window that `take` watches, on its thread.
unsafe extern "system" fn watch_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    _subclass_id: usize,
    _data: usize,
) -> LRESULT {
    if message == WM_PAINT {
        // When: message is WM_PAINT, the update region is still there to read.
        let uncovered =
            // SAFETY: hwnd is the window of this call, and no rectangle is asked for.
            unsafe { GetUpdateRect(hwnd, None, false) }.as_bool();
        if uncovered {
            // The paint is not only one that SonicTerm asked for itself.
            note(hwnd);
        }
    } else if message == WM_NCDESTROY {
        // When: message is WM_NCDESTROY, the window ends and its value can name another one later.
        UNCOVERED.with_borrow_mut(|windows| windows.remove(&(hwnd.0 as isize)));
        let _ =
            // SAFETY: hwnd is still valid during WM_NCDESTROY, and this procedure is the one installed.
            unsafe { RemoveWindowSubclass(hwnd, Some(watch_proc), SUBCLASS_ID) };
    }
    // SAFETY: forwards the message that Windows handed to this subclass, unchanged.
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}
