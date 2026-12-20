//! Renderer init contracts, sharing one root fixture owner.

/// A cold surface must start negotiation before its owner finishes font metrics. The two
/// channels order logical ticks, not OS scheduling. The Rc deliberately cannot cross threads.
#[test]
fn startup_latency_negotiation_overlaps_owner_fonts_and_joins_before_return() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc::channel;
    let owner = std::thread::current().id();
    let clock = AtomicUsize::new(0);
    let (started, wait_started) = channel();
    let (ready, wait_ready) = channel();
    let ticks = &clock;
    let (device, fonts) = super::startup_pair(
        true,
        move || {
            assert_ne!(std::thread::current().id(), owner);
            started.send(ticks.fetch_add(1, Ordering::SeqCst)).unwrap();
            assert_eq!(wait_ready.recv_timeout(std::time::Duration::from_secs(10)).unwrap(), 1);
            ticks.fetch_add(1, Ordering::SeqCst)
        },
        move || {
            assert_eq!(std::thread::current().id(), owner);
            assert_eq!(wait_started.recv_timeout(std::time::Duration::from_secs(10)).unwrap(), 0);
            ready.send(ticks.fetch_add(1, Ordering::SeqCst)).unwrap();
            std::rc::Rc::new("metrics")
        },
    );
    assert_eq!((device, *fonts), (2, "metrics"));
    assert_eq!(clock.load(Ordering::SeqCst), 3);
}

/// Even an adapter failure joins the one worker; no retry or font job survives into input.
#[test]
fn startup_latency_failure_is_not_retried_or_detached() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let calls = AtomicUsize::new(0);
    let (device, fonts) = super::startup_pair(
        true,
        || {
            calls.fetch_add(1, Ordering::SeqCst);
            Err::<(), _>("device refused")
        },
        || 42,
    );
    assert_eq!(device, Err("device refused"));
    assert_eq!(fonts, 42);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

/// Hosts that keep driver setup on the owner still run each stage once, in dependency order.
#[test]
fn startup_latency_serial_path_keeps_the_driver_on_its_owner() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let owner = std::thread::current().id();
    let clock = AtomicUsize::new(0);
    let result = super::startup_pair(
        false,
        || {
            assert_eq!(std::thread::current().id(), owner);
            clock.fetch_add(1, Ordering::SeqCst)
        },
        || clock.fetch_add(1, Ordering::SeqCst),
    );
    assert_eq!(result, (0, 1));
}

/// Pin the real constructor to the overlap seam. No device work moves out of its owner gate;
/// a shared window consumes compiled programs instead of repeating cold compilation.
#[test]
fn startup_latency_first_paint_dependencies_are_ready_before_renderer_publication() {
    let source = include_str!("core_init.rs").split_whitespace().collect::<String>();
    let constructor = source.split_once("asyncfnnew_async(").unwrap().1;
    let fresh = constructor
        .split_once("RendererBootstrap::Fresh(event_loop)=>{")
        .unwrap()
        .1
        .split_once("RendererBootstrap::Shared(shared)=>{")
        .unwrap()
        .0;
    let index = |needle: &str| fresh.find(needle).unwrap_or_else(|| panic!("missing {needle}"));
    assert!(index("instance.create_surface(") < index("startup_pair("));
    assert!(index("startup_pair(") < index("recovery_context::negotiate_device("));
    assert!(fresh.contains("prepare_fonts"));
    let gate = constructor.find(".enter_gpu_work(\"renderer.configure\")").unwrap();
    let reuse = constructor.find("WeztermPipeline::from_programs(").unwrap();
    let publish = constructor.find("LIVE_RENDERERS.fetch_add(").unwrap();
    assert!(gate < reuse && reuse < publish);
    assert!(constructor[..publish].contains(".cell_metrics_raster_px()"));
    assert!(!constructor.contains("installed_monospace_families"));
}

/// A sibling must match both the surface format and device generation. Different wgpu
/// instances can issue identical local device IDs, so a replacement gate alone is enough to refuse.
#[test]
fn startup_latency_shared_presentation_rejects_format_or_generation_changes() {
    use super::{DeviceErrorState, SharedPresentation, TextureFormat, WeztermPipeline};
    let (device, _) = crate::lib_tests::shared_headless_device();
    let gate = DeviceErrorState::new();
    let _scope = gate.enter_gpu_work("test.shared_programs").unwrap();
    let format = TextureFormat::Bgra8UnormSrgb;
    let pipeline = WeztermPipeline::new(&device, format, 1);
    let shared = SharedPresentation {
        format,
        generation: gate.generation(),
        programs: pipeline.programs(),
        blitter: std::sync::Arc::new(wgpu::util::TextureBlitter::new(&device, format)),
    };
    assert!(shared.compatible(format, gate.generation()));
    assert!(!shared.compatible(TextureFormat::Bgra8Unorm, gate.generation()));
    assert!(!shared.compatible(format, DeviceErrorState::new().generation()));
    let source = include_str!("core_init.rs").split_whitespace().collect::<String>();
    assert!(source
        .contains("presentation.filter(|shared|shared.compatible(format,errors.generation()))"));
}

#[test]
fn production_instance_honours_wgpu_backend_selection() {
    // Protect deterministic CI and user diagnostics from an ignored `WGPU_BACKEND` override.
    const CORE_SRC: &str = crate::core::CORE_SOURCE;
    assert!(CORE_SRC.contains("InstanceDescriptor::new_with_display_handle_from_env"));
    assert!(!CORE_SRC.contains("InstanceDescriptor::new_with_display_handle(Box::new"));
}

/// Count actual configure callbacks: cold and ordinary shared windows always configure,
/// while a hidden Metal spare must not wait for the active renderer's outstanding work.
#[test]
fn startup_warm_surface_configuration_waits_only_for_metal_spares() {
    use super::SurfaceStart::{Immediate, Spare};
    for (start, metal, expected) in [
        (Immediate, true, true),
        (Immediate, false, true),
        (Spare, false, true),
        (Spare, true, false),
    ] {
        let mut calls = 0;
        let configured = start.configure_initial(metal, || calls += 1);
        assert_eq!(calls, usize::from(expected), "{start:?}, Metal={metal}");
        assert_eq!(configured, expected);
    }
}

/// A hidden surface is sized but not acquired. Pin both acquisition paths, the ledger,
/// and the recovery commit to the same pending state, including same-size promotion.
#[test]
fn startup_warm_surface_activation_precedes_acquire_and_is_recorded_once() {
    let compact = |text: &str| {
        text.lines()
            .map(|line| line.split("//").next().unwrap())
            .flat_map(str::split_whitespace)
            .collect::<String>()
    };
    let init = compact(include_str!("core_init.rs"));
    assert!(init.contains("RendererBootstrap::Fresh(event_loop),SurfaceStart::Immediate,"));
    assert!(init.contains("RendererBootstrap::Recovered(prepared),SurfaceStart::Immediate,"));
    assert!(init.contains("Self::build_shared(window,theme,settings,shared,SurfaceStart::Spare)"));
    assert!(init.contains("warm_surface_pending:!configured,"));
    assert!(init.contains("ifconfigured{renderer.record_surface_request();}"));
    let surface = compact(include_str!("core_surface.rs"));
    let activate = surface.split_once("fnactivate_warm_surface(").unwrap().1;
    let activate = activate.split_once("pubfntry_resize(").unwrap().0;
    let configured = "self.surface.configure(&self.device,&self.config);";
    let ledger = "self.record_surface_request();";
    let done = "self.warm_surface_pending=false;";
    let gate = activate.find(".enter_gpu_work(").unwrap();
    assert!(activate.find("if!self.warm_surface_pending{").unwrap() < gate);
    assert!(gate < activate.find(configured).unwrap());
    let activation = format!("{configured}{ledger}{done}self.device_accepts_gpu_work()");
    assert!(activate.contains(&activation));
    assert_eq!(surface.matches("if!self.warm_surface_pending{self.surface.configure(").count(), 2);
    let present = compact(include_str!("present.rs"));
    let draw = present.split_once("fnpresent_wgpu_frame(").unwrap().1;
    let acquire = "self.surface.get_current_texture()";
    assert!(draw.find("!self.activate_warm_surface()").unwrap() < draw.find(acquire).unwrap());
    let probe = present.split_once("fnprobe_surface_availability(").unwrap().1;
    assert!(probe.find("ifself.warm_surface_pending{").unwrap() < probe.find(acquire).unwrap());
    let rebind = compact(include_str!("rebind.rs"));
    assert!(rebind.find(ledger).unwrap() < rebind.find(done).unwrap());
}
