use super::*;

use crate::device_errors::DeviceState;

const USABLE: DeviceGate = DeviceGate { state: DeviceState::Usable, destroy_requested: false };

/// Every gate reading that refuses GPU work: an unusable device, a lost
/// device, and a usable device whose intentional destroy is pending.
const STOPPED: [DeviceGate; 5] = [
    DeviceGate { state: DeviceState::Unusable, destroy_requested: false },
    DeviceGate { state: DeviceState::Unusable, destroy_requested: true },
    DeviceGate { state: DeviceState::Lost, destroy_requested: false },
    DeviceGate { state: DeviceState::Lost, destroy_requested: true },
    DeviceGate { state: DeviceState::Usable, destroy_requested: true },
];

const REASONS: [SurfaceRetryReason; 5] = [
    SurfaceRetryReason::Timeout,
    SurfaceRetryReason::Occluded,
    SurfaceRetryReason::Outdated,
    SurfaceRetryReason::Suboptimal,
    SurfaceRetryReason::SurfaceLost,
];

fn suspended(gate: DeviceGate, reports_stop: bool) -> SuspendedContext {
    SuspendedContext { generation: 7, gate, reports_stop }
}

/// Every outcome that presents nothing, and a real present, keep `render`'s
/// `Ok(())`: the typed outcome adds detail without changing the old result.
#[test]
fn successful_outcomes_keep_the_render_ok_result() {
    let outcomes = [
        PresentOutcome::Skipped(SkipReason::NoPanes),
        PresentOutcome::Skipped(SkipReason::Unchanged),
        PresentOutcome::Skipped(SkipReason::Noop),
        PresentOutcome::CachedReblit,
        PresentOutcome::AtlasRetry,
        PresentOutcome::SurfaceRetry(SurfaceRetryReason::Timeout),
        PresentOutcome::SurfaceRetry(SurfaceRetryReason::Occluded),
        PresentOutcome::SurfaceRetry(SurfaceRetryReason::Outdated),
        PresentOutcome::SurfaceRetry(SurfaceRetryReason::Suboptimal),
        PresentOutcome::SurfaceRetry(SurfaceRetryReason::SurfaceLost),
        PresentOutcome::Presented,
    ];
    for outcome in outcomes {
        let label = format!("{outcome:?}");
        assert!(outcome.into_render_result().is_ok(), "{label} must map to Ok(())");
    }
}

/// A stopped device is not a success by default: only the frame that carries
/// the renderer's one-time stop report returns the stop error, with the exact
/// message `render` returned before, and later stopped frames stay `Ok(())`.
#[test]
fn unavailable_context_returns_its_error_only_on_the_reporting_frame() {
    let reporting = PresentOutcome::RenderingUnavailable(suspended(STOPPED[0], true));
    let error = reporting.into_render_result().expect_err("the reporting frame must fail");
    assert_eq!(
        error.to_string(),
        "GPU device 7 stopped accepting work (Unusable, destroy requested: false)"
    );
    for gate in STOPPED {
        let expected = format!(
            "GPU device 7 stopped accepting work ({:?}, destroy requested: {})",
            gate.state, gate.destroy_requested
        );
        assert_eq!(suspended(gate, true).stop_error().to_string(), expected);
        let silent = PresentOutcome::RenderingUnavailable(suspended(gate, false));
        assert!(silent.into_render_result().is_ok(), "{gate:?} after the report must stay silent");
    }
}

/// A failed frame hands back its original error object, not a rebuilt message.
#[test]
fn failed_outcome_keeps_its_original_error() {
    let original = anyhow::Error::new(std::io::Error::other("surface creation failed"));
    let error = PresentOutcome::Failed(original)
        .into_render_result()
        .expect_err("a failed frame must stay an error");
    let io = error.downcast_ref::<std::io::Error>().expect("the original io::Error survives");
    assert_eq!(io.to_string(), "surface creation failed");
}

/// Timeout and occlusion keep the surface, outdated and suboptimal surfaces are
/// reconfigured, and only a lost surface is recreated on the same device.
#[test]
fn surface_retry_reasons_map_to_their_recovery() {
    assert_eq!(SurfaceRetryReason::Timeout.recovery(), SurfaceRecovery::Keep);
    assert_eq!(SurfaceRetryReason::Occluded.recovery(), SurfaceRecovery::Keep);
    assert_eq!(SurfaceRetryReason::Outdated.recovery(), SurfaceRecovery::Reconfigure);
    assert_eq!(SurfaceRetryReason::Suboptimal.recovery(), SurfaceRecovery::Reconfigure);
    assert_eq!(SurfaceRetryReason::SurfaceLost.recovery(), SurfaceRecovery::Recreate);
}

/// While the device accepts work, every surface result, including a suboptimal
/// or lost surface, is an ordinary surface retry.
#[test]
fn usable_device_reports_every_surface_result_as_a_retry() {
    for reason in REASONS {
        assert_eq!(
            surface_retry_disposition(reason, USABLE),
            SurfaceRetryDisposition::Retry,
            "{reason:?} on a usable device"
        );
    }
}

/// A stopped device is never an ordinary surface retry. A kept surface leaves
/// the stop report to the next frame's device check, as `render` always did; a
/// reconfigured or recreated surface reports the stop now and asks no redraw.
#[test]
fn stopped_device_is_never_a_surface_retry() {
    for gate in STOPPED {
        for reason in REASONS {
            let expected = match reason {
                SurfaceRetryReason::Timeout | SurfaceRetryReason::Occluded => {
                    SurfaceRetryDisposition::DeferStop
                }
                SurfaceRetryReason::Outdated
                | SurfaceRetryReason::Suboptimal
                | SurfaceRetryReason::SurfaceLost => SurfaceRetryDisposition::Stop,
            };
            assert_eq!(
                surface_retry_disposition(reason, gate),
                expected,
                "{reason:?} with {gate:?}"
            );
        }
    }
}

// These source contracts complement the GPU-free outcome tables: they pin the
// actual production exits without adding fault hooks or pretending to run a GPU.
fn compact(source: &str) -> String {
    source
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .flat_map(|line| line.chars().filter(|ch| !ch.is_whitespace()))
        .collect()
}

fn source_between<'a>(source: &'a str, start: &str, end: &str) -> &'a str {
    let from = source.find(start).unwrap_or_else(|| panic!("missing {start}"));
    let to = source[from..].find(end).unwrap_or_else(|| panic!("missing {end}")) + from;
    &source[from..to]
}

/// Noop keeps dirt; an invalidated atlas retries before a presenter can see stale UVs.
#[test]
fn noop_and_atlas_retry_are_wired_to_unacknowledged_exits() {
    let core = compact(crate::core::CORE_SOURCE);
    // Assembly decides Noop and hands the key out; after release the key is stored and nothing finishes.
    let noop = source_between(&core, "ifplan.mode==RenderMode::Noop{", "letinline_media_changed=");
    assert!(noop.contains(
        "letkey=std::mem::take(&mutplan.key);self.recycle_plan(plan);returnOk(Assembled::Noop(Box::new(key)));"
    ));
    let noop_arm = source_between(
        &core,
        "Assembled::Noop(key)=>{",
        "Assembled::AtlasRetry{stamp,evictions}=>",
    );
    assert!(noop_arm
        .contains("self.last_frame_key=Some(*key);PresentOutcome::Skipped(SkipReason::Noop)"));
    for forbidden in ["finish_successful_frame", "presented_receipts", "clear_dirty"] {
        assert!(
            !noop.contains(forbidden) && !noop_arm.contains(forbidden),
            "Noop reaches {forbidden}"
        );
    }
    // A changed atlas leaves assembly before any batch is presented, and its reset runs after
    // release. The pass-end helper decides it from the stamps `assemble_frame` hands it, and
    // `assemble_frame` returns the helper's early exit.
    let guard = "ifatlas_changed_during_frame(pass.atlas_stamp_at_start,pass.atlas_stamp_now){";
    let atlas = source_between(&core, guard, "plan.widen_for_recolor(");
    assert!(atlas.contains("returnErr(Assembled::AtlasRetry{stamp:pass.atlas_stamp_at_start,evictions:pass.atlas_evictions_at_start,});"));
    let handoff = source_between(&core, "letpass_end=PassEnd{", "#[cfg(debug_assertions)]");
    assert!(handoff.contains("atlas_stamp_at_start:atlas_stamp_at_frame_start,"));
    assert!(handoff.contains("atlas_stamp_now:self.glyph_atlas_stamp(),"));
    assert!(handoff.contains("atlas_evictions_at_start:atlas_evictions_at_frame_start,"));
    assert!(handoff.contains("Self::finish_assembly_pass(&mutplan,panes,pass_end)"));
    assert!(handoff.contains("returnOk(early_exit);"));
    let atlas_arm = source_between(
        &core,
        "Assembled::AtlasRetry{stamp,evictions}=>{",
        "Assembled::Layers(layers)=>",
    );
    // A growth-only change retries without a reset; anything else takes the reset path. Both
    // leave the arm as `AtlasRetry`, after release.
    let classify = atlas_arm
        .find("ifgrowth_only_change(stamp,after,evictions,self.glyph_atlas.evictions()){")
        .expect("the arm classifies growth first");
    let growth = atlas_arm.find("self.retry_after_glyph_atlas_growth();").expect("growth retry");
    let reset = atlas_arm
        .find("self.reset_glyph_atlas_after_invalidation(stamp,evictions);")
        .expect("reset");
    assert!(classify < growth && growth < reset);
    assert!(atlas_arm.trim_end_matches(['}', ',']).ends_with("PresentOutcome::AtlasRetry"));
    // The growth retry keeps the atlas: it never resets it in place or disables eviction.
    let lifecycle = compact(include_str!("atlas_lifecycle.rs"));
    let retry = source_between(
        &lifecycle,
        "pub(super)fnretry_after_glyph_atlas_growth(&mutself){",
        "pub(super)fncount_glyph_atlas_growths(",
    );
    for forbidden in ["reset_glyph_atlas_in_place", "set_eviction_enabled", "reset_in_place"] {
        assert!(!retry.contains(forbidden), "the growth retry calls {forbidden}");
    }
    assert!(retry.contains("self.rebuild_glyph_upload_if_needed();"));
    assert!(retry.contains("self.request_window_redraw();"));
    for forbidden in ["present_frame(", "finish_successful_frame", "presented_receipts"] {
        assert!(
            !atlas.contains(forbidden) && !atlas_arm.contains(forbidden),
            "atlas retry reaches {forbidden}"
        );
    }
    let guard_position = core.find(guard).unwrap();
    let retry_position = guard_position + atlas.find("returnErr(Assembled::AtlasRetry{").unwrap();
    assert!(retry_position < core.find("self.present_frame(&layers,").unwrap());
    assert!(retry_position < core.find("self.finish_successful_frame(plan,").unwrap());
    let lifecycle = compact(include_str!("atlas_lifecycle.rs"));
    let reset = source_between(
        &lifecycle,
        "fnreset_glyph_atlas_after_invalidation(",
        "fnglyph_atlas_stamp(",
    );
    assert!(reset.contains("self.last_frame_key=None;self.request_window_redraw();"));
}

#[test]
fn frame_batches_preserve_borrowed_slice_identity_and_order() {
    // Both presenters must consume the original ordered slices, not copied or reordered layers.
    let quads = [QuadInstance::default(), QuadInstance::default()];
    let overlay_quads = [QuadInstance::default()];
    let glyphs = [GlyphInstance { rect: [1.0; 4], uv: [2.0; 4], color: [0.5; 4], flags: [0.0; 4] }];
    let overlay_glyphs = [GlyphInstance { rect: [3.0; 4], ..glyphs[0] }];
    let images = [ImageInstance { rect_px: [4.0; 4], uv: [0.0; 4], sample_uv: [1.0; 4] }];
    let pane_fills = [QuadInstance::default()];
    let batches = FrameBatches {
        pane_fills: &pane_fills,
        quads: &quads,
        images: &images,
        glyphs: &glyphs,
        overlay_quads: &overlay_quads,
        overlay_glyphs: &overlay_glyphs,
    };
    assert!(std::ptr::eq(batches.pane_fills, pane_fills.as_slice()));
    assert!(std::ptr::eq(batches.quads, quads.as_slice()));
    assert!(std::ptr::eq(batches.images, images.as_slice()));
    assert!(std::ptr::eq(batches.glyphs, glyphs.as_slice()));
    assert!(std::ptr::eq(batches.overlay_quads, overlay_quads.as_slice()));
    assert!(std::ptr::eq(batches.overlay_glyphs, overlay_glyphs.as_slice()));
    let source = compact(include_str!("present.rs"));
    let order = "layers.batches.quads,layers.batches.images,layers.batches.glyphs,layers.batches.overlay_quads,layers.batches.overlay_glyphs,";
    assert_eq!(source.matches(order).count(), 2);
}

/// Every wgpu acquisition exit keeps its own typed reason; Suboptimal releases
/// its texture before recovery, while Validation stops rather than retries.
#[test]
fn surface_acquisition_wires_every_reason_and_drops_suboptimal_before_recovery() {
    let source = compact(include_str!("present.rs"));
    // The acquisition-failure test seam wraps the real acquire; every real status still maps here.
    assert!(source.contains(
        "letacquired=ifletSome(reason)=self.fault_surface_acquire.take(){Err(reason)}else{"
    ));
    let acquire = source_between(
        &source,
        "matchself.surface.get_current_texture(){",
        "lap(timing,\"surface_acquire\");",
    );
    for (status, reason) in [
        ("Timeout", "Timeout"),
        ("Occluded", "Occluded"),
        ("Outdated", "Outdated"),
        ("Lost", "SurfaceLost"),
    ] {
        assert!(
            acquire.contains(&format!(
                "wgpu::CurrentSurfaceTexture::{status}=>Err(SurfaceRetryReason::{reason})"
            )),
            "{status} lost its reason"
        );
    }
    assert!(acquire.contains("wgpu::CurrentSurfaceTexture::Suboptimal(frame)=>{drop(frame);Err(SurfaceRetryReason::Suboptimal)"));
    assert!(acquire.contains("wgpu::CurrentSurfaceTexture::Validation=>{self.device_errors.record_observed_validation(\"surfaceacquisitionvalidation\");returnOk(self.rendering_unavailable());"));
    let clear = acquire.find("self.last_frame_key=None;").unwrap();
    let recover = acquire.find("matchreason.recovery(){").unwrap();
    let finish = acquire.find("returnOk(self.finish_surface_retry(reason));").unwrap();
    assert!(clear < recover && recover < finish);
    assert!(acquire.contains(
        "SurfaceRecovery::Reconfigure=>{self.surface.configure(&self.device,&self.config);self.record_surface_request();}"
    ));
    assert!(acquire.contains("SurfaceRecovery::Recreate=>{self.surface=self.instance.create_surface(self.window.clone())?;self.surface.configure(&self.device,&self.config);self.record_surface_request();}"));
    assert!(!acquire.contains("finish_successful_frame") && !acquire.contains("queue.present("));
}

/// Stopped outcomes keep the parent report-once mapping: DeferStop still redraws
/// without consuming the report; Stop clears the key and consumes it exactly once.
#[test]
fn suspended_outcomes_keep_generation_gate_and_report_once_wiring() {
    let source = compact(include_str!("present.rs"));
    let retry =
        source_between(&source, "fnfinish_surface_retry(", "pub(super)fnrendering_unavailable(");
    assert!(retry.contains("SurfaceRetryDisposition::Retry=>{if!reason.app_owns_retry(){self.request_window_redraw();}PresentOutcome::SurfaceRetry(reason)}"));
    assert!(retry.contains("SurfaceRetryDisposition::DeferStop=>{self.request_window_redraw();PresentOutcome::RenderingUnavailable(self.suspended_context(false))}"));
    assert!(retry.contains("SurfaceRetryDisposition::Stop=>self.rendering_unavailable()"));
    let stop =
        source_between(&source, "pub(super)fnrendering_unavailable(", "fnsuspended_context(");
    assert!(stop.contains("self.last_frame_key=None;letreports_stop=!std::mem::replace(&mutself.device_stop_reported,true);PresentOutcome::RenderingUnavailable(self.suspended_context(reports_stop))"));
    assert!(source.contains("SuspendedContext{generation:self.device_errors.generation(),gate:self.device_errors.gate(),reports_stop,"));
    assert!(!stop.contains("request_redraw") && !stop.contains("finish_successful_frame"));
}

/// Cached reblits preserve their before/after device checks, fault timing, and
/// stopped early exit before the caller can request a focus-flash redraw.
#[test]
fn cached_reblit_checkpoint_order_and_stopped_early_exit_are_preserved() {
    let source = compact(include_str!("present.rs"));
    let reblit = source_between(&source, "fnreblit_software_frame(", "fnpresent_software_frame(");
    let prepare = source_between(
        &source,
        "pub(super)fnprepare_cached_present(",
        "pub(super)fnpresent_unchanged_frame(",
    );
    let eligible =
        prepare.find("self.software_render_degrade&&self.software_frame.is_some()").unwrap();
    let fault = prepare.find("std::mem::take(&mutself.fault_stop_before_cached_present)").unwrap();
    let before = prepare.find("returnSome(self.device_errors.gate());").unwrap();
    assert!(eligible < fault && fault < before);
    let count = reblit.find("self.present_calls=self.present_calls.saturating_add(1);").unwrap();
    let present =
        reblit.find("crate::software_windows::present_frame(frame,&self.window)?;").unwrap();
    let after =
        reblit.find("decide_frame_outcome(before,before,self.device_errors.gate())").unwrap();
    let check = reblit.find("if!outcome.acknowledges()").unwrap();
    let done = reblit.find("Ok(PresentOutcome::CachedReblit)").unwrap();
    assert!(count < present && present < after && after < check && check < done);
    // The admitted scope is transferred, not recreated or replaced by a gate reading.
    assert!(source.contains(
        "fnpresent_unchanged_frame(&mutself,before:DeviceGate,reblit_scope:GpuWorkScope,"
    ));
    assert!(source
        .contains("fnreblit_software_frame(&mutself,before:DeviceGate,reblit_scope:GpuWorkScope,"));
    assert!(source.contains("self.reblit_software_frame(before,reblit_scope)"));
    let core = compact(crate::core::CORE_SOURCE);
    // Assembly only decides the unchanged key; the reblit runs after the source is released.
    let decided = source_between(&core, "ifplan.unchanged{", "ifplan.mode==RenderMode::Noop{");
    assert!(
        decided.contains("returnOk(Assembled::Unchanged{focus_flash:pane_focus_flash_bucket!=0});")
    );
    assert!(!decided.contains("prepare_cached_present") && !decided.contains("enter_gpu_work"));
    let unchanged =
        source_between(&core, "Assembled::Unchanged{focus_flash}=>{", "Assembled::Noop(key)=>{");
    let prepare = unchanged.find("self.prepare_cached_present()").unwrap();
    let gate = unchanged.find("self.device_errors.enter_gpu_work(\"render.reblit\")").unwrap();
    let handoff = unchanged.find("self.present_unchanged_frame(before,reblit_scope)").unwrap();
    assert!(prepare < gate && gate < handoff);
    assert!(
        unchanged.contains("returnFrameOutcome::without_receipts(self.rendering_unavailable());")
    );
    // A stopped or failed reblit never requests the focus-flash redraw.
    let stopped = unchanged
        .find("PresentOutcome::RenderingUnavailable(_)|PresentOutcome::Failed(_)")
        .unwrap();
    assert!(stopped < unchanged.find("self.request_window_redraw();").unwrap());
}

/// Only the two app-owned retry reasons require the Result adapter's native request; atlas and recovered surfaces must not double-request.
#[test]
fn legacy_adapter_restores_only_timeout_and_occluded_retry_ownership() {
    for reason in REASONS {
        let app_owned =
            matches!(reason, SurfaceRetryReason::Timeout | SurfaceRetryReason::Occluded);
        assert_eq!(reason.app_owns_retry(), app_owned);
        assert_eq!(PresentOutcome::SurfaceRetry(reason).requires_legacy_redraw(), app_owned);
    }
    for outcome in [
        PresentOutcome::AtlasRetry,
        PresentOutcome::Presented,
        PresentOutcome::CachedReblit,
        PresentOutcome::Skipped(SkipReason::Unchanged),
        PresentOutcome::RenderingUnavailable(suspended(STOPPED[0], false)),
    ] {
        assert!(!outcome.requires_legacy_redraw());
    }
    let core = compact(crate::core::CORE_SOURCE);
    let adapter = source_between(&core, "pubfnrender(", "pubfnrender_with_outcome(");
    assert!(adapter.contains("letoutcome=self.render_with_outcome(&fonts,"));
    // The compatibility adapter prepares its frame's fonts before drawing it.
    let prepare =
        adapter.find("letfonts=self.begin_frame_fonts();").expect("adapter prepares fonts");
    assert!(prepare < adapter.find("letoutcome=self.render_with_outcome(").unwrap());
    assert!(adapter.contains("ifoutcome.requires_legacy_redraw(){self.request_window_redraw();}outcome.into_render_result()"));
    assert_eq!(adapter.matches("self.request_window_redraw()").count(), 1);
    let source = compact(include_str!("present.rs"));
    let finish =
        source_between(&source, "fnfinish_surface_retry(", "pubfnprobe_surface_availability(");
    assert!(finish.contains("SurfaceRetryDisposition::Retry=>{if!reason.app_owns_retry(){self.request_window_redraw();}PresentOutcome::SurfaceRetry(reason)}"));
    assert!(finish.contains("SurfaceRetryDisposition::DeferStop=>{self.request_window_redraw();PresentOutcome::RenderingUnavailable(self.suspended_context(false))}"));
    assert!(finish.contains("SurfaceRetryDisposition::Stop=>self.rendering_unavailable()"));
}

/// No surface result can override a stopped/destroy-requested gate; every recoverable non-success waits for the slow probe.
#[test]
fn surface_probe_classification_preserves_device_precedence_for_every_reason() {
    assert_eq!(surface_probe_result(None, USABLE), SurfaceAvailability::Available);
    for reason in REASONS {
        assert_eq!(surface_probe_result(Some(reason), USABLE), SurfaceAvailability::Retry);
    }
    for stopped in STOPPED {
        assert_eq!(surface_probe_result(None, stopped), SurfaceAvailability::Unavailable);
        for reason in REASONS {
            assert_eq!(
                surface_probe_result(Some(reason), stopped),
                SurfaceAvailability::Unavailable
            );
        }
    }
}

/// The real probe is macOS/Metal-only, gated, drops before configure, and cannot encode, submit, present, or acknowledge.
#[test]
fn surface_probe_native_calls_and_retained_key_invalidation_stay_inside_the_gate() {
    let source = compact(include_str!("present.rs"));
    assert!(source.contains("#[cfg(target_os=\"macos\")]pubfnprobe_surface_availability("));
    let probe = source_between(
        &source,
        "pubfnprobe_surface_availability(",
        "pub(super)fnrendering_unavailable(",
    );
    let gate = probe.find("self.device_errors.enter_gpu_work(\"surface.availability\")").unwrap();
    let metal = probe.find("self.adapter.get_info().backend!=wgpu::Backend::Metal").unwrap();
    let acquire = probe.find("self.surface.get_current_texture()").unwrap();
    let checked = probe.find("if!self.device_errors.gate().accepts_gpu_work()").unwrap();
    let recovery = probe.find("matchreason.recovery()").unwrap();
    let final_gate = probe.find("surface_probe_result(reason,self.device_errors.gate())").unwrap();
    let invalidate = probe.find("self.invalidate_retained_frame()").unwrap();
    assert!(
        gate < metal
            && metal < acquire
            && acquire < checked
            && checked < recovery
            && recovery < final_gate
            && final_gate < invalidate
    );
    assert!(probe.contains("CurrentSurfaceTexture::Success(frame)=>{drop(frame);None}"));
    assert!(probe.contains("CurrentSurfaceTexture::Suboptimal(frame)=>{drop(frame);Some(SurfaceRetryReason::Suboptimal)}"));
    assert!(probe.contains("SurfaceRecovery::Recreate=>{self.surface=self.instance.create_surface(self.window.clone())?;self.surface.configure(&self.device,&self.config);self.record_surface_request();}"));
    for forbidden in [
        "create_command_encoder",
        "queue.submit",
        "queue.present",
        ".sync(",
        "finish_successful_frame",
        "clear_dirty",
        "request_redraw(",
        ".poll(",
    ] {
        assert!(!probe.contains(forbidden), "probe performed {forbidden}");
    }
    let core = compact(crate::core::CORE_SOURCE);
    let invalidate = core.split_once("pubfninvalidate_retained_frame(").unwrap().1;
    let invalidate = &invalidate[..invalidate.find('}').expect("method body ends") + 1];
    assert!(invalidate.starts_with("&mutself){self.last_frame_key=None;}"));
    assert!(
        !invalidate.contains("self.device")
            && !invalidate.contains("self.queue")
            && !invalidate.contains("self.surface")
    );
}

/// A backend-occlusion fault uses the production retry exit after device admission and before upload/acquire.
#[test]
fn backend_occlusion_fault_seam_cannot_bypass_device_gate_or_touch_native_surface() {
    let core = compact(crate::core::CORE_SOURCE);
    let hook =
        source_between(&core, "pubfn__occlude_next_surface_acquire(", "pubfndevice_error_state(");
    assert!(hook.contains("self.fault_surface_occluded=true;self.invalidate_retained_frame();"));
    let source = compact(include_str!("present.rs"));
    let render = source_between(&source, "fnpresent_wgpu_frame(", "fnfinish_surface_retry(");
    let gate = render.find("self.device_errors.enter_gpu_work(\"render.upload\")").unwrap();
    let fault = render.find("std::mem::take(&mutself.fault_surface_occluded)").unwrap();
    let retry =
        render.find("returnOk(self.finish_surface_retry(SurfaceRetryReason::Occluded))").unwrap();
    let upload = render.find("self.image_upload.sync(").unwrap();
    let acquire = render.find("self.surface.get_current_texture()").unwrap();
    assert!(gate < fault && fault < retry && retry < upload && upload < acquire);
    assert!(render.contains(";ifstd::mem::take(&mutself.fault_surface_occluded)"));
}

/// Neither presenter reads a grid: both compose only the owned batches, so the frame's source can be
/// released before either runs.
#[test]
fn presenters_read_no_grid() {
    let source = include_str!("present.rs").replace("\r\n", "\n");
    for name in ["fn present_software_frame(", "fn present_wgpu_frame("] {
        let body = source.split_once(name).unwrap_or_else(|| panic!("missing {name}")).1;
        let end = ["\n    pub(super) fn ", "\n    fn ", "\n}\n"]
            .iter()
            .filter_map(|next| body.find(next))
            .min()
            .unwrap_or(body.len());
        assert!(!body[..end].contains("grid"), "{name} reads a grid");
    }
}

/// Never reserve an upload before acquisition, arm a completion before submission, or
/// register device work after a failed submit. Queue completion must be inside the live gate.
#[test]
fn upload_slots_follow_the_device_and_submission_boundary() {
    let source = include_str!("present.rs").replace("\r\n", "\n");
    let body = source.split_once("fn present_wgpu_frame(").unwrap().1;
    let mut rest = body.split_once("enter_gpu_work(\"render.upload\")").unwrap().1;
    for step in [
        "self.surface.get_current_texture()",
        "draw_retained_frame(",
        "self.queue.submit(",
        "if !decide_frame_outcome(",
        "self.queue.on_submitted_work_done(",
        "self.queue.present(frame)",
        "drop(frame_scope)",
    ] {
        rest = rest.split_once(step).unwrap_or_else(|| panic!("missing or misplaced {step}")).1;
    }
}

/// The acquisition-failure seam stands in for the surface at the acquire point: the armed reason is
/// taken after the atlas upload and instead of `get_current_texture`, so it is reached only after a
/// plan was assembled and fails that plan through the production `Err(reason)` branch, which clears
/// the frame key and recovers the surface as a real failure would.
#[test]
fn an_armed_acquire_failure_takes_the_production_retry_branch() {
    let source = include_str!("present.rs").replace("\r\n", "\n");
    let render = source.split_once("fn present_wgpu_frame(").unwrap().1;
    let render = &render[..render.find("\n    fn ").unwrap_or(render.len())];
    let upload = render.find("self.glyph_upload.sync(").unwrap();
    let fault = render.find("self.fault_surface_acquire.take()").expect("the seam is consumed");
    let acquire = render.find("self.surface.get_current_texture()").unwrap();
    let branch = render.find("Err(reason) => {").unwrap();
    let retained = render.find("draw_retained_frame(").unwrap();
    assert!(upload < fault && fault < acquire && acquire < branch && branch < retained);
}
