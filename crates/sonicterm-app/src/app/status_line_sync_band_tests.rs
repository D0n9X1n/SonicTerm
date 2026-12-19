//! The name band and the strip's roles in an integrated window, through the production builders:
//! exactly one name, the applied title and its redaction, and the pass order that feeds them.

use super::super::status_line_tests::*;
use super::*;
use crate::lib_tests::CountAllocations;
use sonicterm_cfg::status_line::{StatusLineConfig, StatusSegmentId};
use sonicterm_ui::status_line::WindowTitleInput;

/// Window #3's applied title `shown`, a tab's when `custom` is false.
fn applied(shown: &str, custom: bool) -> Option<WindowTitleInput> {
    Some(WindowTitleInput { number: 3, shown: shown.to_owned(), custom, app_name: "SonicTerm" })
}

/// How many segments of `view` are the window name.
fn names(view: &StatusLineView) -> usize {
    view.segments.iter().filter(|segment| segment.id == StatusSegmentId::Window).count()
}

/// Real headless main and child windows never need locale text, projected settings or a
/// cloned title. Building the actual projection separately proves the counter sees that work.
#[test]
fn title_band_sync_without_renderers_allocates_nothing() {
    let counts = [false, true].map(|visible| {
        let mut app = app_with_strip(visible);
        let windows = seed_recorded_windows(&mut app);
        let _ = app.sync_status_line(Instant::now());
        for id in windows {
            let window = app.registry.windows.get_mut(&id).unwrap();
            assert!(window.renderer.is_none());
            window.native_title.applied_number = Some(3);
            window.native_title.applied_shown = Some("work/project".into());
        }
        app.sync_title_bands();
        let control = CountAllocations::start();
        let projected = sonicterm_ui::status_line::window_only(&app.status_line.resolved);
        assert!(control.count() > 0);
        drop(control);
        assert_eq!(projected.segments.len(), 1);
        let counter = CountAllocations::start();
        for _ in 0..4 {
            app.sync_title_bands();
        }
        counter.count()
    });
    assert_eq!(counts, [0, 0], "warm band sync with the strip hidden and visible");
}

/// Native and merged windows clear the separate band without even cloning an applied name.
/// Only separate bands share projection and number style, never another window's title.
#[test]
fn title_band_sync_prepares_settings_once_only_for_separate_windows() {
    use sonicterm_cfg::status_line::StatusPosition::{Bottom, Top};
    let mut app = app_with_strip(true);
    let [main, child] = seed_recorded_windows(&mut app);
    for (id, number, shown, custom) in [(main, 3, "ssh prod", false), (child, 4, "Work", true)] {
        let title = &mut app.registry.windows.get_mut(&id).unwrap().native_title;
        title.applied_number = Some(number);
        title.applied_shown = Some(shown.into());
        title.applied_custom = custom;
    }
    // A new dispatch sees the newly applied settings, even when the strip is off.
    for (visible, position, private) in
        [(true, Top, false), (true, Bottom, true), (false, Top, false)]
    {
        app.config.status_line.enabled = visible;
        app.config.status_line.position = position;
        app.config.status_line.hide_sensitive = private;
        let _ = app.sync_status_line(Instant::now());
        let state = &app.status_line;
        let mut prepared = None;
        let view_for =
            |integrated, id: WindowId, prepared: &mut Option<(ResolvedStatusLine, NumberStyle)>| {
                title_band_view(state, integrated, &app.registry.windows[&id], &app.i18n, prepared)
            };
        let counter = CountAllocations::start();
        assert_eq!(view_for(false, main, &mut prepared), StatusLineView::default());
        if visible && position == Top {
            assert_eq!(view_for(true, child, &mut prepared), StatusLineView::default());
        }
        assert_eq!(counter.count(), 0);
        drop(counter);
        assert!(prepared.is_none());
        if visible && position == Top {
            continue;
        }

        let first = view_for(true, main, &mut prepared);
        assert_eq!(names(&first), 1);
        assert_eq!(
            first.segments[0].spoken.value,
            if private { "#3 SonicTerm" } else { "#3 ssh prod" }
        );
        let (settings, numbers) = prepared.as_ref().expect("first separate band prepares settings");
        assert_eq!(settings, &sonicterm_ui::status_line::window_only(&state.resolved));
        assert_eq!(*numbers, NumberStyle::for_locale(&app.i18n.locale()));
        // Price the child's own title and complete view, including its accessible text. A
        // second projection or locale string would add allocations beyond that same work.
        let counter = CountAllocations::start();
        let expected = band_view_for(
            settings,
            true,
            private,
            window_title_input(&app.registry.windows[&child]),
            &app.i18n,
            *numbers,
        );
        let own_allocations = counter.count();
        drop(counter);
        assert!(own_allocations > 0);
        let counter = CountAllocations::start();
        let second = view_for(true, child, &mut prepared);
        assert_eq!(counter.count(), own_allocations);
        drop(counter);
        assert_eq!(second, expected);
        assert_eq!(second.segments[0].spoken.value, "#4 Work");
        let counter = CountAllocations::start();
        assert_eq!(view_for(false, child, &mut prepared), StatusLineView::default());
        assert_eq!(counter.count(), 0, "a later native window still skips the name");
    }
}

/// The separate name band shows the applied title, redacted under `hide_sensitive` unless it is
/// the user's own name; with no separate band it draws nothing.
#[test]
fn the_name_band_shows_the_applied_title_and_redacts_a_tab_title() {
    let app = app_with_strip(false);
    let settings = sonicterm_ui::status_line::window_only(&app.status_line.resolved);
    let numbers = NumberStyle::for_locale("en");
    let shown = |view: &StatusLineView| -> String {
        view.segments[0].parts.iter().map(|part| part.text.as_str()).collect()
    };
    let view =
        band_view_for(&settings, true, false, applied("ssh prod", false), &app.i18n, numbers);
    assert_eq!((names(&view), shown(&view)), (1, "#3 ssh prod".to_owned()));
    let view = band_view_for(&settings, true, true, applied("ssh prod", false), &app.i18n, numbers);
    assert_eq!(shown(&view), "#3 SonicTerm", "a tab title is redacted");
    let view = band_view_for(&settings, true, true, applied("Work", true), &app.i18n, numbers);
    assert_eq!(shown(&view), "#3 Work", "the user's name stays");
    let none = band_view_for(&settings, false, false, applied("Work", true), &app.i18n, numbers);
    assert!(none.segments.is_empty(), "merged or native: the band draws nothing");
}

/// Across the strip's roles exactly one surface shows the name: a strip that is the band shows it
/// once even when the user's lists omit it, a strip below a band never does, and a native window's
/// strip shows the user's lists as they are.
#[test]
fn exactly_one_surface_shows_the_name() {
    let mut app = app_with_strip(true);
    let window_id = WindowId::dummy();
    let inputs = StatusLineInputs { window: applied("Work", true), ..Default::default() };
    let numbers = NumberStyle::for_locale("en");
    let mut shows = StripShows::default();
    let i18n = sonicterm_ui::i18n::I18n::exactly("en");
    let mut build = |app: &mut App, role| {
        app.status_line.built.clear();
        app.status_line
            .rebuild_window_strip(window_id, inputs.clone(), role, &i18n, numbers, &mut shows)
            .expect("a first build")
    };
    assert_eq!(names(&build(&mut app, StripRole::Band)), 1);
    assert_eq!(names(&build(&mut app, StripRole::BelowBand)), 0);
    assert_eq!(names(&build(&mut app, StripRole::Plain)), 1, "the developer preset lists it");
    let omitted = StatusLineConfig {
        enabled: true,
        center: Some(vec![StatusSegmentId::Link]),
        ..StatusLineConfig::default()
    };
    app.status_line.resolved = omitted.resolve().unwrap();
    assert_eq!(names(&build(&mut app, StripRole::Band)), 1, "the band projects an omitted name");
    assert_eq!(names(&build(&mut app, StripRole::Plain)), 0, "a native strip keeps the omission");
}

/// The event-loop pass writes native titles, then applies the status line's settings, then builds
/// the name band, so a reload's privacy and text size reach the band in the same pass; and the
/// band sync hands even a clearing view and text size to the renderer before reading hit geometry.
#[test]
fn the_pass_applies_settings_before_the_name_band() {
    let pass = include_str!("event_loop_wait.rs");
    let title = pass.find("self.native_title_wake(now)").expect("native titles");
    let status = pass.find("self.sync_status_line(now)").expect("status line");
    let band = pass.find("self.sync_title_bands()").expect("name band");
    assert!(title < status && status < band, "titles, then settings, then the band");
    let sync = include_str!("status_line_sync.rs");
    let body = &sync[sync.find("fn sync_title_bands").expect("band sync")..];
    let prepare = body.find("title_band_view(").expect("use the lazy per-window builder");
    let scale = body.find("set_status_line_font_scale").expect("the band follows font_scale");
    let apply = body.find("set_band_view(view) || rescaled").expect("apply even an empty band");
    let hit = body.find("renderer.band_hit()").expect("refresh the presented hit geometry");
    assert!(
        prepare < scale && scale < apply && apply < hit,
        "build, rescale, apply or clear, then update hits"
    );
}

/// Only a strip that is the titlebar band of a platform whose window buttons are on the right
/// quiets its sides: Windows' band draws them small and dim, macOS's band is unchanged, and a strip
/// that is not the band never changes.
#[test]
fn only_a_right_buttoned_band_quiets_its_sides() {
    let right = crate::app::window_setup::titlebar::button_edge()
        == sonicterm_ui::window_band::ButtonEdge::Right;
    assert_eq!(right, cfg!(target_os = "windows"));
    assert_eq!(quiets_band_sides(StripRole::Band), right);
    assert!(!quiets_band_sides(StripRole::Plain));
    assert!(!quiets_band_sides(StripRole::BelowBand));
}
