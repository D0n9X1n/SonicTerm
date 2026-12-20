//! Map opaque winit window IDs to stable, platform-independent keys.

use std::collections::HashMap;

use sonicterm_types::WindowKey;
use winit::window::WindowId;
/// Monotonic translator from `winit::WindowId` → [`WindowKey`].
///
/// Each new `WindowId` gets the next sequential `u64`. Lookups for an
/// already-seen `WindowId` return the previously-assigned key. The
/// registry removes closed-window mappings without reusing their keys; callers
/// resolve the surviving id against their live window map before executing work.
#[derive(Debug)]
pub struct WindowKeyRegistry {
    next: u64,
    map: HashMap<WindowId, WindowKey>,
}

impl Default for WindowKeyRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl WindowKeyRegistry {
    /// Create an empty registry. The first key minted will be
    /// [`WindowKey`]`(1)`.
    pub fn new() -> Self {
        Self { next: 1, map: HashMap::new() }
    }

    /// Look up the existing [`WindowKey`] for a `winit::WindowId`, or
    /// allocate a new monotonically-increasing key on first sight.
    pub fn intern(&mut self, id: WindowId) -> WindowKey {
        if let Some(existing) = self.map.get(&id) {
            // When: `id` was interned earlier, reuse its stable key rather than minting a second identity.
            return *existing;
        }
        let key = WindowKey::new(self.next);
        self.next += 1;
        self.map.insert(id, key);
        key
    }

    /// Look up the [`WindowKey`] for a `winit::WindowId` without
    /// allocating. Returns `None` if `id` was never interned.
    pub fn get(&self, id: WindowId) -> Option<WindowKey> {
        self.map.get(&id).copied()
    }

    /// Resolve one assigned key without guessing a current or main window.
    pub fn resolve(&self, key: WindowKey) -> Option<WindowId> {
        self.map.iter().find_map(|(id, assigned)| (*assigned == key).then_some(*id))
    }

    /// Remove a closed window's mapping without reusing its assigned key.
    pub fn remove(&mut self, id: WindowId) {
        self.map.remove(&id);
    }
}
