//! What one reload of the settings costs each window: every setting is delivered once, and a pane learns one
//! new size.

use super::*;

/// The main window and two more that each show a pane, all with a known cell size.
fn app_with_sized_windows() -> App {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.__test_synthetic_main();
    app.__test_seed_child_window(&["first"]);
    app.__test_seed_child_window(&["second"]);
    for window in app.registry.windows.values_mut() {
        let outer = sonicterm_ui::pane::Rect::new(0.0, 0.0, 640.0, 320.0);
        window.test_pane_viewport = Some((outer, 10.0, 20.0));
    }
    app
}

/// How often each pane was given another size: each starts a new layout epoch.
fn layout_epochs(app: &App) -> std::collections::BTreeMap<u64, u64> {
    let panes = app.registry.windows.values().flat_map(|window| window.panes.iter());
    panes.map(|(id, pane)| (*id, pane.display_key().layout_epoch)).collect()
}

/// Loading a font reads files on the thread that handles typing, and a program in a pane acts on each
/// size it is told. One reload of several settings may cost each window one of both, not one per setting.
#[test]
fn a_reload_delivers_each_font_once_and_resizes_each_pane_once() {
    let mut app = app_with_sized_windows();
    let before = layout_epochs(&app);
    let mut reloaded = app.config.clone();
    reloaded.font.size += 2.0;
    reloaded.font.weight_scale = 1.3;
    reloaded.window.padding_left += 4.0;
    app.apply_new_config(reloaded.clone());
    let mut windows: Vec<_> = app.fonts.live_font_log.iter().map(|(id, _)| *id).collect();
    windows.dedup();
    assert_eq!((app.fonts.live_font_log.len(), windows.len()), (3, 3));
    assert!(app.fonts.live_font_log.iter().all(|(_, request)| request.size == reloaded.font.size));
    let after = layout_epochs(&app);
    assert_eq!(after.len(), 2);
    assert_eq!(after, before.iter().map(|(id, epoch)| (*id, epoch + 1)).collect());

    // The same settings again change neither, and weight alone does not change a cell's size.
    app.apply_new_config(reloaded);
    app.set_font_weight(1.1);
    assert_eq!(app.fonts.live_font_log.len(), 6, "only the weight change is delivered");
    assert_eq!(layout_epochs(&app), after);
}

/// A reload hands every window the new fallback fonts and features, each alone enough to rebuild the
/// font, and a later size change in the session keeps them.
#[test]
fn a_reload_delivers_changed_fallback_fonts_and_features() {
    let mut app = app_with_sized_windows();
    let mut reloaded = app.config.clone();
    reloaded.font.features = vec!["-calt".into()];
    app.apply_new_config(reloaded.clone());
    assert_eq!(app.fonts.live_font_log.len(), 3);
    reloaded.font.fallback = vec!["PingFang SC".into()];
    app.apply_new_config(reloaded.clone());
    assert_eq!(app.fonts.live_font_log.len(), 6);
    app.apply_new_config(reloaded.clone());
    assert_eq!(app.fonts.live_font_log.len(), 6, "an equal reload rebuilds nothing");
    app.set_font_size(20.0);
    let (_, last) = app.fonts.live_font_log.last().unwrap();
    assert_eq!(
        (&last.fallback, &last.features),
        (&reloaded.font.fallback, &reloaded.font.features)
    );
    assert_eq!(last.size, 20.0);
}

/// A new status line takes rows, so a reload that also changes the font must place it before the panes are
/// sized. The sync that fills it afterwards then finds nothing left to resize.
#[test]
fn a_reload_places_the_status_line_before_it_resizes_panes() {
    let mut app = app_with_sized_windows();
    for window in app.registry.windows.values_mut() {
        window.test_strip_settings = Some(Default::default());
    }
    let mut reloaded = app.config.clone();
    reloaded.status_line.enabled = true;
    let before = layout_epochs(&app);
    app.apply_new_config(reloaded.clone());
    let once: std::collections::BTreeMap<_, _> =
        before.iter().map(|(id, epoch)| (*id, epoch + 1)).collect();
    assert_eq!(layout_epochs(&app), once, "the status line alone resizes each pane once");
    let visible = |app: &App| {
        app.registry
            .windows
            .values()
            .all(|window| window.test_strip_settings.as_ref().is_some_and(|strip| strip.visible))
    };
    assert!(visible(&app), "the strip is in place when the reload returns");
    let _ = app.sync_status_line(std::time::Instant::now());
    assert_eq!(layout_epochs(&app), once, "filling the strip resizes nothing");

    reloaded.status_line.enabled = false;
    reloaded.font.size += 2.0;
    for window in app.registry.windows.values_mut() {
        // The rows that the strip gives back make this a new size.
        let outer = sonicterm_ui::pane::Rect::new(0.0, 0.0, 640.0, 360.0);
        window.test_pane_viewport = Some((outer, 10.0, 20.0));
    }
    app.apply_new_config(reloaded);
    let twice = before.iter().map(|(id, epoch)| (*id, epoch + 2)).collect();
    assert_eq!(layout_epochs(&app), twice, "with a new font it still is one resize");
    assert!(!visible(&app));
}

/// A renderer drops its cached rows whenever it gets a theme, so a reload hands each window one theme that
/// already has the new opacity.
#[test]
fn a_reload_hands_each_window_its_theme_and_opacity_once() {
    let mut app = app_with_sized_windows();
    let mut reloaded = app.config.clone();
    reloaded.appearance.opacity = 0.5;
    app.apply_new_config(reloaded);
    let deliveries = std::mem::take(&mut app.testing.theme_deliveries);
    let mut windows: Vec<_> = deliveries.iter().map(|(window, _, _)| *window).collect();
    windows.sort();
    let mut expected: Vec<_> = app.registry.windows.keys().copied().collect();
    expected.sort();
    assert_eq!(windows, expected, "each window once");
    assert!(deliveries.iter().all(|(_, name, opacity)| *name == app.theme.name && *opacity == 0.5));
}

/// A little more padding can leave a pane as many cells as before. Its program has nothing to redraw then,
/// so its screen must stay as it is, down to a wrap that is still pending.
#[test]
fn a_reload_that_keeps_a_panes_size_leaves_its_screen_alone() {
    let mut app = app_with_sized_windows();
    app.refit_panes();
    let panes = |app: &App| {
        let panes = app.registry.windows.values().flat_map(|window| window.panes.iter());
        panes
            .map(|(id, pane)| {
                let parser = pane.parser.lock();
                (*id, parser.grid().size_generation(), parser.grid().pending_wrap())
            })
            .collect::<std::collections::BTreeSet<_>>()
    };
    for pane in app.registry.windows.values().flat_map(|window| window.panes.values()) {
        let mut parser = pane.parser.lock();
        let columns = usize::from(parser.grid().cols);
        parser.advance("x".repeat(columns).as_bytes());
    }
    let before = panes(&app);
    assert!(before.iter().all(|(_, _, pending)| *pending));
    let mut reloaded = app.config.clone();
    reloaded.window.padding_left += 0.5;
    app.apply_new_config(reloaded);
    assert_eq!(panes(&app), before);
}

/// A native window redraws once for all requests at best, so asking a window twice is work that nothing shows.
/// The main window is one of all windows, and a changed focus ring asks for a frame of its own.
#[test]
fn a_reload_asks_each_window_for_one_frame() {
    use sonicterm_cfg::status_line::StatusSegmentId;
    let mut app = app_with_sized_windows();
    for id in app.registry.windows.keys().copied().collect::<Vec<_>>() {
        app.accessibility.entry(id).or_default().focus = Some(StatusSegmentId::Mem);
    }
    app.refresh_status_focus_rings();
    let mut reloaded = app.config.clone();
    reloaded.accessibility.strong_focus = !reloaded.accessibility.strong_focus;
    reloaded.font.size += 2.0;
    let asks = |app: &App| {
        let windows = app.registry.windows.iter();
        windows.map(|(id, window)| (*id, window.redraw.asks.get())).collect::<Vec<_>>()
    };
    let before = asks(&app);
    let _dispatch = app.frame_dispatch_scope();
    app.apply_new_config(reloaded);
    let once: Vec<_> = before.iter().map(|(id, count)| (*id, count + 1)).collect();
    assert_eq!(asks(&app), once);
    for source in [include_str!("config_apply.rs"), include_str!("live_font.rs")] {
        assert!(!source.contains("request_native_redraw"), "no window is asked beside the loop");
    }
}

/// The main window is one of `registry.windows`. An update of its own beside a loop over them would
/// clear its caches and reread its fonts a second time.
#[test]
fn settings_reach_the_main_window_only_through_the_loop_over_all_windows() {
    assert!(!include_str!("config_apply.rs").contains("main_renderer_mut"));
}
