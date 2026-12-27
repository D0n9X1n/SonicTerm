//! Presentation, crop, idle progress and abandonment contracts for a single renderer.

use std::time::Duration;

use super::*;
use crate::core::core_tests::RetainedPixelFixture;
use crate::core::{SubpixelAaMode, SurfaceRetryReason};
use sonicterm_render_model::geometry::PixelRect;

fn pane() -> PaneLayoutSnapshot {
    PaneLayoutSnapshot {
        id: 7,
        origin_x_logical: 1.0,
        origin_y_logical: 1.0,
        w_logical: 2.0,
        h_logical: 1.0,
        cell_w_logical: 1.0,
        cell_h_logical: 1.0,
        cols: 2,
        rows: 1,
    }
}

fn frame() -> Vec<u8> {
    // A different BGRA pixel at each location makes an inverted origin or stride visible.
    (0..8).flat_map(|index| [index, 30 + index, 70 + index, 100 + index]).collect()
}

// The first capture requests COPY_SRC, a trimmed texture must always be rebuilt, and
// even an intact copyable texture must draw a full fresh frame rather than retained pixels.
#[test]
fn screenshot_spec_plans_a_full_frame_and_rebuilds_only_when_needed() {
    for (copyable, trimmed, rebuild) in
        [(false, false, true), (true, true, true), (true, false, false)]
    {
        let mut capture = FrameCapture::default();
        let plan = capture.request_capture(None, Instant::now(), copyable, trimmed);
        assert_eq!(plan, Ok(CapturePlan { rebuild, full: true }));
    }
}

// A second request must not replace the first, move its deadline or occupy a sibling window.
// No present at the exact two-second boundary releases the slot without a native redraw.
#[test]
fn screenshot_spec_busy_is_per_window_and_no_present_expires_once() {
    let now = Instant::now();
    let errors = DeviceErrorState::new();
    let mut first = FrameCapture::default();
    let mut peer = FrameCapture::default();
    assert!(first.deadline().is_none());
    first.request_capture(Some(7), now, true, false).unwrap();
    let end = now + Duration::from_secs(2);
    assert_eq!(first.deadline(), Some(end));
    assert_eq!(
        first.request_capture(None, now + Duration::from_secs(1), true, false),
        Err(CaptureError::Busy)
    );
    assert_eq!(first.deadline(), Some(end));
    assert!(peer.request_capture(None, now, true, false).is_ok());
    assert!(first.tick(end - Duration::from_nanos(1), &errors, None).is_none());
    assert_eq!(first.tick(end, &errors, None), Some(Err(CaptureError::Unavailable)));
    assert!(first.deadline().is_none());
    assert!(first.tick(end, &errors, None).is_none());
    assert!(first.request_capture(None, end, true, false).is_ok());
}

// Every nonpresented outcome leaves the capture waiting. The first successful GDI frame
// must be cloned synchronously: mutating the caller's frame cannot change the answer.
#[test]
fn screenshot_spec_gdi_waits_for_presentation_and_owns_the_physical_crop() {
    let now = Instant::now();
    let errors = DeviceErrorState::new();
    let mut capture = FrameCapture::default();
    capture.request_capture(Some(7), now, true, false).unwrap();
    for outcome in [
        PresentOutcome::CachedReblit,
        PresentOutcome::AtlasRetry,
        PresentOutcome::SurfaceRetry(SurfaceRetryReason::Occluded),
        PresentOutcome::Failed(anyhow::anyhow!("failed frame")),
    ] {
        capture.presented_software(&outcome, &[], 4, 2, &frame());
        assert!(capture.tick(now, &errors, None).is_none());
    }
    let mut pixels = frame();
    capture.presented_software(&PresentOutcome::Presented, &[pane()], 4, 2, &pixels);
    pixels.fill(0);
    let shot = capture.tick(now, &errors, None).unwrap().unwrap();
    assert_eq!((shot.width, shot.height), (2, 1));
    assert_eq!(shot.into_rgba(), [75, 35, 5, 105, 76, 36, 6, 106]);
    assert!(capture.deadline().is_none());
    assert_eq!(errors.snapshot().admitted_work, 0, "GDI requires no GPU readback");
}

// A pane disappearing between admission and presentation is not a window capture. No old
// layout, neighboring split or offscreen tab may supply fallback pixels.
#[test]
fn screenshot_spec_absent_or_empty_presented_rect_never_falls_back_to_the_window() {
    let now = Instant::now();
    for layout in [
        vec![],
        vec![PaneLayoutSnapshot { id: 8, ..pane() }],
        vec![PaneLayoutSnapshot { origin_x_logical: 4.0, ..pane() }],
        vec![PaneLayoutSnapshot { w_logical: 0.0, ..pane() }],
    ] {
        let mut capture = FrameCapture::default();
        capture.request_capture(Some(7), now, true, false).unwrap();
        capture.presented_software(&PresentOutcome::Presented, &layout, 4, 2, &frame());
        assert_eq!(
            capture.tick(now, &DeviceErrorState::new(), None),
            Some(Err(CaptureError::NotVisible))
        );
        assert!(capture.deadline().is_none());
    }
}

// GPU copy rows are padded; GDI rows are tight. Both must produce the same top-down RGBA,
// including alpha, before PNG encoding. Clip a pane that extends past the surface.
#[test]
fn screenshot_spec_unpads_swizzles_and_clips_without_reading_the_next_row() {
    let tight = frame();
    let mut padded = vec![0xEE; 512];
    padded[..16].copy_from_slice(&tight[..16]);
    padded[256..272].copy_from_slice(&tight[16..]);
    let whole = packed_frame(&padded, 4, 2, 256, None, &[]).unwrap();
    assert_eq!(whole, packed_frame(&tight, 4, 2, 16, None, &[]).unwrap());
    assert_eq!((whole.width, whole.height), (4, 2));
    let rgba = whole.into_rgba();
    assert_eq!(rgba.len(), 32);
    assert_eq!(&rgba[..4], &[70, 30, 0, 100]);
    assert_eq!(&rgba[28..], &[77, 37, 7, 107]);
    let clipped = PaneLayoutSnapshot { origin_x_logical: 3.0, ..pane() };
    let shot = packed_frame(&padded, 4, 2, 256, Some(7), &[clipped]).unwrap();
    assert_eq!((shot.width, shot.height), (1, 1));
    assert_eq!(shot.into_rgba(), [77, 37, 7, 107]);
    assert!(packed_frame(&tight[..31], 4, 2, 16, None, &[]).is_err());
    assert!(packed_frame(&tight, 4, 2, 15, None, &[]).is_err());
}

// A pending map must advance while the window is completely idle. Only capture ticks run
// after the copy. A real-time guard bounds a broken callback; it is not a speed assertion.
fn finish_idle(
    capture: &mut FrameCapture,
    errors: &DeviceErrorState,
    fixture: &RetainedPixelFixture,
) -> CapturedFrame {
    let guard = Instant::now() + Duration::from_secs(5);
    let first = capture.deadline().expect("pending map wake");
    assert!(first <= Instant::now() + Duration::from_millis(100), "wake before the timeout");
    loop {
        let wake = capture.deadline().expect("map still pending");
        assert!(Instant::now() < guard, "idle empty submits did not drive the map");
        std::thread::sleep(
            wake.saturating_duration_since(Instant::now()).min(Duration::from_millis(10)),
        );
        if let Some(result) = capture.tick(Instant::now(), errors, Some(&fixture.queue)) {
            assert!(capture.deadline().is_none());
            return result.expect("idle capture completes without a second frame");
        }
    }
}

fn submit(
    capture: &mut FrameCapture,
    errors: &DeviceErrorState,
    fixture: &RetainedPixelFixture,
    outcome: PresentOutcome,
) {
    capture.presented_gpu(
        &outcome,
        &[pane()],
        errors,
        &fixture.device,
        &fixture.queue,
        &fixture.target,
    );
}

// A real retained texture is cleared red. There is no further draw, device poll or readback
// oracle on this path. The mapping owns its slot until a gated tick returns the crop.
#[test]
fn screenshot_spec_idle_map_progresses_with_only_empty_submits() {
    let mut capture = FrameCapture::default();
    let errors = DeviceErrorState::new();
    let mut fixture = RetainedPixelFixture::new();
    capture.request_capture(Some(7), Instant::now(), true, false).unwrap();
    fixture.draw(
        true,
        PixelRect { x: 0, y: 0, w: 4, h: 2 },
        wgpu::Color::RED,
        SubpixelAaMode::Off,
        &[],
    );
    submit(&mut capture, &errors, &fixture, PresentOutcome::AtlasRetry);
    assert_eq!(errors.snapshot().admitted_work, 0);
    submit(&mut capture, &errors, &fixture, PresentOutcome::Presented);
    assert!(errors.snapshot().admitted_work > 0, "copy and map require admission");
    assert_eq!(capture.request_capture(None, Instant::now(), true, false), Err(CaptureError::Busy));
    let shot = finish_idle(&mut capture, &errors, &fixture);
    assert_eq!((shot.width, shot.height), (2, 1));
    assert_eq!(shot.into_rgba(), [255, 0, 0, 255].repeat(2));
    assert!(errors.snapshot().admitted_work >= 2, "mapped access requires a fresh gate");
}

// Closing only this fixture's device gate is deterministic and leaves the shared native
// device safe for other suites. Neither a lost map nor a late callback may publish pixels.
#[test]
fn screenshot_spec_loss_or_timeout_abandons_a_pending_map() {
    for loss in [true, false] {
        let errors = DeviceErrorState::new();
        let mut capture = FrameCapture::default();
        let fixture = RetainedPixelFixture::new();
        let now = Instant::now();
        capture.request_capture(None, now, true, false).unwrap();
        submit(&mut capture, &errors, &fixture, PresentOutcome::Presented);
        let admitted = errors.snapshot().admitted_work;
        let tick = if loss {
            errors.record_lost(wgpu::DeviceLostReason::Unknown, "fixture loss");
            now + Duration::from_millis(50)
        } else {
            now + Duration::from_secs(2)
        };
        assert_eq!(
            capture.tick(tick, &errors, Some(&fixture.queue)),
            Some(Err(CaptureError::Unavailable))
        );
        assert_eq!(errors.snapshot().admitted_work, admitted);
        assert!(capture.deadline().is_none());
        assert!(capture.tick(tick, &errors, Some(&fixture.queue)).is_none());
    }
}

// Exercise a real anchored Kitty placement, image-atlas upload, retained painter and capture
// on Metal. The distinctive opaque color cannot be mistaken for the cleared background.
#[cfg(target_os = "macos")]
#[test]
fn screenshot_spec_macos_drawn_kitty_image_survives_retained_capture() {
    use crate::atlas_upload::{AtlasBindingKind, AtlasUpload};
    use crate::core::core_tests::{packed_image_fixture, striped_inline_image};
    use crate::core::{draw_retained_frame, PaneRect};
    use sonicterm_render_model::{KittyShow, KittyTag};

    let mut fixture = RetainedPixelFixture::sized(16, 12);
    let mut image = striped_inline_image(4, 2);
    image.bgra = [0, 0, 255, 255].repeat(8).into();
    image.kitty = Some(KittyTag {
        image_number: 0,
        image_id: 7,
        placement_id: 1,
        show: KittyShow::Anchored { cols: 4, rows: 2 },
        source_px: (4, 2),
        source_rect: [0, 0, 4, 2],
    });
    let (mut atlas, images) =
        packed_image_fixture(&image, [2.0, 3.0], PaneRect::new(0.0, 0.0, 16.0, 12.0));
    assert_eq!(images.len(), 1);
    let mut upload = AtlasUpload::new(
        &fixture.device,
        &atlas,
        fixture.pipeline.image_bind_group_layout(),
        AtlasBindingKind::Image,
    );
    upload.sync(&fixture.device, &fixture.queue, &mut atlas);
    let mut encoder = fixture.device.create_command_encoder(&Default::default());
    let mut capture = FrameCapture::default();
    capture.request_capture(None, Instant::now(), true, false).unwrap();
    draw_retained_frame(
        &mut fixture.pipeline,
        &fixture.device,
        &fixture.queue,
        &mut encoder,
        &fixture.view,
        upload.image_bind_group(),
        fixture.glyph_upload.glyph_bind_group(),
        16.0,
        12.0,
        true,
        PixelRect { x: 0, y: 0, w: 16, h: 12 },
        wgpu::Color::BLACK,
        SubpixelAaMode::Off,
        &[],
        &[],
        &images,
        &[],
        &[],
        &[],
    );
    fixture.queue.submit([encoder.finish()]);
    let errors = DeviceErrorState::new();
    submit(&mut capture, &errors, &fixture, PresentOutcome::Presented);
    let pixels = finish_idle(&mut capture, &errors, &fixture).into_rgba();
    assert_eq!(&pixels[..4], &[0, 0, 0, 255]);
    let offset = (3 * 16 + 2) * 4;
    assert_eq!(&pixels[offset..offset + 4], &[255, 0, 0, 255]);
}

// The texture rebuilt when leaving GDI can lack COPY_SRC. Even if a waiting capture
// reaches it, reject before encoding a copy. Contain a regression in the test device's
// validation scope so no other renderer sharing this test device takes the fault.
#[test]
fn screenshot_spec_non_copyable_presenter_replacement_is_unavailable() {
    let (device, queue) = crate::lib_tests::shared_headless_device();
    let errors = DeviceErrorState::new();
    let mut capture = FrameCapture::default();
    let now = Instant::now();
    capture.request_capture(None, now, false, false).unwrap();
    let (texture, _view) = crate::core::build_frame_texture(
        &device,
        false,
        4,
        2,
        wgpu::TextureFormat::Bgra8UnormSrgb,
        false,
    );
    assert!(!texture.usage().contains(wgpu::TextureUsages::COPY_SRC));
    let scope = device.push_error_scope(wgpu::ErrorFilter::Validation);
    capture.presented_gpu(&PresentOutcome::Presented, &[], &errors, &device, &queue, &texture);
    let fault = pollster::block_on(scope.pop());
    assert!(fault.is_none(), "non-copyable texture reached a copy: {fault:?}");
    assert!(errors.accepts_gpu_work());
    assert_eq!(capture.tick(now, &errors, Some(&queue)), Some(Err(CaptureError::Unavailable)));
    assert!(capture.deadline().is_none());
}

// Only an actual presenter change cancels the window's capture. The waiting worker sees
// no capture deadline and receives unavailable instead of pixels from the new presenter.
#[test]
fn screenshot_spec_presenter_switch_cancels_before_rebuild() {
    let source = include_str!("core_surface.rs").replace("\r\n", "\n");
    let transition =
        source.split_once("if used_software_presenter != uses_software_presenter {").unwrap().1;
    let before_rebuild = transition.split_once("self.rebuild_frame_texture();").unwrap().0;
    assert!(before_rebuild.contains("self.cancel_capture();"), "cancel the waiting GDI capture");
}
