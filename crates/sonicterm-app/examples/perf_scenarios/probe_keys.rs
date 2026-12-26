//! Native key messages for the typing that measures a real key press.
//!
//! winit builds a key event only from a window message, so the harness posts `WM_KEYDOWN` and
//! `WM_KEYUP` to its own window. The message queue, winit's translation and the App's key handler all
//! run as for a pressed key. Posting reaches only that window; no other application sees input.

use super::*;
use winit::keyboard::{Key, KeyLocation};

/// The virtual-key code of a typed character: letters share their capital's code, digits their own.
#[cfg(any(windows, test))]
fn virtual_key(character: char) -> Option<u16> {
    character.is_ascii_alphanumeric().then(|| character.to_ascii_uppercase() as u16)
}

/// The message data of one key transition: a repeat count of one, the scan code and, for a release,
/// the previous-state and transition bits.
#[cfg(any(windows, test))]
fn key_data(scan_code: u32, pressed: bool) -> isize {
    let transition = if pressed { 0 } else { 0b11 << 30 };
    (1 | (scan_code << 16) | transition) as isize
}

/// A posted key transition whose event has not arrived.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PostedKey {
    character: char,
    state: ElementState,
}

impl PostedKey {
    /// Whether an arriving key event is this transition: another key, one on the numeric keypad, the
    /// other direction or a held key's repeat came from the keyboard, not from the harness.
    pub(super) fn is_event(
        self,
        (logical, location): (&Key, KeyLocation),
        state: ElementState,
        repeat: bool,
    ) -> bool {
        let same_key = matches!(logical, Key::Character(text)
            if text.chars().eq(std::iter::once(self.character)));
        same_key && location == KeyLocation::Standard && state == self.state && !repeat
    }
}

impl Probe {
    /// Press `character`'s key; a failure ends the run.
    pub(super) fn post_key(&mut self, event_loop: &ActiveEventLoop, character: char) {
        self.post_transition(event_loop, PostedKey { character, state: ElementState::Pressed });
    }

    /// The posted transition reached the App, so a press is followed by its release. Posted earlier,
    /// the release would overtake the character message Windows adds behind the press.
    pub(super) fn posted_key_arrived(&mut self, event_loop: &ActiveEventLoop) {
        let arrived = self.posted_key.take();
        if let Some(PostedKey { character, state: ElementState::Pressed }) = arrived {
            let released = PostedKey { character, state: ElementState::Released };
            self.post_transition(event_loop, released);
        }
    }

    /// Why the ending phase is invalid when its last posted transition never arrived: no later key
    /// would report the loss, and its sample measured nothing.
    pub(super) fn lost_key_problem(&self) -> Option<String> {
        self.posted_key.map(|key| format!("the phase ended before {key:?} arrived"))
    }

    fn post_transition(&mut self, event_loop: &ActiveEventLoop, key: PostedKey) {
        if self.posted_key.is_some() {
            // When: posted_key is still set, its event was lost, so later samples would measure another key.
            self.invalidate(event_loop, "a posted key never arrived".to_owned());
            return;
        }
        match self.post_key_message(key) {
            Ok(()) => self.posted_key = Some(key),
            Err(reason) => self.invalidate(event_loop, format!("could not post a key: {reason}")),
        }
    }

    #[cfg(windows)]
    fn post_key_message(&self, posted: PostedKey) -> Result<(), String> {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
        use windows::Win32::UI::Input::KeyboardAndMouse::{MapVirtualKeyW, MAPVK_VK_TO_VSC};
        use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_KEYDOWN, WM_KEYUP};
        let key = virtual_key(posted.character).ok_or("the character has no key of its own")?;
        let window = self.app.main_window().ok_or("there is no window")?;
        let handle = window.window_handle().map_err(|error| error.to_string())?;
        let RawWindowHandle::Win32(handle) = handle.as_raw() else {
            return Err("the window has no Win32 handle".into());
        };
        let scan_code =
            // SAFETY: MapVirtualKeyW takes `key` by value and only reads the thread's keyboard layout.
            unsafe { MapVirtualKeyW(u32::from(key), MAPVK_VK_TO_VSC) };
        let pressed = posted.state == ElementState::Pressed;
        let message = if pressed { WM_KEYDOWN } else { WM_KEYUP };
        // SAFETY: window owns this HWND for the whole call, and the message carries only scalars.
        unsafe {
            PostMessageW(
                Some(HWND(handle.hwnd.get() as *mut _)),
                message,
                WPARAM(usize::from(key)),
                LPARAM(key_data(scan_code, pressed)),
            )
        }
        .map_err(|error| error.to_string())
    }

    #[cfg(not(windows))]
    fn post_key_message(&self, _posted: PostedKey) -> Result<(), String> {
        Err("only Windows posts key messages".into())
    }
}

#[cfg(test)]
#[path = "probe_keys_tests.rs"]
mod probe_keys_tests;
