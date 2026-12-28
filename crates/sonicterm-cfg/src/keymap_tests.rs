use super::*;

#[test]
fn default_keymap_path_lives_under_dot_sonicterm() {
    let path = default_user_keymap_path().expect("home dir should exist in tests");
    assert!(path.starts_with(crate::config::default_config_dir().unwrap()));
    let expected_name = format!("{}.toml", platform_default_keymap_name());
    assert_eq!(path.file_name().and_then(|name| name.to_str()), Some(expected_name.as_str()));
    assert_eq!(
        path.parent().and_then(|parent| parent.file_name()).and_then(|name| name.to_str()),
        Some("keymaps")
    );
}

/// A dot inside a logical name is not an implicit filesystem extension.
///
/// Only an explicit `.toml` suffix selects direct-path handling; versioned names
/// still search the user and bundled keymap directories.
#[test]
fn dotted_logical_name_resolves_through_keymap_directories() {
    let assets = Path::new("/bundle/assets");

    assert_eq!(
        Keymap::resolve_path_with("sonicterm-v1.2", assets, None).unwrap(),
        assets.join("keymaps/sonicterm-v1.2.toml")
    );
}

/// Explicit relative and Windows-shaped paths stay direct on every build host.
///
/// Testing Windows syntax unconditionally prevents a portable config from being
/// reclassified merely because the current runner uses POSIX path components.
#[test]
fn only_explicit_path_shapes_bypass_named_keymap_lookup() {
    let assets = Path::new("/bundle/assets");
    for direct in [
        "custom.toml",
        "CUSTOM.TOML",
        "./custom",
        "../custom",
        "folder/custom",
        r"folder\custom",
        r"C:\keymaps\custom",
        r"\\server\share\custom",
    ] {
        assert_eq!(
            Keymap::resolve_path_with(direct, assets, None).unwrap(),
            PathBuf::from(direct),
            "{direct:?} must remain an explicit path anchored to process CWD when relative"
        );
    }
    let absolute = std::env::current_dir().unwrap().join("custom-keymap");
    assert_eq!(
        Keymap::resolve_path_with(absolute.to_str().unwrap(), assets, None).unwrap(),
        absolute
    );
}

/// Named keymaps prefer the user directory and otherwise use bundled assets.
#[test]
fn named_keymap_resolution_prefers_user_over_bundled_assets() {
    let root =
        std::env::temp_dir().join(format!("sonicterm-keymap-resolution-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let user = root.join("user");
    let assets = root.join("assets");
    let user_keymap = user.join("keymaps/custom.toml");
    std::fs::create_dir_all(user_keymap.parent().unwrap()).unwrap();
    std::fs::create_dir_all(assets.join("keymaps")).unwrap();
    std::fs::write(&user_keymap, "user").unwrap();

    assert_eq!(Keymap::resolve_path_with("custom", &assets, Some(&user)).unwrap(), user_keymap);
    assert_eq!(
        Keymap::resolve_path_with("missing", &assets, Some(&user)).unwrap(),
        assets.join("keymaps/missing.toml")
    );

    std::fs::remove_dir_all(root).unwrap();
}

/// The portable `user` alias creates and selects the host platform keymap.
#[test]
fn user_alias_seeds_and_resolves_the_platform_default_keymap() {
    let root =
        std::env::temp_dir().join(format!("sonicterm-keymap-user-alias-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let assets = root.join("assets");
    let user = root.join("user");

    let resolved = Keymap::resolve_path_with("user", &assets, Some(&user)).unwrap();
    assert_eq!(
        resolved,
        user.join("keymaps").join(format!("{}.toml", platform_default_keymap_name()))
    );
    assert_eq!(std::fs::read_to_string(&resolved).unwrap(), Keymap::bundled_default_text());
    std::fs::write(&resolved, "user edit").unwrap();
    assert_eq!(Keymap::resolve_path_with("user", &assets, Some(&user)).unwrap(), resolved);
    assert_eq!(std::fs::read_to_string(&resolved).unwrap(), "user edit");

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn windows_default_leaves_alt_v_for_terminal_apps() {
    if !cfg!(target_os = "windows") {
        return;
    }
    let keymap = Keymap::bundled_default();

    assert_eq!(keymap.lookup("alt+v"), None);
    assert_eq!(keymap.lookup("ctrl+shift+v"), Some(&Action::PasteFromClipboard));
}

/// Every bundled platform keymap must parse cleanly with the strict loader.
///
/// Regression guard: when an action is removed/renamed in the
/// `Action` enum (as `show_keymap_cheatsheet` was), the bundled
/// keymap that still references it would make `toml::from_str::<Keymap>`
/// fail on the unknown variant. At runtime that whole-document failure
/// drops *every* binding and silently falls back to defaults. Parsing each
/// shipped keymap here turns that into a compile-time-embedded CI failure
/// instead of a broken keymap reaching users.
#[test]
fn every_bundled_keymap_parses_with_no_dead_actions() {
    let bundles: [(&str, &str); 3] = [
        ("macos", include_str!("../../../assets/keymaps/sonicterm-macos.toml")),
        ("windows", include_str!("../../../assets/keymaps/sonicterm-windows.toml")),
        ("linux", include_str!("../../../assets/keymaps/sonicterm-linux.toml")),
    ];
    for (os, text) in bundles {
        let keymap: Keymap = toml::from_str(text).unwrap_or_else(|error| {
            panic!("bundled {os} keymap must parse (dead action?): {error}")
        });
        assert!(!keymap.bindings.is_empty(), "bundled {os} keymap should have bindings");
        assert!(
            keymap.bindings.iter().all(|binding| binding.action.0 != Action::MoveTabToNewWindow),
            "bundled {os} keymap must leave Move Tab to New Window unbound"
        );
        assert!(
            keymap.bindings.iter().all(|binding| binding.action.0 != Action::SaveCurrentSettings),
            "bundled {os} keymap must leave Save Current Settings unbound"
        );
    }
}

#[test]
fn move_tab_to_new_window_action_parses_for_user_bindings() {
    let source = r#"
[meta]
name = "test"
version = "1"

[[binding]]
keys = "alt+shift+n"
action = "move_tab_to_new_window"
"#;
    let keymap: Keymap = toml::from_str(source).expect("action should deserialize");
    assert_eq!(keymap.lookup("alt+shift+n"), Some(&Action::MoveTabToNewWindow));
}

#[test]
fn rename_window_action_parses_for_user_bindings() {
    // Window naming is bindable without adding or changing a bundled shortcut.
    let source = r#"
[meta]
name = "test"
version = "1"

[[binding]]
keys = "alt+shift+n"
action = "rename_window"
"#;
    let parsed: Result<Keymap, _> = toml::from_str(source);
    assert!(parsed.is_ok(), "rename_window must deserialize: {parsed:?}");
    let keymap = parsed.unwrap();
    assert_eq!(format!("{:?}", keymap.lookup("alt+shift+n").unwrap()), "RenameWindow");
}

#[test]
fn save_current_settings_action_parses_for_user_bindings() {
    // Contract: users can bind the save action even though bundled keymaps leave it unbound.
    let source = r#"
[meta]
name = "test"
version = "1"

[[binding]]
keys = "alt+shift+s"
action = "save_current_settings"
"#;
    let keymap: Keymap = toml::from_str(source).expect("action should deserialize");
    assert_eq!(keymap.lookup("alt+shift+s"), Some(&Action::SaveCurrentSettings));
}

/// Contract: both memory-report actions deserialize from their snake_case names, and no bundled
/// keymap binds them or the report window's copy-all chords, so those chords stay free for the
/// report window's own key path and for programs running in a terminal pane.
#[test]
fn memory_report_actions_parse_and_stay_unbound_in_bundled_keymaps() {
    let source = r#"
[meta]
name = "test"
version = "1"

[[binding]]
keys = "alt+shift+m"
action = "show_memory_usage"

[[binding]]
keys = "alt+shift+r"
action = "copy_memory_report"
"#;
    let keymap: Keymap = toml::from_str(source).expect("memory actions should deserialize");
    assert_eq!(keymap.lookup("alt+shift+m"), Some(&Action::ShowMemoryUsage));
    assert_eq!(keymap.lookup("alt+shift+r"), Some(&Action::CopyMemoryReport));

    let bundles: [(&str, &str); 4] = [
        ("generic", include_str!("../../../assets/keymaps/sonicterm.toml")),
        ("macos", include_str!("../../../assets/keymaps/sonicterm-macos.toml")),
        ("windows", include_str!("../../../assets/keymaps/sonicterm-windows.toml")),
        ("linux", include_str!("../../../assets/keymaps/sonicterm-linux.toml")),
    ];
    for (os, text) in bundles {
        let bundled: Keymap = toml::from_str(text).expect("bundled keymap parses");
        assert!(
            bundled.bindings.iter().all(|binding| !matches!(
                binding.action.0,
                Action::ShowMemoryUsage | Action::CopyMemoryReport
            )),
            "bundled {os} keymap must leave the memory-report actions unbound"
        );
        // The default-handler command changes system state, so it stays palette-only.
        assert!(
            bundled.bindings.iter().all(|binding| binding.action.0 != Action::SetDefaultHandlers),
            "bundled {os} keymap must leave the default-handler command unbound"
        );
        for chord in ["super+shift+c", "alt+shift+c"] {
            assert_eq!(bundled.lookup(chord), None, "bundled {os} keymap must not bind {chord}");
        }
    }
}

/// Contract: `focus_status_line` deserializes from its snake_case name for a user binding, and no
/// bundled keymap binds it, because it has no default binding.
#[test]
fn focus_status_line_parses_and_has_no_default_binding() {
    let source = "[meta]\nname = \"test\"\nversion = \"1\"\n\n[[binding]]\nkeys = \"alt+shift+s\"\naction = \"focus_status_line\"\n";
    let keymap: Keymap = toml::from_str(source).expect("focus_status_line should deserialize");
    assert_eq!(keymap.lookup("alt+shift+s"), Some(&Action::FocusStatusLine));
    for text in [
        include_str!("../../../assets/keymaps/sonicterm.toml"),
        include_str!("../../../assets/keymaps/sonicterm-macos.toml"),
        include_str!("../../../assets/keymaps/sonicterm-windows.toml"),
        include_str!("../../../assets/keymaps/sonicterm-linux.toml"),
    ] {
        let bundled: Keymap = toml::from_str(text).expect("bundled keymap parses");
        assert!(bundled.bindings.iter().all(|binding| binding.action.0 != Action::FocusStatusLine));
    }
}

/// Contract: `show_agents` deserializes from its snake_case name for a user binding, and no
/// bundled keymap binds it, because the Agents page has no default key.
#[test]
fn show_agents_parses_and_has_no_default_binding() {
    let source = "[meta]\nname = \"test\"\nversion = \"1\"\n\n[[binding]]\nkeys = \"alt+shift+g\"\naction = \"show_agents\"\n";
    let keymap: Keymap = toml::from_str(source).expect("show_agents should deserialize");
    assert_eq!(keymap.lookup("alt+shift+g"), Some(&Action::ShowAgents));
    for text in [
        include_str!("../../../assets/keymaps/sonicterm.toml"),
        include_str!("../../../assets/keymaps/sonicterm-macos.toml"),
        include_str!("../../../assets/keymaps/sonicterm-windows.toml"),
        include_str!("../../../assets/keymaps/sonicterm-linux.toml"),
    ] {
        let bundled: Keymap = toml::from_str(text).expect("bundled keymap parses");
        assert!(bundled.bindings.iter().all(|binding| binding.action.0 != Action::ShowAgents));
    }
}

/// `bundled_default()` (the runtime fallback) parses for the host platform.
#[test]
fn bundled_default_parses() {
    let keymap = Keymap::bundled_default();
    assert!(!keymap.bindings.is_empty(), "bundled default must have bindings");
}

/// Documents the raw-serde failure mode: a single unknown
/// action makes a *whole-document* `toml::from_str::<Keymap>` fail. This is
/// the low-level behavior the resilient loader (`parse_resilient`) now wraps
/// so a stale action no longer drops the user's whole keymap.
#[test]
fn unknown_action_fails_whole_document_serde_parse() {
    let toml_src = r#"
[meta]
name = "test"
version = "1"

[[binding]]
keys = "super+t"
action = "new_tab"

[[binding]]
keys = "super+shift+?"
action = "show_keymap_cheatsheet"
"#;
    let parsed: Result<Keymap, _> = toml::from_str(toml_src);
    assert!(parsed.is_err(), "raw serde must fail the whole parse on one unknown action");
    let msg = format!("{}", parsed.unwrap_err());
    assert!(
        msg.contains("show_keymap_cheatsheet") || msg.contains("unknown variant"),
        "error should name the offending action; got: {msg}"
    );
}

/// fix: the resilient loader keeps valid bindings and drops only the
/// one referencing a removed action — instead of discarding the whole
/// keymap and falling back to defaults.
#[test]
fn resilient_parse_drops_only_the_unknown_action_binding() {
    let toml_src = r#"
[meta]
name = "test"
version = "1"

[[binding]]
keys = "super+t"
action = "new_tab"

[[binding]]
keys = "super+shift+?"
action = "show_keymap_cheatsheet"

[[binding]]
keys = "super+w"
action = "close_active_pane_or_tab"
"#;
    let keymap = Keymap::parse_resilient(toml_src, "test").expect("structurally valid -> Ok");
    assert_eq!(keymap.bindings.len(), 2, "only the unknown-action binding should be dropped");
    assert_eq!(keymap.lookup("super+t"), Some(&Action::NewTab));
    assert_eq!(keymap.lookup("super+w"), Some(&Action::CloseActivePaneOrTab));
    assert!(keymap.lookup("super+shift+?").is_none(), "dead binding must not resolve");
}

/// Run `body` and return its value with every `WARN` message this thread
/// emitted while it ran.
///
/// tracing caches a call site's interest when a thread first reaches it, and
/// while only one subscriber is registered it asks just that thread's default
/// subscriber. A scoped subscriber would therefore miss a warning whose call
/// site a parallel test reached first without one. One process-wide subscriber
/// avoids that: it answers `sometimes` for every call site and records only
/// events from threads inside this helper, so parallel tests can neither
/// disable a call site for each other nor add messages to another test's result.
fn capture_warnings<T>(body: impl FnOnce() -> T) -> (T, Vec<String>) {
    use std::cell::RefCell;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Once;
    use tracing::field::{Field, Visit};
    use tracing::level_filters::LevelFilter;
    use tracing::span::{Attributes, Record};
    use tracing::subscriber::Interest;
    use tracing::{Event, Level, Metadata};

    thread_local! {
        // `Some` only while this thread runs a `capture_warnings` body.
        static CAPTURED: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
    }
    // Holds the level filter at `OFF` until the global subscriber is installed.
    static ARMED: AtomicBool = AtomicBool::new(false);
    static INSTALL: Once = Once::new();

    struct ThreadCapture;
    struct Message(String);

    impl Visit for Message {
        fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
            if field.name() == "message" {
                self.0 = format!("{value:?}");
            }
        }
    }

    impl tracing::Subscriber for ThreadCapture {
        fn register_callsite(&self, _: &'static Metadata<'static>) -> Interest {
            // Which thread captures changes from call to call, so `enabled` decides per event.
            Interest::sometimes()
        }
        fn max_level_hint(&self) -> Option<LevelFilter> {
            Some(if ARMED.load(Ordering::SeqCst) { LevelFilter::WARN } else { LevelFilter::OFF })
        }
        fn enabled(&self, metadata: &Metadata<'_>) -> bool {
            // A thread whose locals are already destroyed is not capturing.
            *metadata.level() == Level::WARN
                && CAPTURED.try_with(|captured| captured.borrow().is_some()).unwrap_or_default()
        }
        fn new_span(&self, _: &Attributes<'_>) -> tracing::span::Id {
            tracing::span::Id::from_u64(1)
        }
        fn record(&self, _: &tracing::span::Id, _: &Record<'_>) {}
        fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
        fn event(&self, event: &Event<'_>) {
            let mut message = Message(String::new());
            event.record(&mut message);
            // A thread whose locals are already destroyed has no result to add to.
            let _ = CAPTURED.try_with(|captured| {
                if let Some(warnings) = captured.borrow_mut().as_mut() {
                    warnings.push(message.0);
                }
            });
        }
        fn enter(&self, _: &tracing::span::Id) {}
        fn exit(&self, _: &tracing::span::Id) {}
    }

    INSTALL.call_once(|| {
        tracing::subscriber::set_global_default(ThreadCapture)
            .expect("no other global subscriber is installed in this test binary");
        // Raise the level filter only once threads without their own subscriber resolve
        // to this one, so no call site caches `never` from the unset default.
        ARMED.store(true, Ordering::SeqCst);
        tracing::callsite::rebuild_interest_cache();
    });
    CAPTURED.set(Some(Vec::new()));
    let value = body();
    (value, CAPTURED.take().unwrap_or_default())
}

/// Emit one `WARN` from a call site that only
/// `capture_warnings_records_after_an_uncaptured_thread_reaches_the_call_site_first`
/// reaches, so that test decides which thread registers the call site first.
fn warn_from_private_probe() {
    tracing::warn!("private capture probe");
}

/// A warning emitted inside `capture_warnings` is recorded even when a thread
/// without a capture reached the same call site first.
///
/// That first thread's own warning is not part of the result, so exactly one
/// message is expected.
#[test]
fn capture_warnings_records_after_an_uncaptured_thread_reaches_the_call_site_first() {
    let ((), warnings) = capture_warnings(|| {
        std::thread::spawn(warn_from_private_probe).join().expect("the probe thread completes");
        warn_from_private_probe();
    });
    assert_eq!(warnings, ["private capture probe"]);
}

/// `open_ssh_pane` is not an action, so a keymap that binds it keeps its other
/// bindings, drops that one, and names the dropped binding's keys in a warning.
#[test]
fn resilient_parse_warns_and_drops_an_open_ssh_pane_binding() {
    let toml_src = r#"
[meta]
name = "test"
version = "1"

[[binding]]
keys = "super+t"
action = "new_tab"

[[binding]]
keys = "super+shift+s"
action = { open_ssh_pane = "alice@example.com" }

[[binding]]
keys = "super+w"
action = "close_active_pane_or_tab"
"#;
    let (keymap, warnings) = capture_warnings(|| {
        Keymap::parse_resilient(toml_src, "test").expect("structurally valid -> Ok")
    });
    assert_eq!(keymap.bindings.len(), 2, "only the open_ssh_pane binding should be dropped");
    assert_eq!(keymap.lookup("super+t"), Some(&Action::NewTab));
    assert_eq!(keymap.lookup("super+w"), Some(&Action::CloseActivePaneOrTab));
    assert!(keymap.lookup("super+shift+s").is_none(), "the dropped binding must not resolve");
    assert!(
        warnings.iter().any(|warning| warning.contains("skipping keymap binding")
            && warning.contains("super+shift+s")),
        "a warning must name the dropped binding's keys; got {warnings:?}"
    );
}

/// Parameterized actions in table form (`{ activate_tab = 0 }`,
/// `{ scroll = "line_up" }`) must still resolve through the resilient path.
#[test]
fn resilient_parse_keeps_parameterized_table_actions() {
    let toml_src = r#"
[meta]
name = "test"
version = "1"

[[binding]]
keys = "super+1"
action = { activate_tab = 0 }

[[binding]]
keys = "super+k"
action = { scroll = "line_up" }
"#;
    let keymap = Keymap::parse_resilient(toml_src, "test").expect("valid");
    assert_eq!(keymap.bindings.len(), 2);
    assert_eq!(keymap.lookup("super+1"), Some(&Action::ActivateTab(0)));
    assert_eq!(keymap.lookup("super+k"), Some(&Action::Scroll(ScrollAction::LineUp)));
}

/// Structural damage (invalid TOML / missing `[meta]`) still returns `Err`,
/// so `load_or_default` keeps its bundled-default fallback for genuinely
/// broken files — only *unknown actions* are tolerated, not garbage.
#[test]
fn resilient_parse_still_errors_on_structural_damage() {
    let no_meta = r#"
[[binding]]
keys = "super+t"
action = "new_tab"
"#;
    assert!(Keymap::parse_resilient(no_meta, "test").is_err(), "missing [meta] must error");

    let garbage = "this is = = not toml [[[";
    assert!(Keymap::parse_resilient(garbage, "test").is_err(), "invalid TOML must error");
}

/// End-to-end: a keymap where *every* binding is a dead action parses to an
/// empty binding set (structurally valid). `load_or_default` then still has
/// the bundled default to fall back on if desired, but the resilient parse
/// itself does not error.
#[test]
fn resilient_parse_all_unknown_yields_empty_not_error() {
    let toml_src = r#"
[meta]
name = "test"
version = "1"

[[binding]]
keys = "super+shift+?"
action = "show_keymap_cheatsheet"
"#;
    let keymap = Keymap::parse_resilient(toml_src, "test").expect("structurally valid");
    assert!(
        keymap.bindings.is_empty(),
        "all-dead-action file yields no bindings (no panic, no error)"
    );
}

/// Contract: `toggle_status_line_clicks` deserializes from its snake_case name for a user
/// binding, and no bundled keymap binds it, because it has no default binding.
#[test]
fn toggle_status_line_clicks_parses_and_has_no_default_binding() {
    let source = "[meta]\nname = \"test\"\nversion = \"1\"\n\n[[binding]]\nkeys = \"f9\"\naction = \"toggle_status_line_clicks\"\n";
    let keymap: Keymap = toml::from_str(source).expect("toggle_status_line_clicks deserializes");
    assert_eq!(keymap.lookup("f9"), Some(&Action::ToggleStatusLineClicks));
    for text in [
        include_str!("../../../assets/keymaps/sonicterm.toml"),
        include_str!("../../../assets/keymaps/sonicterm-macos.toml"),
        include_str!("../../../assets/keymaps/sonicterm-windows.toml"),
        include_str!("../../../assets/keymaps/sonicterm-linux.toml"),
    ] {
        let bundled: Keymap = toml::from_str(text).expect("bundled keymap parses");
        assert!(bundled
            .bindings
            .iter()
            .all(|binding| binding.action.0 != Action::ToggleStatusLineClicks));
    }
}

/// Opening the config or keymap file never starts a command interpreter: `cmd` would split a
/// profile path at `&` and expand its `%`.
#[test]
fn opening_a_user_file_starts_no_command_interpreter() {
    let source = include_str!("keymap.rs");
    for interpreter in ["Command::new(\"cmd\")", "Command::new(\"powershell\")", "\"/c\""] {
        assert!(!source.contains(interpreter), "{interpreter}");
    }
    assert!(source.contains("crate::url_open::open_path(path)"));
}

/// `clear_scrollback` and `send_text` parse from a keymap; TOML's own escapes spell control bytes,
/// and text that is not a string is not an action.
#[test]
fn clear_scrollback_and_send_text_parse_with_toml_escapes() {
    let source = "[meta]\nname = \"test\"\nversion = \"1\"\n\n[[binding]]\nkeys = \"f8\"\naction = \"clear_scrollback\"\n\n[[binding]]\nkeys = \"shift+enter\"\naction = { send_text = \"a\\n\\u001b[Z\" }\n\n[[binding]]\nkeys = \"f9\"\naction = { send_text = 3 }\n";
    let keymap = Keymap::parse_resilient(source, "test").expect("the document parses");
    assert_eq!(keymap.lookup("f8"), Some(&Action::ClearScrollback));
    assert_eq!(
        keymap.lookup("shift+enter"),
        Some(&Action::SendText(sonicterm_types::TypedText("a\n\u{1b}[Z".into())))
    );
    assert_eq!(keymap.lookup("f9"), None);
}

/// Each platform's bundled keymap binds one free chord to `clear_scrollback`, and binds no chord
/// twice, so the new default takes no key another binding uses.
#[test]
fn bundled_keymaps_bind_clear_scrollback_to_a_free_chord() {
    for (text, chord) in [
        (include_str!("../../../assets/keymaps/sonicterm.toml"), "super+k"),
        (include_str!("../../../assets/keymaps/sonicterm-macos.toml"), "super+k"),
        (include_str!("../../../assets/keymaps/sonicterm-windows.toml"), "ctrl+shift+k"),
        (include_str!("../../../assets/keymaps/sonicterm-linux.toml"), "ctrl+shift+k"),
    ] {
        let bundled: Keymap = toml::from_str(text).expect("bundled keymap parses");
        let mut chords: Vec<_> =
            bundled.bindings.iter().map(|binding| binding.keys.as_str()).collect();
        assert_eq!(bundled.lookup(chord), Some(&Action::ClearScrollback), "{}", bundled.meta.name);
        let count = chords.len();
        chords.sort_unstable();
        chords.dedup();
        assert_eq!(chords.len(), count, "{} binds a chord twice", bundled.meta.name);
    }
}

/// Every way a keymap loads stores its chords in lower case, so a key press compares them as they
/// are, and a chord written in capitals still matches.
#[test]
fn loading_a_keymap_lowercases_its_chords_once() {
    let source = "[meta]\nname = \"test\"\nversion = \"1\"\n\n[[binding]]\nkeys = \"Super+Shift+T\"\naction = \"new_tab\"\n";
    for keymap in [
        Keymap::parse_resilient(source, "test").expect("resilient parse"),
        toml::from_str(source).expect("direct parse"),
    ] {
        assert_eq!(keymap.bindings[0].keys, "super+shift+t");
        assert_eq!(keymap.lookup("SUPER+shift+t"), Some(&Action::NewTab));
    }
}
