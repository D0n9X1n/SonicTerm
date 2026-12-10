use std::time::Instant;

use sonicterm_cfg::{config::Config, keymap::Keymap, theme::Theme};
use sonicterm_io::proc_info::ForegroundProcess;
use sonicterm_ui::tab_icons::{tab_icon_policy, with_scoped_tab_icons};
use sonicterm_ui::tabs::{CommandStatus, StatusMarker};

use crate::app::App;

/// Startup publishes validated overrides before any first-frame or launch title is formatted.
#[test]
fn startup_seeds_tab_icon_policy_before_title_generation() {
    with_scoped_tab_icons(|| {
        let mut config = Config::default();
        config.tab_icons.insert("claude".into(), "\u{e001}".into());
        let _app = App::new(Theme::default(), config, Keymap::default());
        assert_eq!(tab_icon_policy().icon_for_process(Some("claude"), false), '\u{e001}');
        assert_eq!(
            sonicterm_ui::tab_title::format_tab_title(0, None, Some("claude"), None),
            "#1 \u{e001} shell"
        );
    });
}

/// Reload refreshes generated active and inactive labels in every terminal window without touching raw text or tab state.
#[test]
fn reload_updates_generated_labels_and_restores_removed_overrides_without_moving_layout() {
    with_scoped_tab_icons(|| {
        let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
        app.__test_seed_tab("generated");
        app.__test_seed_tab("#2 \u{ec82} literal");
        let main = app.registry.main_window_id.unwrap();
        let child = app.__test_seed_child_window(&["generated child", "raw child"]);
        let report = app.__test_seed_child_window(&["report"]);
        app.registry.windows.get_mut(&report).unwrap().role = crate::app::WindowRole::MemoryReport;
        let now = Instant::now();
        for id in [main, child, report] {
            let window = app.registry.windows.get_mut(&id).unwrap();
            let pane_id = window.tab_states[0].active_pane;
            let pane = window.panes.get_mut(&pane_id).unwrap();
            pane.fg_proc_cache =
                Some((now, Some(ForegroundProcess { name: "claude".into(), privileged: false })));
            pane.parser
                .lock()
                .advance(b"\x1b]7;file://localhost/work/project\x07\x1b]1;OSC body\x07");
            window.tabs.set_titles(
                0,
                "#1 \u{ec82} work/project".into(),
                Some("OSC body".into()),
                pane_id,
            );
            window.tabs.set_status_marker(0, Some(StatusMarker::Done));
            window.tabs.set_command_status(0, CommandStatus::Running(now));
            window.tabs.set_foreground_privileged(0, false);
            window.tabs.mark(0, |marks| marks.bell = true);
            window.tabs.refresh_content_widths(now, false, 1, false, |content| {
                Some(content.display_text().chars().count() as f32 * 10.0)
            });
        }
        let custom_id = app.registry.windows[&child].tabs.tabs()[0].id;
        app.registry.windows.get_mut(&child).unwrap().tabs.set_custom_title(custom_id, "mine");
        // The child refreshes an active generated title; main keeps its generated title inactive.
        app.registry.windows.get_mut(&child).unwrap().tabs.activate(0);
        assert_eq!(app.registry.windows[&main].tabs.active_index(), 1);
        assert_eq!(app.registry.windows[&child].tabs.active_index(), 0);
        assert!(app.registry.windows[&child].tabs.active().unwrap().label_source_pane.is_some());
        let before: Vec<_> = [main, child, report]
            .into_iter()
            .map(|id| {
                let window = &app.registry.windows[&id];
                (
                    id,
                    window.tabs.active().map(|tab| tab.id),
                    window.tabs.laid_out_widths(),
                    window
                        .tabs
                        .tabs()
                        .iter()
                        .map(|tab| {
                            (
                                tab.title.clone(),
                                tab.marks,
                                tab.mark_stamps,
                                tab.command.clone(),
                                tab.status,
                            )
                        })
                        .collect::<Vec<_>>(),
                )
            })
            .collect();
        let mut config = Config::default();
        config.tab_icons.insert("claude".into(), "\u{e001}".into());
        app.apply_new_config(config);
        for (id, active, widths, tabs) in &before {
            let window = &app.registry.windows[id];
            assert_eq!(window.tabs.active().map(|tab| tab.id), *active);
            assert_eq!(window.tabs.laid_out_widths(), *widths);
            for (index, tab) in window.tabs.tabs().iter().enumerate() {
                assert_eq!(
                    (tab.marks, tab.mark_stamps, tab.command.clone(), tab.status),
                    (tabs[index].1, tabs[index].2, tabs[index].3.clone(), tabs[index].4)
                );
                if *id == report || index > 0 {
                    assert_eq!(tab.title, tabs[index].0);
                } else {
                    assert!(tab.title.starts_with("#1 \u{e001} "), "{}", tab.title);
                    assert!(tab.title.ends_with(if *id == child { "mine" } else { "OSC body" }));
                }
            }
        }
        app.apply_new_config(Config::default());
        for id in [main, child] {
            assert!(app.registry.windows[&id].tabs.tabs()[0].title.starts_with("#1 \u{ec82} "));
        }
        for (id, active, widths, tabs) in &before {
            let window = &app.registry.windows[id];
            assert_eq!(window.tabs.active().map(|tab| tab.id), *active);
            assert_eq!(window.tabs.laid_out_widths(), *widths);
            for (index, tab) in window.tabs.tabs().iter().enumerate() {
                if *id == report || index > 0 {
                    assert_eq!(tab.title, tabs[index].0);
                }
            }
        }
    });
}

/// Icon diagnostics are logged once per rejected raw entry on each reload, not once per tab or window.
#[test]
fn reload_emits_one_warning_per_rejected_icon_entry() {
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };
    use tracing_subscriber::{
        layer::{Context, SubscriberExt},
        Layer, Registry,
    };
    struct Warnings(Arc<AtomicUsize>);
    impl<S: tracing::Subscriber> Layer<S> for Warnings {
        fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
            if event.metadata().target() == "sonicterm-cfg"
                && *event.metadata().level() == tracing::Level::WARN
            {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }
    }
    with_scoped_tab_icons(|| {
        let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
        app.__test_seed_tab("one");
        app.__test_seed_child_window(&["two", "three"]);
        let count = Arc::new(AtomicUsize::new(0));
        let mut config = Config::default();
        config.tab_icons.insert("CLAUDE.EXE".into(), "\u{ec82}".into());
        config.tab_icons.insert("claude".into(), 42_i64.into());
        config.tab_icons.insert("bad".into(), "#".into());
        sonicterm_logging::test_capture::with_default(
            Registry::default().with(Warnings(Arc::clone(&count))),
            || {
                app.apply_new_config(config);
            },
        );
        assert_eq!(count.load(Ordering::SeqCst), 3);
    });
}
