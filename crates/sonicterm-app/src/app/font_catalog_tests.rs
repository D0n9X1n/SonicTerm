use std::cell::RefCell;
use std::fmt::Debug;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use sonicterm_cfg::config::Config;
use sonicterm_cfg::keymap::{Action, Keymap};
use sonicterm_cfg::theme::Theme;
use tracing::field::Field;
use winit::keyboard::{Key, NamedKey};

use super::*;

/// Give each app its own missing config path, kept private for the test's lifetime.
fn app_with_family(family: &str) -> (App, tempfile::TempDir) {
    let mut config = Config::default();
    config.font.family = family.into();
    let mut app = App::new(Theme::default(), config, Keymap::default());
    let scratch = tempfile::tempdir().unwrap();
    app.configs.runtime_config_path = Some(scratch.path().join("sonicterm.toml"));
    (app, scratch)
}

const DEFAULT: &str = sonicterm_gpu::DEFAULT_MONOSPACE_FAMILIES[0];
const FALLBACK: &str = "Resolved Test Mono";

// A scoped None path means there is no config directory, not permission to consult the host.
struct StartupProbe {
    resolved: Option<&'static str>,
    default_path: Option<PathBuf>,
    lookups: usize,
    reads: Vec<PathBuf>,
    events: Vec<(tracing::Level, Option<String>)>,
}

thread_local! {
    static STARTUP: RefCell<Option<StartupProbe>> = const { RefCell::new(None) };
}

struct RestoreStartup(Option<StartupProbe>);

// Lifecycle: restore the enclosing probe even if an assertion unwinds on a reused test thread.
impl Drop for RestoreStartup {
    fn drop(&mut self) {
        STARTUP.set(self.0.take());
    }
}

pub(super) fn headless_family() -> Option<String> {
    STARTUP.with_borrow(|probe| probe.as_ref()?.resolved.map(str::to_owned))
}

pub(super) fn default_path() -> Option<PathBuf> {
    STARTUP.with_borrow_mut(|probe| {
        let probe = probe.as_mut().expect("startup tests must supply an isolated config path");
        probe.lookups += 1;
        probe.default_path.clone()
    })
}

pub(super) fn record_read(path: &Path) {
    STARTUP.with_borrow_mut(|probe| {
        if let Some(probe) = probe {
            probe.reads.push(path.to_owned());
        }
    });
}

// Capture the actual message, level and family, not the setter's separate info event.
struct StartupLog;

impl tracing_subscriber::Layer<tracing_subscriber::Registry> for StartupLog {
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _: tracing_subscriber::layer::Context<'_, tracing_subscriber::Registry>,
    ) {
        let mut message = String::new();
        let mut family = None;
        event.record(&mut |field: &Field, value: &dyn Debug| match field.name() {
            "message" => message = format!("{value:?}"),
            "family" => family = Some(format!("{value:?}")),
            _ => {}
        });
        if message == "font family resolved" {
            STARTUP.with_borrow_mut(|probe| {
                probe.as_mut().unwrap().events.push((*event.metadata().level(), family));
            });
        }
    }
}

fn startup_app() -> App {
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    assert!(app.configs.runtime_config_path.is_none());
    app.__test_synthetic_main();
    app
}

// The headless window records the real setter. Check both in-memory families and the exact
// file selected for every invocation, including rejected reads and repeat calls on one App.
fn check_startup(
    app: &mut App,
    resolved: Option<&'static str>,
    default_path: Option<&Path>,
    lookups: usize,
    read: Option<&Path>,
    adopt: bool,
    stale_generation: Option<u64>,
) {
    use tracing_subscriber::layer::SubscriberExt;
    let generation = app.fonts.font_family_generation;
    let live = app.config.font.family.clone();
    let configured = app.fonts.configured_font_family.clone();
    let deliveries = app.fonts.live_font_log.len();
    let _restore = RestoreStartup(STARTUP.replace(Some(StartupProbe {
        resolved,
        default_path: default_path.map(Path::to_owned),
        lookups: 0,
        reads: Vec::new(),
        events: Vec::new(),
    })));
    let subscriber = tracing_subscriber::Registry::default().with(StartupLog);
    sonicterm_logging::test_capture::with_default(subscriber, || match stale_generation {
        Some(stale) => app.adopt_resolved_family_from(DEFAULT, Some(FALLBACK.into()), stale),
        None => app.adopt_resolved_font_family(),
    });
    let probe = STARTUP.take().unwrap();
    assert_eq!((probe.lookups, probe.reads.len()), (lookups, usize::from(read.is_some())));
    assert_eq!(probe.reads.first().map(PathBuf::as_path), read);
    assert_eq!(app.config.font.family, if adopt { FALLBACK } else { &live });
    assert_eq!(app.fonts.configured_font_family, if adopt { FALLBACK } else { &configured });
    assert_eq!(app.fonts.font_family_generation, generation + u64::from(adopt));
    let requests = &app.fonts.live_font_log[deliveries..];
    assert_eq!(requests.len(), usize::from(adopt));
    if adopt {
        assert_eq!(requests[0].1, app.live_font_request());
    }
    assert_eq!(probe.events, [(tracing::Level::INFO, Some(app.config.font.family.clone()))]);
}

/// Missing, equal or superseded resolutions must not resolve a path or read an override.
#[test]
fn startup_family_ineligible_skips_lookup_and_read() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sonicterm.toml");
    for (resolved, live, configured) in [
        (None, DEFAULT, DEFAULT),
        (Some(DEFAULT), DEFAULT, DEFAULT),
        (Some(FALLBACK), "Live", DEFAULT),
        (Some(FALLBACK), DEFAULT, "Configured"),
        (Some(FALLBACK), "Other", "Other"),
    ] {
        let mut app = startup_app();
        app.config.font.family = live.into();
        app.fonts.configured_font_family = configured.into();
        check_startup(&mut app, resolved, Some(&path), 0, None, false, None);
        app.configs.runtime_config_path = Some(path.clone());
        check_startup(&mut app, resolved, Some(&path), 0, None, false, None);
    }
    assert!(!path.exists());
}

/// A reload can advance the generation even when both family strings still equal the default.
#[test]
fn startup_family_stale_generation_skips_lookup_and_read() {
    let mut app = startup_app();
    let stale = app.fonts.font_family_generation;
    app.fonts.font_family_generation += 1;
    check_startup(&mut app, None, None, 0, None, false, Some(stale));

    // An unnamed file would permit adoption if the stale generation did not veto both paths.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sonicterm.toml");
    let unnamed = "[font]\nsize = 14.0\n";
    std::fs::write(&path, unnamed).unwrap();
    for runtime in [None, Some(path.clone())] {
        app.configs.runtime_config_path = runtime;
        check_startup(&mut app, None, Some(&path), 0, None, false, Some(stale));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), unnamed);
    }
}

/// An explicit default blocks adoption, but a later eligible call must reread the edited file.
#[test]
fn startup_family_rechecks_default_file_in_memory_only() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sonicterm.toml");
    let mut app = startup_app();
    let explicit = format!("[font]\nfamily = \"{DEFAULT}\"\n");
    for (text, adopt) in [(explicit.as_str(), false), ("[font]\nsize = 14.0\n", true)] {
        std::fs::write(&path, text).unwrap();
        check_startup(&mut app, Some(FALLBACK), Some(&path), 1, Some(&path), adopt, None);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    }
}

/// A runtime override bypasses default lookup even when the default file names a family.
#[test]
fn startup_family_override_beats_conflicting_default() {
    let dir = tempfile::tempdir().unwrap();
    let default = dir.path().join("sonicterm.toml");
    let custom = dir.path().join("custom.toml");
    let explicit = "[font]\nfamily = 'Explicit'\n";
    let unnamed = "[font]\nsize = 13.0\n";
    std::fs::write(&default, explicit).unwrap();
    std::fs::write(&custom, unnamed).unwrap();
    let mut app = startup_app();
    app.configs.runtime_config_path = Some(custom.clone());
    check_startup(&mut app, Some(FALLBACK), Some(&default), 0, Some(&custom), true, None);
    assert_eq!(std::fs::read_to_string(default).unwrap(), explicit);
    assert_eq!(std::fs::read_to_string(custom).unwrap(), unnamed);
}

/// Missing paths permit the fallback; malformed input and read errors protect the loaded family.
#[test]
fn startup_family_distinguishes_missing_from_unreadable_config() {
    let dir = tempfile::tempdir().unwrap();
    let missing = dir.path().join("missing.toml");
    let malformed = dir.path().join("invalid.toml");
    std::fs::write(&malformed, "[font").unwrap();
    for (path, adopt) in [
        (None, true),
        (Some(missing.as_path()), true),
        (Some(malformed.as_path()), false),
        (Some(dir.path()), false),
    ] {
        check_startup(&mut startup_app(), Some(FALLBACK), path, 1, path, adopt, None);
    }
    assert!(!missing.exists());
    assert_eq!(std::fs::read_to_string(malformed).unwrap(), "[font");
}

/// The worker never holds its caller: `spawn` returns while enumeration is still blocked, and the
/// report arrives only once enumeration finishes.
#[test]
fn enumeration_runs_after_spawn_returns() {
    let (release, gate) = mpsc::channel::<()>();
    let (report_tx, report_rx) = mpsc::channel();
    spawn(
        move || {
            gate.recv_timeout(Duration::from_secs(10)).ok();
            Ok(vec!["Menlo".to_string()])
        },
        move |report| report_tx.send(report).unwrap(),
    );
    assert!(report_rx.try_recv().is_err(), "no report before enumeration finishes");
    release.send(()).unwrap();
    let report = report_rx.recv_timeout(Duration::from_secs(10)).expect("the worker reports");
    assert_eq!(report, FontCatalogReport { families: vec!["Menlo".into()] });
}

/// Only a config file that names `[font] family` counts as configured: no file, or one that sets
/// other font keys, leaves the family to the platform default.
#[test]
fn only_a_named_family_counts_as_configured() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sonicterm.toml");
    assert!(!config_sets_family(&path), "a missing file names no family");
    std::fs::write(&path, "[font]\nsize = 14.0\n").unwrap();
    assert!(!config_sets_family(&path));
    std::fs::write(&path, "[font]\nfamily = \"Monaco\"\n").unwrap();
    assert!(config_sets_family(&path));
    dir.close().unwrap();
}

/// Enumerations the counting enumerator ran; only one test injects it.
static ENUMERATIONS: AtomicUsize = AtomicUsize::new(0);

/// Counts each call and lists one family.
fn counting_enumerator() -> anyhow::Result<Vec<String>> {
    ENUMERATIONS.fetch_add(1, Ordering::SeqCst);
    Ok(vec!["Menlo".to_string()])
}

/// Startup enumerates nothing. The first picker open starts one enumeration, and later opens reuse
/// the loading catalog instead of starting another.
#[test]
fn enumeration_waits_for_the_picker_and_runs_once() {
    let (mut app, _scratch) = app_with_family("Menlo");
    app.fonts.font_enumerator = counting_enumerator;
    let child = app.__test_seed_child_window(&["work"]);
    app.adopt_resolved_font_family();
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(ENUMERATIONS.load(Ordering::SeqCst), 0, "startup enumerates nothing");
    assert_eq!(app.fonts.font_catalog, FontCatalog::Idle);
    for _ in 0..3 {
        assert!(app.run_action_for_window(&Action::ChooseFontFamily, child));
        app.command_palette_handle_logical_key(&Key::Named(NamedKey::Escape));
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    while ENUMERATIONS.load(Ordering::SeqCst) == 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(ENUMERATIONS.load(Ordering::SeqCst), 1, "one enumeration across three opens");
    assert_eq!(app.fonts.font_catalog, FontCatalog::Loading);
}

/// A config that names no family, on a host without the platform default, adopts the face that
/// stood in for it as the live family and baseline, in memory only: no config file is written.
#[test]
fn an_unconfigured_start_adopts_the_resolved_face_in_memory() {
    let (mut app, _scratch) = app_with_family("Cascadia Mono");
    let generation = app.fonts.font_family_generation;
    app.adopt_resolved_family_from("Cascadia Mono", Some("Consolas".into()), generation);
    assert_eq!(app.config.font.family, "Consolas");
    assert_eq!(app.fonts.configured_font_family, "Consolas");
    assert!(!app.configs.runtime_config_path.as_ref().unwrap().exists(), "adoption writes no file");
}

/// The resolved face never replaces a family the config names, a non-default family, a family the
/// session already changed, or a family a reload set after the reading was taken.
#[test]
fn an_explicit_changed_or_newer_family_is_kept() {
    let resolved = || Some("Consolas".to_string());
    let (mut configured, scratch) = app_with_family("Cascadia Mono");
    // Naming the default explicitly must veto the fallback just like any other named family.
    std::fs::write(scratch.path().join("sonicterm.toml"), "[font]\nfamily = 'Cascadia Mono'\n")
        .unwrap();
    let generation = configured.fonts.font_family_generation;
    configured.adopt_resolved_family_from("Cascadia Mono", resolved(), generation);
    assert_eq!(configured.config.font.family, "Cascadia Mono");

    let (mut other, _other_dir) = app_with_family("Monaco");
    let generation = other.fonts.font_family_generation;
    other.adopt_resolved_family_from("Cascadia Mono", resolved(), generation);
    assert_eq!(other.config.font.family, "Monaco");

    let (mut changed, _changed_dir) = app_with_family("Cascadia Mono");
    changed.config.font.family = "Monaco".into();
    let generation = changed.fonts.font_family_generation;
    changed.adopt_resolved_family_from("Cascadia Mono", resolved(), generation);
    assert_eq!(changed.config.font.family, "Monaco");

    let (mut reloaded, _reload_dir) = app_with_family("Cascadia Mono");
    let before = reloaded.fonts.font_family_generation;
    let mut config = Config::default();
    config.font.family = "Cascadia Mono".into();
    reloaded.apply_new_config(config);
    reloaded.adopt_resolved_family_from("Cascadia Mono", resolved(), before);
    assert_eq!(reloaded.config.font.family, "Cascadia Mono");
}

/// How long the gated enumerator waits to be released, so a failing test cannot hang on it.
const GATE_TIMEOUT: Duration = Duration::from_secs(5);

/// The gated enumerator's gate: it signals the first sender once enumeration has started, then
/// waits on the receiver. Only the shutdown test installs it.
static GATE: Mutex<Option<(mpsc::Sender<()>, mpsc::Receiver<()>)>> = Mutex::new(None);

/// An enumerator held inside enumeration until the test releases its gate, or `GATE_TIMEOUT` ends.
fn gated_enumerator() -> anyhow::Result<Vec<String>> {
    let gate = GATE.lock().unwrap_or_else(PoisonError::into_inner).take();
    if let Some((entered, release)) = gate {
        let _ = entered.send(());
        // A timeout means the test failed before releasing the gate; enumeration ends anyway.
        let _ = release.recv_timeout(GATE_TIMEOUT);
    }
    Ok(vec!["Menlo".to_owned(), "Monaco".to_owned()])
}

/// Releases the gate when dropped, so the worker ends on every path out of the test.
struct Release(mpsc::Sender<()>);

// Lifecycle: dropping the guard releases a waiting worker and clears a gate no worker took.
impl Drop for Release {
    fn drop(&mut self) {
        let _ = self.0.send(());
        GATE.lock().unwrap_or_else(PoisonError::into_inner).take();
    }
}

/// Shutdown never waits on enumeration: with the worker held inside it, `finish_session` returns
/// while the worker still runs. The worker ends once released, and its report, delivered after
/// shutdown, changes nothing.
#[test]
fn a_report_after_finish_session_changes_nothing() {
    let (entered_tx, entered) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    *GATE.lock().unwrap_or_else(PoisonError::into_inner) = Some((entered_tx, release_rx));
    let release = Release(release_tx);
    let (mut app, _scratch) = app_with_family("Menlo");
    app.fonts.font_enumerator = gated_enumerator;
    let child = app.__test_seed_child_window(&["work"]);
    assert!(app.run_action_for_window(&Action::ChooseFontFamily, child));
    entered.recv_timeout(GATE_TIMEOUT).expect("the worker entered enumeration");
    app.command_palette_handle_logical_key(&Key::Named(NamedKey::Escape));
    app.finish_session();
    let worker = app.services.font_catalog_worker.take().expect("the picker started a worker");
    assert!(!worker.is_finished(), "finish_session waited for the held enumeration");
    drop(release);
    let deadline = Instant::now() + GATE_TIMEOUT;
    while !worker.is_finished() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(worker.is_finished(), "the released worker ends");
    worker.join().expect("the worker ends without panicking");
    // A unit test runs no event loop, so the report is delivered here, as the event loop would.
    app.adopt_font_catalog(vec!["Menlo".into(), "Monaco".into()]);
    assert_eq!(app.fonts.font_catalog, FontCatalog::Loading);
    assert_eq!(app.config.font.family, "Menlo");
}
