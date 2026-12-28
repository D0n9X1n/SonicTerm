//! Live font changes for the session: size and family, rebuilt in every window, and the request
//! every window's renderer receives.

use sonicterm_gpu::core::FontChoice;

use super::{resize_panes_to_rects, App};

impl App {
    pub(super) fn set_font_size(&mut self, size: f32) {
        self.config.font.size = size;
        self.apply_live_font();
        tracing::info!("font size -> {size}pt");
    }

    /// Switch the live font family in every window for this session, without saving it.
    pub(super) fn set_font_family(&mut self, family: &str) {
        self.config.font.family = family.to_owned();
        self.fonts.font_family_generation += 1;
        self.apply_live_font();
        tracing::info!("font family -> {family}");
    }

    /// The font `apply_live_font` hands every window's renderer: the live `[font]` values.
    pub(super) fn live_font_request(&self) -> LiveFontRequest {
        LiveFontRequest::of(&self.config.font)
    }

    /// Rebuild every renderer's font from the live `[font]` values and refit each window's panes
    /// to the new cell size.
    fn apply_live_font(&mut self) {
        let request = self.live_font_request();
        self.deliver_font(&request);
        self.refit_panes();
        self.refresh_all_window_minimums();
        self.request_redraw_of_every_window();
    }

    /// Hand every window's renderer `request`. Loading a font reads its files, so each window is asked once.
    pub(super) fn deliver_font(&mut self, request: &LiveFontRequest) {
        // `self.registry.windows` holds the main window and every child, so each renderer is rebuilt once.
        for (window_id, child) in self.registry.windows.iter_mut() {
            #[cfg(not(test))]
            let _ = window_id;
            let target: &mut dyn LiveFontTarget = match child.renderer.as_mut() {
                Some(renderer) => renderer,
                #[cfg(test)]
                None => {
                    // When: child.renderer is None in a test-seeded window; its recorder takes the delivery.
                    &mut LiveFontRecorder {
                        window_id: *window_id,
                        log: &mut self.fonts.live_font_log,
                    }
                }
                #[cfg(not(test))]
                None => {
                    // When: child.renderer is None, the window cannot rasterize, so no font is rebuilt.
                    continue;
                }
            };
            // Every window's new font is delivered here, and only here.
            target.deliver(request);
        }
    }

    /// Resize every pane in the visible tab of each window to its own rect, at the renderer's cell
    /// size and padding. A program in a pane is told of each new size, so call this once, after every
    /// setting that changes either is in place.
    pub(super) fn refit_panes(&mut self) {
        for child in self.registry.windows.values_mut() {
            let metrics = child.renderer.as_ref().map(|renderer| {
                let (width, height) = renderer.cell_size();
                let inset = [
                    renderer.padding_left_px(),
                    renderer.padding_right_px(),
                    renderer.padding_top_px(),
                    renderer.padding_bottom_px(),
                ];
                (width, height, inset)
            });
            #[cfg(test)]
            let metrics = metrics.or_else(|| {
                child.test_pane_viewport.map(|(_, width, height)| (width, height, [0.0; 4]))
            });
            let Some((cell_width, cell_height, inset)) = metrics else {
                // When: metrics are absent, the recorder has no viewport to refit.
                continue;
            };
            let rects = App::compute_pane_rects_for(child);
            resize_panes_to_rects(&child.panes, &rects, cell_width, cell_height, inset);
            child.adopt_display_changes();
        }
    }
}

/// The font every window's renderer is asked for after a live font change.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct LiveFontRequest {
    /// The live family.
    pub(super) family: String,
    /// The configured fallback families and OpenType features.
    pub(super) fallback: Vec<String>,
    pub(super) features: Vec<String>,
    /// The live size in points, including zoom.
    pub(super) size: f32,
    /// The line-height multiplier.
    pub(super) line_height: f32,
    /// The effective monochrome weight scale.
    pub(super) weight_scale: f32,
}

impl LiveFontRequest {
    /// The request for the `[font]` values in `font`.
    pub(super) fn of(font: &sonicterm_cfg::config::FontConfig) -> Self {
        Self {
            family: font.family.clone(),
            fallback: font.fallback.clone(),
            features: font.features.clone(),
            size: font.size,
            line_height: font.line_height,
            weight_scale: font.effective_weight_scale(),
        }
    }
}

/// The fonts and features `font` names, as every renderer is built with them.
pub(super) fn font_choice(font: &sonicterm_cfg::config::FontConfig) -> FontChoice<'_> {
    FontChoice { family: &font.family, fallback: &font.fallback, features: &font.features }
}

/// Where `apply_live_font` delivers a window's new font: its renderer, or in tests a recorder for a
/// window that has none.
trait LiveFontTarget {
    /// Rebuild this window's font from `request`.
    fn deliver(&mut self, request: &LiveFontRequest);
}

impl LiveFontTarget for sonicterm_gpu::core::GpuRenderer {
    fn deliver(&mut self, request: &LiveFontRequest) {
        let LiveFontRequest { family, fallback, features, size, line_height, weight_scale } =
            request;
        self.set_font(
            FontChoice { family, fallback, features },
            *size,
            *line_height,
            *weight_scale,
        );
    }
}

/// The test target for a window with no renderer: it records the request the window was handed.
#[cfg(test)]
struct LiveFontRecorder<'log> {
    /// The window being delivered to.
    window_id: winit::window::WindowId,
    /// The app's log of deliveries.
    log: &'log mut Vec<(winit::window::WindowId, LiveFontRequest)>,
}

#[cfg(test)]
impl LiveFontTarget for LiveFontRecorder<'_> {
    fn deliver(&mut self, request: &LiveFontRequest) {
        self.log.push((self.window_id, request.clone()));
    }
}
