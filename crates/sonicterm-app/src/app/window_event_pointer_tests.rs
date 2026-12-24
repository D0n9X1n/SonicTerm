//! Pointer protocol bytes and source-owned gesture routing.

use super::super::window_event_tests::*;
use super::*;

#[test]
fn sgr_wheel_down_is_button_65() {
    assert_eq!(
        wheel_report_bytes(
            sonicterm_vt::vt::MouseFormat::Sgr,
            false,
            ModifiersState::empty(),
            (2, 4),
            (0, 0),
            1
        ),
        b"\x1b[<65;5;3M".to_vec()
    );
}

#[test]
fn sgr_emits_one_report_per_line() {
    // 3 ticks → three concatenated reports.
    assert_eq!(
        wheel_report_bytes(
            sonicterm_vt::vt::MouseFormat::Sgr,
            true,
            ModifiersState::empty(),
            (0, 0),
            (0, 0),
            3
        ),
        b"\x1b[<64;1;1M\x1b[<64;1;1M\x1b[<64;1;1M".to_vec()
    );
}

#[test]
fn legacy_x10_encodes_button_and_coords_plus_32() {
    // up=button 64 → 64+32=96 ('`'); col 5 → 37 ('%'); row 3 → 35 ('#').
    assert_eq!(
        wheel_report_bytes(
            sonicterm_vt::vt::MouseFormat::X10,
            true,
            ModifiersState::empty(),
            (2, 4),
            (0, 0),
            1
        ),
        vec![0x1b, b'[', b'M', 96, 37, 35]
    );
}

#[test]
fn legacy_x10_clamps_large_coords() {
    // col/row clamp to 223 so +32 stays within a byte (255).
    let out = wheel_report_bytes(
        sonicterm_vt::vt::MouseFormat::X10,
        false,
        ModifiersState::empty(),
        (9998, 9998),
        (0, 0),
        1,
    );
    assert_eq!(out, vec![0x1b, b'[', b'M', 97, 255, 255]); // 65+32=97
}

#[test]
fn sgr_pointer_reports_encode_press_release_and_motion_modifiers() {
    // SGR keeps left-button Cb on release, uses lowercase `m`, and adds the
    // current modifier and motion bits without changing one-based coordinates.
    assert_eq!(
        pointer_report_bytes(
            sonicterm_vt::vt::MouseFormat::Sgr,
            PointerReportKind::LeftPress,
            ModifiersState::empty(),
            0,
            0,
            (0, 0),
        ),
        b"\x1b[<0;1;1M".to_vec()
    );
    assert_eq!(
        pointer_report_bytes(
            sonicterm_vt::vt::MouseFormat::Sgr,
            PointerReportKind::LeftRelease,
            ModifiersState::empty(),
            0,
            0,
            (0, 0),
        ),
        b"\x1b[<0;1;1m".to_vec()
    );
    assert_eq!(
        pointer_report_bytes(
            sonicterm_vt::vt::MouseFormat::Sgr,
            PointerReportKind::HeldLeftMotion,
            ModifiersState::ALT,
            0,
            0,
            (0, 0)
        ),
        b"\x1b[<40;1;1M".to_vec()
    );
    assert_eq!(
        pointer_report_bytes(
            sonicterm_vt::vt::MouseFormat::Sgr,
            PointerReportKind::NoButtonMotion,
            ModifiersState::SHIFT | ModifiersState::CONTROL,
            0,
            0,
            (0, 0),
        ),
        b"\x1b[<55;1;1M".to_vec()
    );
    assert_eq!(
        pointer_report_bytes(
            sonicterm_vt::vt::MouseFormat::Sgr,
            PointerReportKind::LeftPress,
            ModifiersState::SUPER,
            0,
            0,
            (0, 0),
        ),
        b"\x1b[<8;1;1M".to_vec()
    );
}

#[test]
fn legacy_pointer_reports_encode_exact_codes_and_zero_cell() {
    // Legacy pointer reports retain the X10 byte layout: Cb+32 followed by
    // one-based coordinates+32, so pane-local cell zero is byte 33 on both axes.
    let cases = [
        (PointerReportKind::LeftPress, 32),
        (PointerReportKind::LeftRelease, 35),
        (PointerReportKind::HeldLeftMotion, 64),
        (PointerReportKind::NoButtonMotion, 67),
    ];
    for (kind, button_byte) in cases {
        assert_eq!(
            pointer_report_bytes(
                sonicterm_vt::vt::MouseFormat::X10,
                kind,
                ModifiersState::empty(),
                0,
                0,
                (0, 0)
            ),
            vec![0x1b, b'[', b'M', button_byte, 33, 33]
        );
    }
    assert_eq!(
        pointer_report_bytes(
            sonicterm_vt::vt::MouseFormat::X10,
            PointerReportKind::LeftRelease,
            ModifiersState::ALT,
            0,
            0,
            (0, 0)
        ),
        vec![0x1b, b'[', b'M', 43, 33, 33]
    );
}

#[test]
fn legacy_pointer_reports_clamp_large_coordinates() {
    // The current legacy profile caps pane-local zero-based coordinates at 222,
    // yielding protocol coordinate 223 and a final encoded byte of 255.
    assert_eq!(
        pointer_report_bytes(
            sonicterm_vt::vt::MouseFormat::X10,
            PointerReportKind::LeftPress,
            ModifiersState::empty(),
            u16::MAX,
            u16::MAX,
            (0, 0),
        ),
        vec![0x1b, b'[', b'M', 32, 255, 255]
    );
}

#[test]
fn window_press_uses_live_shift_and_latches_the_real_owner() {
    // This is the transition called by both main and child handlers. Reading
    // `window.modifiers` here prevents either call site from substituting stale state.
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let window_id = app.__test_seed_child_window(&["child"]);
    let pane = app.__test_child_pane_ids(window_id).expect("seeded child window")[0];
    let cell = pointer_cell(pane, 2, 3);
    let window = app.registry.windows.get_mut(&window_id).unwrap();
    window.selection = Some(Selection::new(2, 3));
    window.modifiers = ModifiersState::SHIFT;

    assert_eq!(
        window.begin_pointer_press(
            cell,
            MouseTracking::ButtonMotion,
            sonicterm_vt::vt::MouseFormat::Sgr,
            false
        ),
        None
    );
    assert!(matches!(
        window.pointer_gesture.map(|gesture| gesture.owner),
        Some(PointerGestureOwner::Local)
    ));
    assert!(window.selection.is_some());
    assert_eq!(take_pointer_release(&mut window.pointer_gesture, ModifiersState::empty()), None);

    window.selection = Some(Selection::new(2, 3));
    window.modifiers = ModifiersState::empty();
    assert_eq!(
        window.begin_pointer_press(
            cell,
            MouseTracking::ButtonMotion,
            sonicterm_vt::vt::MouseFormat::Sgr,
            false
        ),
        Some(b"\x1b[<0;4;3M".to_vec())
    );
    assert!(matches!(
        window.pointer_gesture.map(|gesture| gesture.owner),
        Some(PointerGestureOwner::Terminal {
            tracking: MouseTracking::ButtonMotion,
            format: sonicterm_vt::vt::MouseFormat::Sgr,
            is_alt: false
        })
    ));
    assert!(window.selection.is_none());
}

#[test]
fn tracked_press_chooses_terminal_unless_shift_or_tracking_off() {
    // Press-time Shift overrides every active tracking mode, while an
    // unmodified active mode latches terminal ownership and Off stays local.
    let cell = pointer_cell(7, 3, 4);
    for tracking in [MouseTracking::Button, MouseTracking::ButtonMotion, MouseTracking::AnyMotion] {
        let terminal = begin_pointer_gesture(
            cell,
            tracking,
            sonicterm_vt::vt::MouseFormat::Sgr,
            false,
            ModifiersState::empty(),
            false,
        )
        .expect("grid press must create a gesture");
        assert!(matches!(terminal.owner, PointerGestureOwner::Terminal { .. }));
    }

    let shifted = begin_pointer_gesture(
        cell,
        MouseTracking::AnyMotion,
        sonicterm_vt::vt::MouseFormat::Sgr,
        false,
        ModifiersState::SHIFT,
        false,
    )
    .expect("shifted grid press must create a local gesture");
    assert_eq!(shifted.owner, PointerGestureOwner::Local);

    let off = begin_pointer_gesture(
        cell,
        MouseTracking::Off,
        sonicterm_vt::vt::MouseFormat::Sgr,
        false,
        ModifiersState::empty(),
        false,
    )
    .expect("untracked grid press must create a local gesture");
    assert_eq!(off.owner, PointerGestureOwner::Local);
}

#[test]
fn consumed_ui_press_creates_no_terminal_gesture_or_report() {
    // A press consumed by SonicTerm chrome never latches a grid owner and emits
    // no bytes even when the pane beneath it requested mouse tracking.
    assert_eq!(
        begin_pointer_gesture(
            pointer_cell(7, 0, 0),
            MouseTracking::AnyMotion,
            sonicterm_vt::vt::MouseFormat::Sgr,
            false,
            ModifiersState::empty(),
            true
        ),
        None
    );
}

#[test]
fn terminal_owner_latches_press_pane_mode_profile_and_last_cell() {
    // Current Shift, parser mode, and profile changes cannot steal a terminal
    // gesture; motion remains pinned to the press pane and its last valid cell.
    let mut gesture = begin_pointer_gesture(
        pointer_cell(7, 3, 4),
        MouseTracking::ButtonMotion,
        sonicterm_vt::vt::MouseFormat::Sgr,
        false,
        ModifiersState::empty(),
        false,
    )
    .expect("tracked press must create a terminal gesture");

    let route = route_pressed_pointer_motion(
        &mut gesture,
        Some(pointer_cell(8, 9, 9)),
        (0, 0),
        ModifiersState::SHIFT,
    );
    assert_eq!(
        route,
        PointerMotionRoute::Report {
            pane_id: 7,
            format: sonicterm_vt::vt::MouseFormat::Sgr,
            row: 3,
            col: 4,
            pixel: (0, 0),
            modifiers: ModifiersState::SHIFT,
        }
    );
    assert!(matches!(gesture.owner, PointerGestureOwner::Terminal { .. }));
}

#[test]
fn local_owner_survives_shift_release() {
    // Once Shift gives the press to local selection, later modifier state does
    // not promote the held gesture into terminal reporting.
    let mut gesture = begin_pointer_gesture(
        pointer_cell(7, 1, 2),
        MouseTracking::AnyMotion,
        sonicterm_vt::vt::MouseFormat::Sgr,
        false,
        ModifiersState::SHIFT,
        false,
    )
    .expect("shifted press must create a local gesture");
    assert_eq!(
        route_pressed_pointer_motion(
            &mut gesture,
            Some(pointer_cell(7, 2, 3)),
            (0, 0),
            ModifiersState::empty(),
        ),
        PointerMotionRoute::Local
    );
    assert_eq!(gesture.owner, PointerGestureOwner::Local);
}

#[test]
fn terminal_motion_obeys_latched_tracking_mode() {
    // Button suppresses held motion, whereas ButtonMotion and AnyMotion both
    // emit held-left motion through the same terminal route.
    for (tracking, expected_report) in [
        (MouseTracking::Button, false),
        (MouseTracking::ButtonMotion, true),
        (MouseTracking::AnyMotion, true),
    ] {
        let mut gesture = begin_pointer_gesture(
            pointer_cell(7, 1, 2),
            tracking,
            sonicterm_vt::vt::MouseFormat::X10,
            false,
            ModifiersState::empty(),
            false,
        )
        .expect("active tracking must create a terminal gesture");
        assert_eq!(
            matches!(
                route_pressed_pointer_motion(
                    &mut gesture,
                    Some(pointer_cell(7, 4, 5)),
                    (0, 0),
                    ModifiersState::ALT,
                ),
                PointerMotionRoute::Report { .. }
            ),
            expected_report
        );
    }
}

#[test]
fn native_scrollbar_owns_only_its_right_gutter() {
    // Always mode owns the drawn eight-pixel gutter even without an Auto hover
    // latch, while center cells and Never mode stay available to terminal motion.
    let pane = sonicterm_ui::pane::Rect::new(10.0, 20.0, 200.0, 120.0);
    assert!(native_scrollbar_owns_pointer(
        ScrollbarMode::Always,
        pane,
        205.0,
        60.0,
        8.0,
        false,
        false,
    ));
    assert!(!native_scrollbar_owns_pointer(
        ScrollbarMode::Always,
        pane,
        100.0,
        60.0,
        8.0,
        false,
        false,
    ));
    assert!(!native_scrollbar_owns_pointer(
        ScrollbarMode::Never,
        pane,
        205.0,
        60.0,
        8.0,
        true,
        true,
    ));
    assert!(native_scrollbar_owns_pointer(
        ScrollbarMode::Auto,
        pane,
        205.0,
        60.0,
        8.0,
        true,
        false,
    ));
    assert!(native_scrollbar_owns_pointer(
        ScrollbarMode::Auto,
        pane,
        205.0,
        60.0,
        8.0,
        false,
        true,
    ));
    assert!(!native_scrollbar_owns_pointer(
        ScrollbarMode::Auto,
        pane,
        205.0,
        60.0,
        8.0,
        false,
        false,
    ));
}

#[test]
fn keyboard_and_modifier_transitions_preserve_path_probe_authorization() {
    // Holding Ctrl can emit repeated keyboard/modifier events; neither changes
    // target identity, so main and child paths must retain the accepted probe.
    let main_source = MAIN_SOURCES.replace("\r\n", "\n");
    let invalidation_start = main_source
        .find("if matches!(\n            &event,")
        .expect("path-hover invalidation match");
    let invalidation_end = main_source[invalidation_start..]
        .find("if let Some(drain) = self.route_shared_pointer")
        .map(|offset| invalidation_start + offset)
        .expect("end of path-hover invalidation match");
    let invalidation_match = &main_source[invalidation_start..invalidation_end];
    assert!(!invalidation_match.contains("WindowEvent::KeyboardInput"));
    assert!(!invalidation_match.contains("WindowEvent::ModifiersChanged"));
    // Revocation belongs to path_target.rs and `invalidate_path_hover`; matching the call without
    // a receiver fails any direct revocation here, whatever the window binding is named.
    assert!(!main_source.contains("path_probe.invalidate("));
    assert!(!CHILD_SOURCES.contains("path_probe.invalidate("));
}

#[test]
fn main_and_child_no_button_paths_share_scrollbar_ownership() {
    // Both runtime paths must call the same gutter calculation, padding and scale included, so
    // Always and Auto scrollbar ownership cannot drift between main and torn-out windows.
    // The main sources include the helper's own definition, so one call means two matches.
    assert_eq!(
        MAIN_SOURCES.matches("pane_scrollbar_owns_pointer(").count(),
        2,
        "the main window must define and call the shared ownership calculation once",
    );
    assert_eq!(
        CHILD_SOURCES.matches("pane_scrollbar_owns_pointer(").count(),
        1,
        "the child window must call the shared ownership calculation once",
    );
    // Only the shared calculation reads the gutter width; neither window derives its own.
    let width_reads = |source: &str| source.matches("scrollbar_input::SCROLLBAR_WIDTH_PX").count();
    assert_eq!(width_reads(MAIN_SOURCES), 1, "main computes its own gutter width");
    assert_eq!(width_reads(CHILD_SOURCES), 0, "child computes its own gutter width");
}

/// The shared calculation places the gutter where the renderer draws the bar: inside the
/// padded content, at the scaled width, and against the content's right edge even when the pane
/// width leaves a fractional cell; without a renderer it uses the outer rect at the logical width.
#[test]
fn the_shared_gutter_calculation_follows_padding_scale_and_remainders() {
    let pane = sonicterm_ui::pane::Rect::new(100.0, 40.0, 405.5, 300.0);
    let metrics = ScrollbarMetrics { insets: [8.0, 6.0, 4.0, 2.0], cell: (9.0, 18.0), scale: 2.0 };
    let width = crate::app::scrollbar_input::SCROLLBAR_WIDTH_PX * metrics.scale;
    let content_right = pane.x + pane.w - metrics.insets[1];
    let row_y = pane.y + 50.0;
    let owns = |metrics: Option<ScrollbarMetrics>, pixel_x: f32| {
        pane_scrollbar_owns_pointer(
            ScrollbarMode::Always,
            pane,
            metrics,
            (pixel_x, row_y),
            false,
            false,
        )
    };
    assert!(owns(Some(metrics), content_right - 0.5), "just inside the padded right edge");
    assert!(owns(Some(metrics), content_right - width + 0.5), "the scaled gutter's left edge");
    assert!(!owns(Some(metrics), content_right - width - 0.5), "left of the scaled gutter");
    assert!(!owns(Some(metrics), content_right + 0.5), "in the right padding, outside the bar");
    let logical = crate::app::scrollbar_input::SCROLLBAR_WIDTH_PX;
    assert!(owns(None, pane.x + pane.w - logical + 0.5), "headless: the outer rect's gutter");
    assert!(!owns(None, pane.x + pane.w - logical - 0.5));
    assert!(!pane_scrollbar_owns_pointer(
        ScrollbarMode::Never,
        pane,
        Some(metrics),
        (content_right - 0.5, row_y),
        true,
        true
    ));
}

#[test]
fn any_motion_without_pressed_gesture_uses_current_pane_profile_and_modifiers() {
    // Hover motion is live rather than latched: only current AnyMotion emits,
    // carrying the current pane, profile, coordinates, and modifiers.
    assert_eq!(
        no_button_motion_report(
            pointer_cell(9, 2, 5),
            MouseTracking::AnyMotion,
            sonicterm_vt::vt::MouseFormat::X10,
            ModifiersState::SHIFT | ModifiersState::CONTROL,
            false,
        ),
        Some(PointerMotionRoute::Report {
            pane_id: 9,
            format: sonicterm_vt::vt::MouseFormat::X10,
            row: 2,
            col: 5,
            pixel: (0, 0),
            modifiers: ModifiersState::SHIFT | ModifiersState::CONTROL,
        })
    );
    assert_eq!(
        no_button_motion_report(
            pointer_cell(9, 2, 5),
            MouseTracking::ButtonMotion,
            sonicterm_vt::vt::MouseFormat::Sgr,
            ModifiersState::empty(),
            false,
        ),
        None
    );
    assert_eq!(
        no_button_motion_report(
            pointer_cell(9, 2, 5),
            MouseTracking::AnyMotion,
            sonicterm_vt::vt::MouseFormat::Sgr,
            ModifiersState::empty(),
            true,
        ),
        None
    );
}

#[test]
fn terminal_release_uses_press_pane_profile_and_last_same_pane_cell() {
    // Same-pane motion advances the retained cell; crossing panes or leaving the
    // grid does not, and release consumes the latched press pane/profile.
    let mut gesture = begin_pointer_gesture(
        pointer_cell(7, 1, 2),
        MouseTracking::AnyMotion,
        sonicterm_vt::vt::MouseFormat::X10,
        false,
        ModifiersState::empty(),
        false,
    )
    .expect("tracked press must create a terminal gesture");
    let _ = route_pressed_pointer_motion(
        &mut gesture,
        Some(pointer_cell(7, 4, 5)),
        (0, 0),
        ModifiersState::empty(),
    );
    let _ = route_pressed_pointer_motion(
        &mut gesture,
        Some(pointer_cell(8, 9, 10)),
        (0, 0),
        ModifiersState::empty(),
    );
    let _ = route_pressed_pointer_motion(&mut gesture, None, (0, 0), ModifiersState::empty());

    assert_eq!(
        take_pointer_release(&mut Some(gesture), ModifiersState::ALT),
        Some(PointerMotionRoute::Report {
            pane_id: 7,
            format: sonicterm_vt::vt::MouseFormat::X10,
            row: 4,
            col: 5,
            pixel: (0, 0),
            modifiers: ModifiersState::ALT,
        })
    );
}

#[test]
fn focus_loss_releases_terminal_owner_and_silently_clears_local_owner() {
    // Focus loss consumes both owners, but only a terminal-owned gesture emits
    // a release from its latched pane/profile/cell with current modifiers.
    let mut terminal = begin_pointer_gesture(
        pointer_cell(7, 1, 2),
        MouseTracking::ButtonMotion,
        sonicterm_vt::vt::MouseFormat::X10,
        false,
        ModifiersState::empty(),
        false,
    );
    if let Some(gesture) = terminal.as_mut() {
        let _ = route_pressed_pointer_motion(
            gesture,
            Some(pointer_cell(7, 4, 5)),
            (0, 0),
            ModifiersState::empty(),
        );
    }
    assert_eq!(
        take_focus_loss_pointer_release(&mut terminal, ModifiersState::ALT),
        Some(PointerMotionRoute::Report {
            pane_id: 7,
            format: sonicterm_vt::vt::MouseFormat::X10,
            row: 4,
            col: 5,
            pixel: (0, 0),
            modifiers: ModifiersState::ALT,
        })
    );
    assert_eq!(terminal, None);

    let mut local = begin_pointer_gesture(
        pointer_cell(9, 3, 6),
        MouseTracking::AnyMotion,
        sonicterm_vt::vt::MouseFormat::Sgr,
        false,
        ModifiersState::SHIFT,
        false,
    );
    assert_eq!(take_focus_loss_pointer_release(&mut local, ModifiersState::empty()), None);
    assert_eq!(local, None);
}

#[test]
fn main_and_child_focus_loss_share_release_helper() {
    // One native focus route releases recorded pointer ownership before its bounded source-pane write.
    let source =
        concat!(include_str!("window_keyboard.rs"), "\n", include_str!("window_keyboard_ime.rs"));
    let (_, focus) = source.split_once("pub(super) fn handle_window_focus_changed(").unwrap();
    let focus = focus.split("fn handle_window_ime(").next().unwrap();
    assert!(
        focus.find("self.release_window_native_keys(win_id)").unwrap()
            < focus.find("take_focus_loss_pointer_release(").unwrap()
    );
    assert!(
        focus.find("take_focus_loss_pointer_release(").unwrap()
            < focus
                .find("self.write_to_pane(pane_id, bytes, PtyInputSource::PointerButton)")
                .unwrap()
    );
    assert!(!CHILD_SOURCES.contains("take_focus_loss_pointer_release("));
}

/// A repeated key keeps its terminal owner even if local UI opens after the press.
#[test]
fn terminal_repeat_owner_is_resolved_before_local_input_owners() {
    let key = PhysicalKey::Code(KeyCode::KeyA);
    let panes = std::collections::BTreeMap::from([
        (7, crate::app::HeldKey::Legacy),
        (11, crate::app::HeldKey::Legacy),
    ]);
    let mut pressed = std::collections::HashMap::from([(key, panes.clone())]);

    assert_eq!(terminal_repeat_targets(&pressed, key, true), Some(panes.clone()));
    assert_eq!(terminal_repeat_targets(&pressed, key, false), None);
    assert_eq!(pressed.remove(&key), Some(panes));

    let source =
        concat!(include_str!("window_keyboard.rs"), "\n", include_str!("window_keyboard_ime.rs"));
    let (_, keyboard) = source.split_once("pub(super) fn handle_window_keyboard(").unwrap();
    let keyboard = keyboard.split("pub(super) fn handle_window_modifiers_changed(").next().unwrap();
    let release = keyboard.find("take_release_routes(").expect("release ownership lookup");
    let repeat = keyboard.find("terminal_repeat_targets(").expect("repeat ownership lookup");
    let quit = keyboard.find("self.on_quit_chord_pressed(win_id, event.repeat)").unwrap();
    let owners = keyboard
        .find("match self.window_key_owner(win_id)")
        .expect("source-window owner selection");
    assert!(release < repeat && repeat < quit && quit < owners);
    assert!(!keyboard.contains("self.registry.frontmost_window ="));
}

#[test]
fn child_no_button_motion_respects_each_child_ui_owner() {
    // Production child routing computes `ui_consumed` from these exact fields;
    // each owner must suppress AnyMotion while an otherwise identical cell reports.
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    let window = app.__test_seed_child_window(&["child"]);
    let pane = app.__test_child_pane_ids(window).expect("seeded child window")[0];
    let cell = pointer_cell(pane, 6, 7);

    let child = app.registry.windows.get(&window).expect("seeded child state");
    assert!(matches!(
        child_no_button_motion_report(child, cell, MouseTracking::AnyMotion, sonicterm_vt::vt::MouseFormat::Sgr, false),
        Some(PointerMotionRoute::Report { pane_id, .. }) if pane_id == pane
    ));

    app.registry.windows.get_mut(&window).unwrap().splitter_hover = Some(SplitAxis::Vertical);
    assert_eq!(
        child_no_button_motion_report(
            app.registry.windows.get(&window).unwrap(),
            cell,
            MouseTracking::AnyMotion,
            sonicterm_vt::vt::MouseFormat::Sgr,
            false,
        ),
        None
    );
    app.registry.windows.get_mut(&window).unwrap().splitter_hover = None;

    app.registry.windows.get_mut(&window).unwrap().hovered_url = Some(HoveredUrl {
        label: None,
        cells: sonicterm_render_model::inputs::HoveredUrlCells::single(pane, 6, 7, 8, true)
            .unwrap(),
        url: "https://example.com".into(),
    });
    assert_eq!(
        child_no_button_motion_report(
            app.registry.windows.get(&window).unwrap(),
            cell,
            MouseTracking::AnyMotion,
            sonicterm_vt::vt::MouseFormat::Sgr,
            false,
        ),
        None
    );
    app.registry.windows.get_mut(&window).unwrap().hovered_url = None;

    app.registry.windows.get_mut(&window).unwrap().hover_link = true;
    assert_eq!(
        child_no_button_motion_report(
            app.registry.windows.get(&window).unwrap(),
            cell,
            MouseTracking::AnyMotion,
            sonicterm_vt::vt::MouseFormat::Sgr,
            false,
        ),
        None
    );
    app.registry.windows.get_mut(&window).unwrap().hover_link = false;

    assert_eq!(
        child_no_button_motion_report(
            app.registry.windows.get(&window).unwrap(),
            cell,
            MouseTracking::AnyMotion,
            sonicterm_vt::vt::MouseFormat::Sgr,
            true,
        ),
        None
    );
}

#[test]
fn pointer_cleanup_clears_latched_gesture() {
    // Focus-loss and global drag cleanup share this primitive, preventing a
    // gesture whose release was lost from resuming on a later cursor event.
    let mut gesture = begin_pointer_gesture(
        pointer_cell(7, 0, 0),
        MouseTracking::Button,
        sonicterm_vt::vt::MouseFormat::Sgr,
        false,
        ModifiersState::empty(),
        false,
    );
    assert!(cancel_pointer_gesture(&mut gesture));
    assert_eq!(gesture, None);
    assert!(!cancel_pointer_gesture(&mut gesture));
}

#[test]
fn explicit_quit_app_binding_is_quit_chord_any_key() {
    // An explicit `quit_app` binding fires the guard regardless of chord or
    // platform — this is the cross-platform / user-rebind path.
    assert!(is_quit_chord("super+q", Some(&Action::QuitApp)));
    assert!(is_quit_chord("ctrl+shift+q", Some(&Action::QuitApp)));
}

#[test]
fn super_q_bound_elsewhere_is_not_quit_chord() {
    // If the user deliberately rebound super+q to another action, respect it.
    assert!(!is_quit_chord("super+q", Some(&Action::CloseActivePaneOrTab)));
    assert!(!is_quit_chord("super+q", Some(&Action::NewTab)));
}

#[test]
fn other_chords_unbound_are_not_quit_chord() {
    // Unbound non-quit chords must never trigger quit (they fall through to
    // the PTY as normal input).
    assert!(!is_quit_chord("super+w", None));
    assert!(!is_quit_chord("q", None));
    assert!(!is_quit_chord("super+shift+q", None));
}

#[cfg(target_os = "macos")]
#[test]
fn unbound_super_q_is_quit_chord_on_macos() {
    // The reported bug: a user keymap with no `super+q` binding must still
    // quit on macOS (Cmd+Q is a system chord) instead of typing a literal q.
    assert!(is_quit_chord("super+q", None));
}

#[cfg(not(target_os = "macos"))]
#[test]
fn unbound_super_q_is_not_quit_chord_off_macos() {
    // Off macOS, Cmd+Q is not a system quit chord; only an explicit binding
    // quits.
    assert!(!is_quit_chord("super+q", None));
}

/// The monitor refresh runs before the child dispatch, and un-occlusion refreshes before visibility settles.
#[test]
fn monitor_refresh_precedes_child_dispatch_and_occlusion_settlement() {
    let event_source = concat!(
        include_str!("window_event.rs"),
        "\n",
        include_str!("window_event_pointer.rs"),
        "\n",
        include_str!("window_event_redraw.rs")
    )
    .replace("\r\n", "\n");
    let dispatch_start = event_source.find("pub(super) fn do_window_event(").unwrap();
    let dispatch = &event_source[dispatch_start..];
    let refresh = dispatch.find("refresh_monitor_for_event(").expect("the dispatcher refreshes");
    let child =
        dispatch.find("handle_child_window_event(").expect("the dispatcher routes children");
    assert!(refresh < child, "main and child windows share the refresh");
    let redraw_source = concat!(
        include_str!("redraw.rs"),
        "\n",
        include_str!("redraw_admission.rs"),
        "\n",
        include_str!("redraw_state.rs"),
        "\n",
        include_str!("redraw_window.rs")
    )
    .replace("\r\n", "\n");
    let occlusion_start = redraw_source.find("pub(super) fn handle_window_occlusion(").unwrap();
    let occlusion = &redraw_source[occlusion_start..];
    let refresh = occlusion.find("refresh_monitor_period(").expect("un-occlusion refreshes");
    let observe = occlusion.find("observe_native_occlusion(").unwrap();
    assert!(refresh < observe, "the period is current before the visible frame is requested");
}

/// Focus, resize, move and un-occlusion refresh each window's monitor period from its own
/// monitor; losing focus and becoming occluded do not, and an unavailable rate keeps the last one.
#[test]
fn monitor_period_refreshes_on_focus_resize_move_and_unocclusion() {
    use std::time::Duration;
    use winit::{
        dpi::{PhysicalPosition, PhysicalSize},
        event::WindowEvent,
    };
    let refreshed = Duration::from_micros(6_944);
    let initial = Duration::from_micros(16_667);
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.__test_synthetic_main();
    let main = app.registry.main_window_id.unwrap();
    let child = app.__test_seed_child_window(&["child"]);
    for id in [main, child] {
        let reset = |app: &mut App, rate: Option<u32>| {
            let window = app.registry.windows.get_mut(&id).unwrap();
            window.redraw.monitor_period = initial;
            window.redraw.monitor_rate_override = Some(rate);
        };
        let period = |app: &App| app.registry.windows[&id].redraw.monitor_period;
        for (event, refreshes) in [
            (WindowEvent::Focused(true), true),
            (WindowEvent::Resized(PhysicalSize::new(800, 600)), true),
            (WindowEvent::Moved(PhysicalPosition::new(10, 20)), true),
            (WindowEvent::Focused(false), false),
        ] {
            reset(&mut app, Some(144_000));
            app.refresh_monitor_for_event(id, &event);
            let expected = if refreshes { refreshed } else { initial };
            assert_eq!(period(&app), expected, "{event:?} on {id:?}");
        }
        reset(&mut app, Some(144_000));
        app.handle_window_occlusion(id, true);
        assert_eq!(period(&app), initial, "becoming occluded does not refresh");
        app.handle_window_occlusion(id, false);
        assert_eq!(period(&app), refreshed, "un-occlusion refreshes");
        // An unavailable or zero rate keeps the last known period.
        for rate in [None, Some(0)] {
            app.registry.windows.get_mut(&id).unwrap().redraw.monitor_rate_override = Some(rate);
            app.refresh_monitor_for_event(id, &WindowEvent::Focused(true));
            assert_eq!(period(&app), refreshed, "rate {rate:?} keeps the last period");
        }
    }
    // A test cannot build `ScaleFactorChanged`, whose size writer is private to winit; pin its arm.
    let source = concat!(
        include_str!("redraw.rs"),
        "\n",
        include_str!("redraw_admission.rs"),
        "\n",
        include_str!("redraw_state.rs"),
        "\n",
        include_str!("redraw_window.rs")
    )
    .replace("\r\n", "\n");
    let start = source.find("pub(super) fn refresh_monitor_for_event(").unwrap();
    let helper = &source[start..start + source[start..].find("\n    }\n").unwrap()];
    assert!(helper.contains("WindowEvent::ScaleFactorChanged { .. }"), "{helper}");
}
