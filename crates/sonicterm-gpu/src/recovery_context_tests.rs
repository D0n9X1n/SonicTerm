use std::rc::Rc;

use super::*;

/// The text of `recovery_context.rs`'s `fn name`, from its signature to its closing brace.
fn method(name: &str) -> String {
    let source = include_str!("recovery_context.rs").replace("\r\n", "\n");
    let header = format!("fn {name}(");
    let start = source.find(&header).unwrap_or_else(|| panic!("missing `{name}`"));
    let end = source[start..].find("\n    }\n").unwrap_or_else(|| panic!("unterminated `{name}`"));
    source[start..start + end].to_owned()
}

/// Device loss breaks program and blitter ownership even when the target format stays the same.
/// Check the request, the prepared bootstrap and the separate live renderer rebind path.
#[test]
fn startup_latency_recovery_never_imports_sibling_programs() {
    let request = method("run").split_whitespace().collect::<String>();
    let context =
        request.split_once("context:GpuSharedContext{").unwrap().1.split_once('}').unwrap().0;
    assert!(context.contains("presentation:None,"));
    let source = include_str!("core_init.rs").split_whitespace().collect::<String>();
    let constructor = source.split_once("asyncfnnew_async<").unwrap().1;
    let (bootstrap, assembly) = constructor.split_once("letformat=TextureFormat::").unwrap();
    let (before, shared) = bootstrap.split_once("RendererBootstrap::Shared(shared)=>{").unwrap();
    let (shared, recovered) =
        shared.split_once("RendererBootstrap::Recovered(prepared)=>{").unwrap();
    assert!(before.contains("letmutpresentation=None;"));
    assert!(shared.contains("presentation=shared.presentation;"));
    assert!(!recovered.contains("presentation"));
    assert!(assembly.contains("None=>WeztermPipeline::new(&device,format,4096)"));
    assert!(assembly.contains("None=>Arc::new(wgpu::util::TextureBlitter::new(&device,format))"));
    let rebind = include_str!("rebind.rs").split_whitespace().collect::<String>();
    let prepare =
        rebind.split_once("fnprepare_rebind(").unwrap().1.split_once("fncommit_rebind(").unwrap().0;
    assert!(prepare.contains("WeztermPipeline::new(&context.device,format,4096)"));
    assert!(!prepare.contains("from_programs("));
}

/// Only a live Metal device can supply allocation bytes. A missing HAL handle is not a zero,
/// and a loss during the query invalidates its result as well as every subsequent read.
#[test]
fn metal_current_allocated_bytes_requires_a_live_metal_device() {
    let state = DeviceErrorState::new();
    let read = |backend, value| read_metal_allocation(&state, backend, || value);
    assert_eq!(read(wgpu::Backend::Metal, None), None);
    assert_eq!(read(wgpu::Backend::Metal, Some(0)), Some(0));
    assert_eq!(read(wgpu::Backend::Metal, Some(8192)), Some(8192));
    assert_eq!(read_metal_allocation(&state, wgpu::Backend::Vulkan, || unreachable!()), None);
    let lost = read_metal_allocation(&state, wgpu::Backend::Metal, || {
        state.record_lost(wgpu::DeviceLostReason::Unknown, "test loss");
        Some(8192)
    });
    assert_eq!(lost, None);
    assert_eq!(read_metal_allocation(&state, wgpu::Backend::Metal, || unreachable!()), None);
}

/// The native getter must see the already-created wgpu device, not another default Metal device.
#[cfg(target_os = "macos")]
#[test]
fn metal_current_allocated_bytes_reads_the_shared_headless_device() {
    let (device, _queue) = crate::lib_tests::shared_headless_device();
    let state = DeviceErrorState::new();
    let _scope = state.enter_gpu_work("test.metal").expect("usable test device");
    let backend = device.adapter_info().backend;
    let value = read_metal_allocation(&state, backend, || metal_device_bytes(&device));
    assert_eq!(value.is_some(), backend == wgpu::Backend::Metal);
}

/// On macOS the recovery surface clones the window's own Metal layer into a local
/// binding and drops the layer mutex guard inside the `as_hal` closure, and it
/// refuses a surface that is not Metal-backed instead of wrapping the view again; the
/// plain window surface is built only off macOS, and every candidate keeps its instance.
#[test]
fn candidate_surface_reuses_the_metal_layer_or_refuses() {
    let body = method("candidate_surface");
    let at = |needle: &str| body.find(needle).unwrap_or_else(|| panic!("missing `{needle}`"));
    let lock = at("let guard = hal.render_layer().lock();");
    let retained = at("let retained = guard.clone();");
    let release = at("drop(guard);");
    let refuse = at("return Err(anyhow!(\"recovery requires the window's Metal layer\"))");
    let wrap = at("wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(raw)");
    assert!(lock < retained && retained < release && release < refuse && refuse < wrap);
    let plain = at("#[cfg(not(target_os = \"macos\"))]");
    assert_eq!(body.matches("instance.create_surface(").count(), 1);
    assert!(wrap < plain && plain < at("instance.create_surface("), "view surfaces only off macOS");
    assert!(body.contains("instance: instance.clone()"));
}

/// A failed negotiation hands the owned value back with its error instead of
/// dropping it: the value is released only when the caller drops it. A successful
/// negotiation returns it too.
#[test]
fn failed_negotiation_hands_the_owned_value_back_undropped() {
    let witness = Rc::new(());
    let failed = keep_on_failure(Rc::clone(&witness), |_| -> anyhow::Result<()> {
        Err(anyhow::anyhow!("no suitable GPU adapter"))
    });
    let (error, owned) = failed.expect_err("negotiation fails");
    assert_eq!(error.to_string(), "no suitable GPU adapter");
    assert_eq!(Rc::strong_count(&witness), 2, "the failure still owns the value");
    drop(owned);
    assert_eq!(Rc::strong_count(&witness), 1, "only the caller's drop releases it");
    let succeeded = keep_on_failure(Rc::clone(&witness), |_| Ok(7));
    let (value, owned) = succeeded.expect("negotiation succeeds");
    assert_eq!((value, Rc::strong_count(&witness)), (7, 2));
    drop(owned);
    assert_eq!(Rc::strong_count(&witness), 1);
}

/// A failed request keeps its surface for the caller: `run` routes negotiation
/// through `keep_on_failure` into a `RequestFailure` instead of dropping the surface
/// on the worker, installs the waker only after success, and the failure's `Debug`
/// writes only its error. It is no `std::error::Error`, so `?` cannot drop it.
#[test]
fn request_failure_keeps_the_surface_and_formats_only_the_error() {
    let run = method("run");
    let at = |needle: &str| run.find(needle).unwrap_or_else(|| panic!("missing `{needle}`"));
    let keep = at("keep_on_failure(self.surface,");
    let fail = at("RequestFailure { error, surface: Box::new(surface) }");
    let waker = at("set_waker(make_waker(generation))");
    assert!(keep < fail && fail < waker);
    assert!(!run.contains("negotiate_device(&self.surface"));
    let debug = method("fmt");
    assert!(debug.contains(".field(\"error\", &self.error)") && !debug.contains("self.surface"));
    let source = include_str!("recovery_context.rs");
    assert!(source.contains("pub fn into_parts(self) -> (anyhow::Error, CandidateSurface) {"));
    assert!(!source.contains("impl std::error::Error for RequestFailure"));
}

// Preparation creates the window's only startup surface without negotiating on its owner thread.
#[test]
fn startup_request_prepares_surface_without_device_negotiation() {
    let startup = method("startup");
    assert_eq!(startup.matches("new_instance(event_loop, mode)").count(), 1);
    assert_eq!(startup.matches("instance.create_surface(").count(), 1);
    for forbidden in
        ["negotiate_device", "request_adapter", "request_device", "block_on", ".configure("]
    {
        assert!(!startup.contains(forbidden), "startup preparation reaches {forbidden}");
    }
    assert!(startup.contains("CandidateSurface { surface, instance, window }"));
}

// A completed request supplies its own window and surface; finishing must not repeat negotiation or surface creation.
#[test]
fn prepared_startup_uses_existing_constructor_and_window() {
    let source = crate::core::CORE_SOURCE.replace("\r\n", "\n");
    let start = source.find("pub fn finish_startup<").expect("prepared startup entry");
    let end = source[start..].find("\n    }\n").expect("finish startup body") + start;
    let finish = &source[start..end];
    assert!(finish.contains("prepared.window()"));
    assert!(finish.contains("RendererBootstrap::Recovered(prepared)"));
    assert!(finish.contains("Self::new_async("));
    for forbidden in
        ["ActiveEventLoop", "create_surface", "negotiate_device", "window: Arc<Window>"]
    {
        assert!(!finish.contains(forbidden), "finish startup reaches {forbidden}");
    }
    let constructor = source.find("async fn new_async<").unwrap();
    let assembly =
        source[constructor..].find("let format = TextureFormat::Bgra8UnormSrgb;").unwrap()
            + constructor;
    let bootstrap = &source[constructor..assembly];
    let fresh = bootstrap
        .split("RendererBootstrap::Fresh(event_loop) => {")
        .nth(1)
        .unwrap()
        .split("RendererBootstrap::Shared(shared) => {")
        .next()
        .unwrap();
    let shared = bootstrap
        .split("RendererBootstrap::Shared(shared) => {")
        .nth(1)
        .unwrap()
        .split("RendererBootstrap::Recovered(prepared) => {")
        .next()
        .unwrap();
    let recovered = bootstrap.split("RendererBootstrap::Recovered(prepared) => {").nth(1).unwrap();
    assert!(recovered.contains("prepared.into_parts()"));
    assert_eq!(fresh.matches("recovery_context::negotiate_device(").count(), 1);
    assert_eq!(source.matches("recovery_context::negotiate_device(").count(), 1);
    for forbidden in ["negotiate_device", "new_instance", "create_surface", ".await"] {
        assert!(!recovered.contains(forbidden), "prepared path reaches {forbidden}");
    }
    assert!(!shared.contains("negotiate_device"));
}
