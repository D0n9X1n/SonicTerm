//! The device of a window the CPU draws: everything a renderer builds must exist on it.
use super::*;

/// Only Windows has a presenter that needs no device, and only when software drawing is allowed.
#[test]
fn a_device_is_skipped_only_where_the_cpu_can_draw() {
    assert!(!cpu_draws_alone(SoftwareRenderMode::Off));
    if !cfg!(target_os = "windows") {
        for mode in [SoftwareRenderMode::Auto, SoftwareRenderMode::Force] {
            assert!(!cpu_draws_alone(mode));
        }
    }
}

/// The no-op device accepts the renderer's programs, buffers and atlases, counts as software
/// rendering, and reports a loss when it is retired, which is what starts its replacement.
#[test]
fn a_renderers_objects_are_built_on_a_device_with_nothing_behind_it() {
    let instance = cpu_instance();
    pollster::block_on(async {
        let adapter = cpu_adapter(&instance).await.expect("the no-op adapter");
        assert!(is_cpu_adapter(&adapter));
        let opened = recovery_context::open_device(adapter).await.expect("a device");
        assert!(opened.software_rendering);
        let (device, errors) = (opened.device, opened.device_errors);
        let format = TextureFormat::Bgra8UnormSrgb;
        let pipeline = WeztermPipeline::new(&device, format, 16);
        let _blitter = wgpu::util::TextureBlitter::new(&device, format);
        let _frame = build_frame_texture(&device, true, 800, 600, format, false);
        let _atlas = AtlasUpload::new_sized(
            &device,
            1,
            1,
            pipeline.glyph_bind_group_layout(),
            AtlasBindingKind::Glyph,
        );
        assert!(errors.accepts_gpu_work(), "{:?}", errors.snapshot());
        crate::device_errors::destroy_and_await_loss(&device, &errors);
        assert_eq!(errors.state(), crate::device_errors::DeviceState::Lost);
    });
}

/// A host's ordinary instance never offers the no-op adapter, even when the environment asks wgpu
/// for it, so no window loses its GPU to it.
#[test]
fn an_ordinary_instance_has_no_adapter_without_a_device() {
    let mut descriptor = InstanceDescriptor::new_without_display_handle();
    descriptor.backends = wgpu::Backends::all();
    descriptor.backend_options.noop.enable = true;
    let instance = Instance::new(init::drawing_descriptor(descriptor));
    assert!(pollster::block_on(cpu_adapter(&instance)).is_none());
}

/// The mode can change while a device is requested. A device that draws nothing is then refused, so
/// recovery asks again; for a window the CPU draws it is accepted.
#[test]
fn a_window_that_needs_a_device_refuses_one_that_draws_nothing() {
    let adapter = pollster::block_on(cpu_adapter(&cpu_instance())).expect("the no-op adapter");
    assert!(check_presenter(&adapter, true).is_ok());
    assert!(check_presenter(&adapter, false).is_err());
}

/// Windows lists its rasterizer twice: with the software flag, and without it when it drives a
/// display. Neither is a GPU; a real or virtual one is.
#[test]
fn an_adapter_is_software_by_its_flag_or_its_name() {
    assert!(is_software_adapter(2, "Microsoft Basic Render Driver"));
    assert!(is_software_adapter(0, "Microsoft Basic Render Driver"));
    assert!(is_software_adapter(2, ""));
    assert!(!is_software_adapter(0, "NVIDIA GeForce RTX 4070"));
    assert!(!is_software_adapter(1, "Microsoft Remote Display Adapter"));
}
