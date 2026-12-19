//! A render attempt may delay eviction of two unused discovered faces, never a shaping operation.

use super::{ftwrap, harfbuzz, FontPair, HarfbuzzShaper, ParsedFont, Presentation, USE_OT_FACE};
use crate::shaper::body_diagnostics;
use std::cell::{Cell, RefCell, RefMut};
use std::rc::{Rc, Weak};

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Load {
    flags: i32,
    variation: u32,
    dpi: u32,
}

impl Load {
    fn for_handle(handle: &ParsedFont, dpi: u32) -> Self {
        // Global defaults can change independently of this shaper's immutable per-face overrides.
        let (flags, _) = ftwrap::compute_load_flags_from_config(
            handle.freetype_load_flags,
            handle.freetype_load_target,
            handle.freetype_render_target,
            Some(dpi),
        );
        Self { flags, variation: handle.handle.variation, dpi }
    }
}

struct Deferred {
    // The weak chain identifies a shaper incarnation without extending any native lifetime.
    fonts: Weak<[RefCell<Option<FontPair>>]>,
    index: usize,
    serial: u64,
}

thread_local! {
    static IN_ATTEMPT: Cell<bool> = const { Cell::new(false) };
    static DEFERRED: RefCell<[Option<Deferred>; 2]> = const { RefCell::new([None, None]) };
}

/// Drain before diagnostics are swapped, both on nested entry and on every scope exit.
pub(in crate::shaper) fn set_attempt(enabled: bool) -> bool {
    for pending in DEFERRED.take().into_iter().flatten() {
        if let Some(fonts) = pending.fonts.upgrade() {
            discard(&fonts[pending.index], pending.serial);
        }
    }
    IN_ATTEMPT.replace(enabled)
}

fn discard(slot: &RefCell<Option<FontPair>>, serial: u64) {
    // A recursive call may have promoted the face or installed a different pair in this slot.
    let removed = slot.borrow_mut().take_if(|pair| pair.serial == serial && !pair.shaped_any);
    if removed.is_some() {
        body_diagnostics::note_discovered_unload();
    }
}

impl Deferred {
    fn matches(&self, shaper: &HarfbuzzShaper, index: usize) -> bool {
        self.index == index && self.fonts.ptr_eq(&Rc::downgrade(&shaper.fonts))
    }
}

impl HarfbuzzShaper {
    /// A metrics access is not a shape: it can change the native size behind HarfBuzz's back.
    fn check_deferred(&self, index: usize, size: Option<f64>, dpi: u32) {
        let pending = DEFERRED.with_borrow_mut(|entries| {
            let entry = entries
                .iter_mut()
                .find(|entry| entry.as_ref().is_some_and(|pending| pending.matches(self, index)))?;
            let pending = entry.as_ref()?;
            let handle = &self.handles[index];
            let slot = self.fonts[index].borrow();
            if slot.as_ref().is_some_and(|pair| {
                pair.serial == pending.serial
                    && size.is_some_and(|size| {
                        let point_size = size * handle.scale.unwrap_or(1.);
                        *pair.last_size_and_dpi.borrow() == Some((point_size, dpi))
                    })
                    && pair.load == Load::for_handle(handle, dpi)
            }) {
                // When: the pending shape has the same load context, leave it registered until promotion or scope exit.
                return None;
            }
            entry.take()
        });
        if let Some(pending) = pending {
            discard(&self.fonts[index], pending.serial);
        }
    }

    /// Load a shaping slot at `size`, or a metrics slot when no shape size is supplied.
    pub(super) fn load_fallback(
        &self,
        font_idx: usize,
        dpi: u32,
        size: Option<f64>,
    ) -> anyhow::Result<Option<RefMut<'_, FontPair>>> {
        let Some(slot) = self.fonts.get(font_idx) else {
            // When: font_idx is past the last slot, the fallback chain is exhausted.
            return Ok(None);
        };
        if font_idx >= self.configured_handle_count && IN_ATTEMPT.get() {
            self.check_deferred(font_idx, size, dpi);
        }
        let mut pair = slot.borrow_mut();
        if pair.is_none() {
            // When: the slot is empty, install only a fully opened native pair, never a failed attempt.
            let handle = &self.handles[font_idx];
            let mut cold = body_diagnostics::OperationTimer::cold(
                &handle.handle,
                self.handles.as_ptr() as usize,
                dpi,
            );
            log::trace!(target: "sonicterm_font::payload", "shaper wants {} {:?}", font_idx, handle);
            let face = self.lib.face_from_locator(&handle.handle)?;
            let load = Load::for_handle(handle, dpi);
            let font = if USE_OT_FACE {
                harfbuzz::Font::from_locator(&handle.handle)?
            } else {
                // When: USE_OT_FACE is off, HarfBuzz uses the same FreeType load flags checked on reuse.
                let mut font =
                    // SAFETY: face owns a live FreeType face; HarfBuzz takes its own reference before the pair is installed.
                    unsafe { harfbuzz::Font::new(face.face) };
                font.set_load_flags(load.flags);
                font
            };
            let features = match &handle.harfbuzz_features {
                Some(features) => features
                    .iter()
                    .filter_map(|feature| harfbuzz::feature_from_string(feature).ok())
                    .collect(),
                None => self.features.clone(),
            };
            let serial = self.next_serial.get();
            self.next_serial.set(serial + 1);
            *pair = Some(FontPair {
                serial,
                load,
                face,
                font: RefCell::new(font),
                shaped_any: false,
                presentation: if handle.assume_emoji_presentation {
                    Presentation::Emoji
                } else {
                    Presentation::Text
                },
                features,
                last_size_and_dpi: RefCell::new(None),
            });
            if let Some(timer) = cold.as_mut() {
                timer.opened();
            }
            #[cfg(test)]
            super::FACES_OPENED.set(super::FACES_OPENED.get() + 1);
        }
        let mut pair = RefMut::map(pair, |pair| pair.as_mut().unwrap());
        if pair.load.dpi != dpi {
            // A resident face can cross the hinting threshold. Changing its native size alone
            // does not update HarfBuzz's FreeType load flags or the advances they select.
            let load = Load::for_handle(&self.handles[font_idx], dpi);
            if !USE_OT_FACE {
                pair.font.get_mut().set_load_flags(load.flags);
            }
            pair.load = load;
        }
        Ok(Some(pair))
    }

    /// Recheck the pair after recursive fallback, without holding any borrow across shaping.
    pub(super) fn finish_shape(&self, index: usize, serial: u64, direct: usize, dpi: u32) {
        let slot = &self.fonts[index];
        let mut current = slot.borrow_mut();
        let Some(pair) = current.as_mut().filter(|pair| pair.serial == serial && !pair.shaped_any)
        else {
            // When: recursion replaced or promoted this pair, the outer shape no longer decides its lifetime.
            return;
        };
        if direct != 0 {
            // When: a direct cluster used the pair, it stays resident even if a prior run deferred it.
            pair.shaped_any = true;
            if index >= self.configured_handle_count && IN_ATTEMPT.get() {
                DEFERRED.with_borrow_mut(|entries| {
                    for entry in entries {
                        entry.take_if(|pending| {
                            pending.serial == serial && pending.matches(self, index)
                        });
                    }
                });
            }
            return;
        }
        if index < self.configured_handle_count {
            // When: the index belongs to the configured chain, empty shapes do not evict its face.
            return;
        }
        let keep = IN_ATTEMPT.get()
            && pair.load.dpi == dpi
            && DEFERRED.with_borrow_mut(|entries| {
                if let Some(pending) =
                    entries.iter().flatten().find(|pending| pending.matches(self, index))
                {
                    // When: pending already owns this slot, a hole left by promotion must not reserve it twice.
                    return pending.serial == serial;
                }
                let Some(entry) = entries.iter_mut().find(|entry| entry.is_none()) else {
                    // When: entries are full, keep the earlier reservations and unload only the overflow.
                    return false;
                };
                *entry = Some(Deferred { fonts: Rc::downgrade(&self.fonts), index, serial });
                true
            });
        drop(current);
        if !keep {
            discard(slot, serial);
        }
    }
}

// Lifecycle: HarfbuzzShaper clears its DEFERRED reservations before its fonts and native library drop.
impl Drop for HarfbuzzShaper {
    fn drop(&mut self) {
        // TLS may itself be tearing down; in that case normal field destruction releases every pair.
        let removed = DEFERRED.try_with(|entries| {
            entries.borrow_mut().each_mut().map(|entry| {
                entry.take_if(|pending| pending.fonts.ptr_eq(&Rc::downgrade(&self.fonts)))
            })
        });
        if let Ok(removed) = removed {
            // Release the TLS borrow before destroying either native pair.
            for pending in removed.into_iter().flatten() {
                discard(&self.fonts[pending.index], pending.serial);
            }
        }
    }
}
