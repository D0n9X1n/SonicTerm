use super::{
    warm_window_pool_may_spawn, warm_window_pool_should_spawn, warm_window_pool_target,
    PressureLevel, PressureMailbox, WarmPressure, WARM_WINDOW_POOL_MAX,
};
use crate::app::redraw::redraw_dispatch_tests::{at_ms, fake_now, set_fake_now, test_base};
use crate::app::{runtime_smoke::RuntimeSmokeState, source_scan_support::code_views, App};
use sonicterm_cfg::{config::Config, keymap::Keymap, theme::Theme};
use sonicterm_gpu::recovery::RecoveryPhase;
use std::sync::Arc;
use std::time::Instant;

// Dispatch memory-pressure flags, including the OR masks a coalesced callback can deliver.
const NORMAL: usize = 0x01;
const WARNING: usize = 0x02;
const CRITICAL: usize = 0x04;

/// One pending wake covers a burst. The strongest action survives a normal tail, but the last
/// distinct callback decides the ongoing pressure; zero is neither a wake nor an all-clear.
#[test]
fn pressure_mailbox_keeps_one_peak_and_last_level_per_drain() {
    use PressureLevel::{Critical, Normal, Warning};
    let mailbox = PressureMailbox::default();
    assert!(!mailbox.publish(0));
    assert_eq!(mailbox.take(), None);
    for (events, expected) in [
        (&[NORMAL][..], (Normal, Normal)),
        (&[WARNING | NORMAL], (Warning, Normal)),
        (&[CRITICAL | NORMAL], (Critical, Normal)),
        (&[CRITICAL | WARNING | NORMAL], (Critical, Normal)),
        (&[CRITICAL, WARNING], (Critical, Warning)),
        (&[WARNING, CRITICAL], (Critical, Critical)),
        (&[CRITICAL, NORMAL, WARNING, 0], (Critical, Warning)),
        (&[WARNING | NORMAL, CRITICAL, 0], (Critical, Critical)),
        (&[WARNING, CRITICAL, NORMAL], (Critical, Normal)),
    ] {
        for (index, &mask) in events.iter().enumerate() {
            assert_eq!(mailbox.publish(mask), index == 0, "{events:?}, callback {index}");
        }
        assert_eq!(mailbox.take(), Some(expected), "{events:?}");
        assert_eq!(mailbox.take(), None, "no queued tail for {events:?}");
    }
    assert!(mailbox.publish(CRITICAL));
    for _ in 0..4096 {
        assert!(!mailbox.publish(WARNING));
        assert!(!mailbox.publish(NORMAL));
    }
    assert_eq!(mailbox.take(), Some((Critical, Normal)));
    assert_eq!(mailbox.take(), None);
}

/// Use real covered owners and a shared return slot, not a fake GPU. Count only
/// actual releases; pressure must not consume a lent slot or change any grid.
#[test]
fn native_pressure_reclaims_one_covered_owner_and_two_on_critical_without_thrashing() {
    let base = test_base();
    for (mask, count) in [(WARNING, 1), (CRITICAL, 2)] {
        let mut app = App::new(Theme::default(), Config::default(), Keymap::default())
            .with_capture_staging_pool(sonicterm_vt::vt::CaptureStagingPool::new())
            .with_inline_media_pool(crate::app::media::InlineMediaPool::new());
        app.__test_set_dispatch_clock(fake_now);
        set_fake_now(base);
        let foreground = app.__test_seed_tab("foreground");
        let main = app.registry.main_window_id.unwrap();
        let children =
            ["lent", "one", "two", "three"].map(|title| app.__test_seed_child_window(&[title]));
        app.__test_set_frontmost_window(Some(main));
        for (&id, window) in app.registry.windows.iter_mut() {
            window.redraw.entry_home.get_or_init(Default::default);
            if id != main {
                window.redraw.observe_native_occlusion(true, base);
            }
            window.panes.values().next().unwrap().parser.lock().grid_mut().scroll_up(2);
        }
        let lent = app.registry.windows[&children[0]].redraw.entry_home.get().unwrap().clone();
        let released = |app: &App| {
            children
                .iter()
                .filter(|id| app.registry.windows[*id].redraw.entry_home.get().is_none())
                .count()
        };
        let mailbox = Arc::clone(&app.services.warm_pressure.mailbox);
        assert!(app.warm_pressure_admission(1, true, RecoveryPhase::Active));
        assert!(mailbox.publish(mask));
        assert!(!app.warm_pressure_admission(1, false, RecoveryPhase::Active));
        assert_eq!(released(&app), 0);
        assert!(!app.warm_pressure_admission(1, true, RecoveryPhase::Active));
        assert_eq!(released(&app), count);
        for elapsed in [1, 100, 29_999] {
            set_fake_now(at_ms(base, elapsed));
            assert!(mailbox.publish(mask | NORMAL));
            assert!(!app.warm_pressure_admission(1, true, RecoveryPhase::Active));
            assert_eq!(released(&app), count);
        }
        assert!(std::rc::Rc::ptr_eq(
            &lent,
            app.registry.windows[&children[0]].redraw.entry_home.get().unwrap()
        ));
        assert!(app.registry.windows[&main].redraw.entry_home.get().is_some());
        assert!(app.registry.windows[&main].panes.contains_key(&foreground));
        for window in app.registry.windows.values() {
            let parser = window.panes.values().next().unwrap().parser.lock();
            assert_eq!(parser.grid().scrollback_len(), 2);
            assert_eq!(parser.grid().budget_trimmed_rows(), 0);
        }
        set_fake_now(at_ms(base, 59_998));
        assert!(!app.warm_pressure_admission(1, true, RecoveryPhase::Active));
        set_fake_now(at_ms(base, 59_999));
        assert!(app.warm_pressure_admission(1, true, RecoveryPhase::Active));
    }
}

/// A critical escalation may spend only the unused part of the same two-owner limit.
#[test]
fn native_pressure_escalation_does_not_repeat_the_warning_pass() {
    let base = test_base();
    set_fake_now(base);
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.__test_set_dispatch_clock(fake_now);
    app.__test_seed_tab("front");
    let ids = ["first", "second", "third"].map(|title| app.__test_seed_child_window(&[title]));
    app.__test_set_frontmost_window(app.registry.main_window_id);
    for id in ids {
        let window = app.registry.windows.get_mut(&id).unwrap();
        window.redraw.observe_native_occlusion(true, base);
        window.redraw.attempt_sync_resets.reserve_exact(8);
    }
    assert!(app.warm_pressure_admission(1, true, RecoveryPhase::Active));
    for (level, expected) in [(WARNING, 1), (CRITICAL, 2), (WARNING, 2), (CRITICAL, 2)] {
        assert!(app.services.warm_pressure.mailbox.publish(level));
        assert!(!app.warm_pressure_admission(1, true, RecoveryPhase::Active));
        let released = ids
            .iter()
            .filter(|id| app.registry.windows[*id].redraw.attempt_sync_resets.capacity() == 0)
            .count();
        assert_eq!(released, expected);
    }
}

/// The real service mutates only the supplied unused-spare list. Integers stand for stable window
/// identities so no renderer, event loop, PTY reaper or native window is needed to observe a drop.
fn ordinary_turn(service: &mut WarmPressure, spares: &mut Vec<u64>, now: Instant) -> bool {
    service.maintain(spares, 3, true, RecoveryPhase::Active, false, now)
}

/// Warning preserves a usable spare and critical releases only unused ones. Normal starts one
/// lazy cooldown, even if both signals arrive together or more normal notifications follow.
#[test]
fn pressure_mixed_masks_apply_the_peak_before_the_normal_cooldown() {
    let base = test_base();
    for (mask, retained) in [(WARNING | NORMAL, &[11, 22][..]), (CRITICAL | NORMAL, &[][..])] {
        let mut service = WarmPressure::default();
        let mut spares = vec![11, 22];
        assert!(ordinary_turn(&mut service, &mut spares, base));
        assert!(service.mailbox.publish(NORMAL));
        assert!(ordinary_turn(&mut service, &mut spares, base), "already normal");
        assert!(service.mailbox.publish(mask));
        assert!(!ordinary_turn(&mut service, &mut spares, base));
        assert_eq!(spares.as_slice(), retained);
        assert!(service.mailbox.publish(NORMAL));
        assert!(!ordinary_turn(&mut service, &mut spares, at_ms(base, 29_999)));
        assert!(ordinary_turn(&mut service, &mut spares, at_ms(base, 30_000)));
        assert_eq!(spares.as_slice(), retained, "expiry permits refill, it does not spawn");
    }
}

/// A warning during cooldown is a new elevation, even when normal is already in the same
/// callback or drain. Only a fresh normal can start the replacement thirty-second interval.
#[test]
fn pressure_warning_during_cooldown_invalidates_the_original_expiry() {
    let base = test_base();
    for (events, separate_normal) in [
        (&[WARNING | NORMAL][..], false),
        (&[WARNING, NORMAL], false),
        (&[WARNING], true),
        (&[WARNING], false),
    ] {
        let mut service = WarmPressure::default();
        let mut spares = vec![11];
        assert!(ordinary_turn(&mut service, &mut spares, base));
        assert!(service.mailbox.publish(WARNING | NORMAL));
        assert!(!ordinary_turn(&mut service, &mut spares, base));
        for (index, &mask) in events.iter().enumerate() {
            assert_eq!(service.mailbox.publish(mask), index == 0);
        }
        assert!(!ordinary_turn(&mut service, &mut spares, at_ms(base, 20_000)));
        if separate_normal {
            assert!(service.mailbox.publish(NORMAL));
            assert!(!ordinary_turn(&mut service, &mut spares, at_ms(base, 25_000)));
        }
        assert!(!ordinary_turn(&mut service, &mut spares, at_ms(base, 30_000)), "{events:?}");
        let normal_at = if separate_normal {
            25_000
        } else if events == [WARNING] {
            assert!(!ordinary_turn(&mut service, &mut spares, at_ms(base, 50_000)));
            assert!(service.mailbox.publish(NORMAL));
            assert!(!ordinary_turn(&mut service, &mut spares, at_ms(base, 51_000)));
            51_000
        } else {
            20_000
        };
        assert!(!ordinary_turn(&mut service, &mut spares, at_ms(base, normal_at + 29_999)));
        assert!(ordinary_turn(&mut service, &mut spares, at_ms(base, normal_at + 30_000)));
        assert_eq!(spares, [11]);
    }
}

/// A fresh elevation cancels a pending return to normal. A later warning ends critical disposal
/// without enabling admission, and another critical during cooldown restarts the whole sequence.
#[test]
fn pressure_oscillation_rearms_only_on_a_new_normal_transition() {
    let base = test_base();
    let mut service = WarmPressure::default();
    let mut spares = vec![11, 22];
    assert!(ordinary_turn(&mut service, &mut spares, base));
    assert!(service.mailbox.publish(WARNING));
    assert!(!ordinary_turn(&mut service, &mut spares, base));
    assert_eq!(spares, [11, 22]);
    assert!(service.maintain(&mut spares, 3, true, RecoveryPhase::Active, true, base));
    assert!(!service.mailbox.publish(0));
    assert!(!ordinary_turn(&mut service, &mut spares, at_ms(base, 60_000)));
    assert!(service.mailbox.publish(CRITICAL | NORMAL));
    assert!(!service.mailbox.publish(WARNING));
    assert!(!ordinary_turn(&mut service, &mut spares, at_ms(base, 61_000)));
    assert!(spares.is_empty(), "the earlier critical was not lost");
    spares.push(33); // A failed promotion returned this spare while the last level was warning.
    assert!(!ordinary_turn(&mut service, &mut spares, at_ms(base, 95_000)));
    assert_eq!(spares, [33]);
    assert!(service.mailbox.publish(NORMAL));
    assert!(!ordinary_turn(&mut service, &mut spares, at_ms(base, 96_000)));
    assert!(service.mailbox.publish(CRITICAL));
    assert!(!ordinary_turn(&mut service, &mut spares, at_ms(base, 125_999)));
    assert!(spares.is_empty());
    spares.push(44);
    assert!(!ordinary_turn(&mut service, &mut spares, at_ms(base, 160_000)));
    assert!(spares.is_empty(), "critical still applies to a returned spare");
    assert!(service.mailbox.publish(NORMAL));
    assert!(!ordinary_turn(&mut service, &mut spares, at_ms(base, 161_000)));
    assert!(!ordinary_turn(&mut service, &mut spares, at_ms(base, 190_999)));
    assert!(ordinary_turn(&mut service, &mut spares, at_ms(base, 191_000)));
}

/// The first maintenance and smoke retain ordinary pool policy. Stopped or recovering renderers
/// cannot lose a recovery participant. No protected turn consumes the pending pressure batch.
#[test]
fn pressure_waits_for_an_ordinary_active_device_turn() {
    let base = test_base();
    let mut service = WarmPressure::default();
    let mut spares = vec![11, 22];
    assert!(service.mailbox.publish(CRITICAL | NORMAL));
    assert!(ordinary_turn(&mut service, &mut spares, base), "startup can still prewarm");
    assert_eq!(spares, [11, 22]);
    assert!(service.maintain(&mut spares, 3, true, RecoveryPhase::Active, true, base));
    assert_eq!(spares, [11, 22], "smoke topology stays intact");
    assert!(!service.mailbox.publish(NORMAL), "startup and smoke deferred the same wake");
    for (device, phase) in [
        (false, RecoveryPhase::Active),
        (true, RecoveryPhase::Scheduled { due: base, attempt: 1 }),
        (true, RecoveryPhase::Requesting { ticket: 1, attempt: 1, deadline: base }),
        (true, RecoveryPhase::Rebinding { attempt: 1, candidate: 2 }),
        (true, RecoveryPhase::Exhausted),
    ] {
        let allow = service.maintain(&mut spares, 3, device, phase, false, base);
        assert!(!allow || !warm_window_pool_may_spawn(device, spares.len(), 3, false));
        assert_eq!(spares, [11, 22], "{phase:?}, device={device}");
        assert!(!service.mailbox.publish(NORMAL), "the first wake is still pending");
    }
    assert!(!ordinary_turn(&mut service, &mut spares, at_ms(base, 60_000)));
    assert!(spares.is_empty());
    assert!(!ordinary_turn(&mut service, &mut spares, at_ms(base, 89_999)));
    assert!(ordinary_turn(&mut service, &mut spares, at_ms(base, 90_000)));
}

/// Pressure limits refill, never the configured shrink. Smoke cleanup also uses a zero target.
#[test]
fn pressure_respects_opt_out_software_truncation_and_the_device_gate() {
    let base = test_base();
    let mut service = WarmPressure::default();
    let mut spares = vec![11, 22];
    let software = warm_window_pool_target(5, true);
    service.maintain(&mut spares, software, true, RecoveryPhase::Active, false, base);
    assert_eq!(spares, [11], "startup still enforces the software cap");
    spares.push(22);
    assert!(service.mailbox.publish(WARNING));
    service.maintain(&mut spares, software, true, RecoveryPhase::Active, false, base);
    assert_eq!(spares, [11]);
    for smoke in [false, true] {
        let target = warm_window_pool_target(0, false);
        service.maintain(&mut spares, target, true, RecoveryPhase::Active, smoke, base);
        assert!(spares.is_empty());
        assert!(!warm_window_pool_may_spawn(true, spares.len(), 0, false));
        spares.push(22);
    }
    assert!(!warm_window_pool_may_spawn(false, 0, 3, false));
}

/// An existing monitor still reports while the pool is disabled. Warning has no expiry;
/// cooldown starts when maintenance drains normal, not when the pool is enabled again.
#[test]
fn pressure_disabled_pool_drains_warning_and_starts_cooldown_before_reenable() {
    let base = test_base();
    let mut service = WarmPressure::default();
    let mailbox = Arc::clone(&service.mailbox);
    let mut spares = vec![11];
    assert!(ordinary_turn(&mut service, &mut spares, base));
    service.maintain(&mut spares, 0, true, RecoveryPhase::Active, false, base);
    assert!(spares.is_empty());
    assert!(mailbox.publish(WARNING));
    service.maintain(&mut spares, 0, true, RecoveryPhase::Active, false, at_ms(base, 1_000));
    assert_eq!(mailbox.take(), None, "disabled maintenance drained the warning");
    assert!(!ordinary_turn(&mut service, &mut spares, at_ms(base, 60_000)));

    service.maintain(&mut spares, 0, true, RecoveryPhase::Active, false, at_ms(base, 61_000));
    assert!(mailbox.publish(NORMAL));
    let drained = at_ms(base, 65_000);
    service.maintain(&mut spares, 0, true, RecoveryPhase::Active, false, drained);
    assert_eq!(mailbox.take(), None, "disabled maintenance drained normal");
    assert!(!ordinary_turn(&mut service, &mut spares, at_ms(drained, 29_999)));
    assert!(ordinary_turn(&mut service, &mut spares, at_ms(drained, 30_000)));
}

/// The App owns the service even without a proxy. Pressure is consumed on the dispatch clock
/// only after startup, smoke and recovery; finishing the session closes the same mailbox.
#[test]
fn pressure_app_owns_defers_and_finishes_the_headless_service() {
    let base = test_base();
    set_fake_now(base);
    let mut app = App::new(Theme::default(), Config::default(), Keymap::default());
    app.clipboard = None;
    app.__test_set_dispatch_clock(fake_now);
    assert!(app.event_loop_proxy.is_none());
    assert!(!app.services.warm_pressure.is_registered());
    let mailbox = Arc::clone(&app.services.warm_pressure.mailbox);
    assert!(mailbox.publish(CRITICAL | NORMAL));
    assert!(app.warm_pressure_admission(1, true, RecoveryPhase::Active));
    app.register_warm_pressure();
    assert!(!app.services.warm_pressure.is_registered(), "no native source without a proxy");
    app.services.runtime_smoke = Some(RuntimeSmokeState::new(17));
    set_fake_now(at_ms(base, 40_000));
    assert!(app.warm_pressure_admission(1, true, RecoveryPhase::Active));
    assert!(!mailbox.publish(NORMAL), "smoke preserved the pending batch");
    app.services.runtime_smoke = None;
    assert!(!app.warm_pressure_admission(
        1,
        true,
        RecoveryPhase::Rebinding { attempt: 1, candidate: 2 }
    ));
    assert!(!mailbox.publish(NORMAL), "recovery preserved the pending batch");
    set_fake_now(at_ms(base, 80_000));
    assert!(!app.warm_pressure_admission(1, true, RecoveryPhase::Active));
    assert_eq!(mailbox.take(), None, "the first eligible turn consumed the batch");
    set_fake_now(at_ms(base, 109_999));
    assert!(!app.warm_pressure_admission(1, true, RecoveryPhase::Active));
    set_fake_now(at_ms(base, 110_000));
    assert!(app.warm_pressure_admission(1, true, RecoveryPhase::Active));
    assert!(mailbox.publish(WARNING));
    assert!(app.finish_session());
    assert_eq!(mailbox.take(), None);
    assert!(!mailbox.publish(CRITICAL));
    assert!(app.finish_session());
    assert!(!app.services.warm_pressure.is_registered());
}

/// Only a native loop can construct the real renderer. Check its maintenance call sites, not the
/// reduction logic: read recovery, gate the existing spawn, then arm monitoring after startup work.
#[test]
fn pressure_native_maintenance_uses_the_app_service_before_registering() {
    let source = include_str!("tear_out_warm.rs").replace("\r\n", "\n");
    for text in [source.clone(), source.replace('\n', "\r\n")] {
        let (_, bare) = code_views(&text);
        let body = bare.split_once("fn warm_window_pool_maintain(").unwrap().1;
        let body = body.split_once("\n    }\n").unwrap().0;
        let code: String = body.split_whitespace().collect();
        let recovery = code.find("self.gpu_recovery_snapshot()").expect("actual GPU phase");
        let admission = code.find("ifself.warm_pressure_admission(").expect("App admission gate");
        let spawn = code.find("self.create_warm_window(").expect("normal warm creation");
        let register = code.find("self.register_warm_pressure()").expect("post-startup source");
        assert!(recovery < admission && admission < spawn && spawn < register);
        let gate = &code[admission..spawn];
        assert!(gate.contains("&&") && gate.contains("warm_window_pool_may_spawn("));
        // A zero target still runs maintenance to shrink the pool, but must not spend the
        // registration attempt. Check the current target every pass, even when no spare spawned.
        assert_eq!(code.matches("self.register_warm_pressure()").count(), 1);
        assert!(
            code[spawn..].contains("}}iftarget>0{self.register_warm_pressure();}"),
            "only an enabled pool may arm the pressure wake, independently of spawn success"
        );
    }
}

/// A callback already holding the mailbox on another thread may deliver on either side of owner
/// teardown. Rendezvous channels order the two deliveries without sleeping or racing a timeout.
#[test]
fn pressure_callback_wakes_once_before_shutdown_and_never_after() {
    for explicit in [true, false] {
        let mut service = WarmPressure::default();
        let callback = Arc::clone(&service.mailbox);
        let (ready, published) = std::sync::mpsc::sync_channel(0);
        let (resume, closed) = std::sync::mpsc::sync_channel(0);
        let (notify, wakes) = std::sync::mpsc::sync_channel(1);
        std::thread::scope(move |scope| {
            let worker = scope.spawn(move || {
                let wake = || notify.try_send(()).expect("only one wake per pending batch");
                callback.deliver(0, &wake);
                callback.deliver(CRITICAL, &wake);
                callback.deliver(NORMAL, &wake);
                ready.send(()).unwrap();
                closed.recv().unwrap();
                callback.deliver(WARNING, &wake);
                assert_eq!(callback.take(), None);
            });
            published.recv().unwrap();
            assert_eq!(wakes.try_iter().count(), 1);
            if explicit {
                service.shutdown();
            } else {
                drop(service);
            }
            resume.send(()).unwrap();
            worker.join().unwrap();
            assert_eq!(wakes.try_iter().count(), 0);
        });
    }
}

/// A queued callback can outlive the owner. It owns only a thread-safe mailbox, never an App
/// borrow; cancellation discards pending pressure and makes both late publication and drain inert.
#[test]
fn pressure_teardown_closes_the_mailbox_before_a_late_callback() {
    fn callback_target<T: Send + Sync + 'static>(_: &Arc<T>) {}
    let mut service = WarmPressure::default();
    let late = Arc::clone(&service.mailbox);
    callback_target(&late);
    assert!(late.publish(CRITICAL));
    service.shutdown();
    service.shutdown();
    assert_eq!(late.take(), None);
    assert!(!late.publish(WARNING));
    drop(service);
    assert!(!late.publish(CRITICAL));
    assert_eq!(late.take(), None);
    let service = WarmPressure::default();
    let late = Arc::clone(&service.mailbox);
    drop(service);
    assert!(!late.publish(NORMAL), "owner drop also closes the callback target");
}

/// Register and cancel without requesting host pressure. Weak tokens observe callback ownership
/// without requiring a native event or waiting for asynchronous cancellation to finish.
#[cfg(target_os = "macos")]
#[test]
fn pressure_macos_registration_and_cancellation_are_owner_scoped() {
    let mut service = WarmPressure::default();
    let late = Arc::clone(&service.mailbox);
    // Disabled startup leaves registration available to a later config reload.
    let base = test_base();
    let mut spares = Vec::<u64>::new();
    service.maintain(&mut spares, 0, true, RecoveryPhase::Active, false, base);
    assert!(!service.attempted && !service.is_registered());
    assert!(ordinary_turn(&mut service, &mut spares, base));
    // A duplicate must neither replace the original source nor retain a second wake closure.
    let first = Arc::new(());
    let original = Arc::downgrade(&first);
    assert!(service.register(move || {
        let _ = &first;
    }));
    assert!(service.is_registered());
    // Once armed, disabling and re-enabling must not accumulate sources or wake closures.
    service.maintain(&mut spares, 0, true, RecoveryPhase::Active, false, base);
    ordinary_turn(&mut service, &mut spares, base);
    assert!(service.is_registered());
    let second = Arc::new(());
    let duplicate = Arc::downgrade(&second);
    assert!(!service.register(move || {
        let _ = &second;
    }));
    assert!(original.upgrade().is_some());
    assert!(duplicate.upgrade().is_none());
    assert!(Arc::ptr_eq(&late, &service.mailbox));
    service.shutdown();
    assert!(!service.is_registered());
    assert!(!late.publish(CRITICAL));
    assert_eq!(late.take(), None);
    assert!(!service.register(|| {}), "teardown is terminal");

    // Unwinding or dropping the service without explicit shutdown must also close a live source.
    let mut owner = WarmPressure::default();
    assert!(owner.register(|| {}));
    let callback = Arc::clone(&owner.mailbox);
    drop(owner);
    assert!(!callback.publish(WARNING));
    assert_eq!(callback.take(), None);
}

/// The native finalizer must release the captured wake after either shutdown path, even when
/// no pressure event arrives. The channel bounds the wait without inducing host pressure.
#[cfg(target_os = "macos")]
#[test]
fn pressure_macos_finalizer_releases_the_captured_wake() {
    use std::sync::mpsc::{sync_channel, SyncSender};

    struct Witness(SyncSender<()>);
    impl Drop for Witness {
        fn drop(&mut self) {
            // A timeout may already have dropped the receiver. Never panic in a native finalizer.
            let _ = self.0.try_send(());
        }
    }

    for explicit in [true, false] {
        let (sender, released) = sync_channel(1);
        let witness = Witness(sender);
        let mut service = WarmPressure::default();
        assert!(service.register(move || {
            let _ = &witness;
        }));
        assert!(released.try_recv().is_err());
        if explicit {
            service.shutdown();
        } else {
            drop(service);
        }
        released.recv_timeout(std::time::Duration::from_secs(5)).expect("native wake released");
    }
}

/// Exercise the real reactor and epoll rearm even when the kernel denies PSI writes.
/// Edge-triggered sockets model consumable pressure pulses without level-triggered replays.
#[cfg(target_os = "linux")]
#[test]
fn native_pressure_linux_reactor_forwards_both_levels_without_a_timer() {
    use std::io::{Read, Write};
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixStream;
    let pairs = [(); 2].map(|_| UnixStream::pair().unwrap());
    let [(mut read_warn, mut warn), (mut read_critical, mut critical)] = pairs;
    let triggers = [&read_warn, &read_critical]
        .map(|reader| std::fs::File::from(OwnedFd::from(reader.try_clone().unwrap())));
    let (wake, receiver) = std::sync::mpsc::channel();
    let source =
        super::native::PressureSource::watch(triggers, libc::EPOLLIN | libc::EPOLLET, move || {
            let _ = wake.send(());
        })
        .unwrap();
    let mailbox = PressureMailbox::default();
    for (reader, writer, level) in [
        (&mut read_warn, &mut warn, PressureLevel::Warning),
        (&mut read_critical, &mut critical, PressureLevel::Critical),
    ] {
        writer.write_all(&[1]).unwrap();
        receiver.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        source.drain(&mailbox).unwrap();
        assert_eq!(mailbox.take(), Some((level, PressureLevel::Normal)));
        reader.read_exact(&mut [0]).unwrap();
    }
}

/// Kernel policy may deny PSI writes. In either case registration is attempted once,
/// and shutdown must disarm the source without requiring a pressure event.
#[cfg(target_os = "linux")]
#[test]
fn native_pressure_linux_registration_is_optional_and_shutdown_is_terminal() {
    let mut service = WarmPressure::default();
    let registered = service.register(|| {});
    assert_eq!(service.is_registered(), registered);
    assert!(!service.register(|| {}));
    assert!(service.attempted);
    service.shutdown();
    assert!(!service.is_registered());
    assert!(!service.register(|| {}));
    assert!(!service.mailbox.publish(CRITICAL));
}

/// A host without the native source keeps normal admission and creates no substitute monitor.
#[cfg(not(target_os = "macos"))]
#[test]
fn pressure_unavailable_source_keeps_ordinary_admission() {
    let mut service = WarmPressure::default();
    // A Linux kernel may permit registration. Simulate a prior unavailable attempt
    // so ordinary maintenance cannot retry it, regardless of this host's policy.
    #[cfg(target_os = "linux")]
    {
        service.attempted = true;
    }
    assert!(!service.register(|| {}));
    let mut spares = Vec::<u64>::new();
    let base = test_base();
    assert!(ordinary_turn(&mut service, &mut spares, base));
    assert!(ordinary_turn(&mut service, &mut spares, base));
    assert_eq!(service.mailbox.take(), None);
}

#[test]
fn zero_disables_warm_pool_on_every_adapter() {
    assert_eq!(warm_window_pool_target(0, false), 0);
    assert_eq!(warm_window_pool_target(0, true), 0);
    assert!(!warm_window_pool_should_spawn(0, 0, false));
    assert!(!warm_window_pool_should_spawn(0, 0, true));
}

#[test]
fn hardware_honors_configured_target_up_to_maximum() {
    assert_eq!(warm_window_pool_target(1, false), 1);
    assert_eq!(warm_window_pool_target(2, false), 2);
    assert_eq!(warm_window_pool_target(99, false), WARM_WINDOW_POOL_MAX);
    assert!(warm_window_pool_should_spawn(0, 2, false));
    assert!(warm_window_pool_should_spawn(1, 2, false));
    assert!(!warm_window_pool_should_spawn(2, 2, false));
}

#[test]
fn software_adapter_caps_nonzero_target_at_one() {
    assert_eq!(warm_window_pool_target(1, true), 1);
    assert_eq!(warm_window_pool_target(5, true), 1);
    assert_eq!(warm_window_pool_target(99, true), 1);
    assert!(warm_window_pool_should_spawn(0, 5, true));
    assert!(!warm_window_pool_should_spawn(1, 5, true));
}

/// A stopped device blocks prewarming whatever the size rule says, so a pass
/// cannot create and drop a hidden window on every wake.
#[test]
fn stopped_device_blocks_prewarming() {
    for (len, configured, software) in [(0, 1, false), (0, 2, false), (1, 2, false), (0, 5, true)] {
        assert!(warm_window_pool_should_spawn(len, configured, software));
        assert!(warm_window_pool_may_spawn(true, len, configured, software));
        assert!(!warm_window_pool_may_spawn(false, len, configured, software));
    }
    assert!(!warm_window_pool_may_spawn(true, 1, 1, false));
}

fn maintenance_uses_device_gate(source: &str) -> bool {
    let source = source.replace("\r\n", "\n");
    let start = source.find("fn warm_window_pool_maintain(").expect("maintenance function");
    let body = &source[start..];
    let body = &body[..body.find("\n    }\n").expect("maintenance body end")];
    body.contains("GpuRenderer::device_accepts_gpu_work")
        && body.contains("warm_window_pool_may_spawn(")
        && !body.contains("warm_window_pool_should_spawn(")
}

/// Maintenance must retain the stopped-device gate under Unix and Windows checkout line endings.
#[test]
fn maintenance_consults_the_device_gate() {
    let lf_source = concat!(
        include_str!("tear_out.rs"),
        "\n",
        include_str!("tear_out_destination.rs"),
        "\n",
        include_str!("tear_out_warm.rs")
    )
    .replace("\r\n", "\n");
    for source in [lf_source.clone(), lf_source.replace('\n', "\r\n")] {
        assert!(maintenance_uses_device_gate(&source));
    }
}

/// Line-ending handling must not hide a missing device predicate or an ungated spawn rule.
#[test]
fn maintenance_source_rejects_ungated_prewarming() {
    let lf_source = concat!(
        include_str!("tear_out.rs"),
        "\n",
        include_str!("tear_out_destination.rs"),
        "\n",
        include_str!("tear_out_warm.rs")
    )
    .replace("\r\n", "\n");
    for source in [lf_source.clone(), lf_source.replace('\n', "\r\n")] {
        let without_predicate = source.replace("GpuRenderer::device_accepts_gpu_work", "false");
        assert!(!maintenance_uses_device_gate(&without_predicate));
        let ungated_rule =
            source.replace("warm_window_pool_may_spawn(", "warm_window_pool_should_spawn(");
        assert!(!maintenance_uses_device_gate(&ungated_rule));
    }
}
