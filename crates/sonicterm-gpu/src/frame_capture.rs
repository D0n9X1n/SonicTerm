//! A one-shot capture follows a fresh presentation. The renderer owns the map buffer;
//! the callback publishes only its status, never a borrowed texture or a mapped pointer.

use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use super::{
    padded_readback_row_bytes, DeviceErrorState, GpuRenderer, PaneLayoutSnapshot, PresentOutcome,
};

const TIMEOUT: Duration = Duration::from_secs(2);
const MAP_TICK: Duration = Duration::from_millis(10);

/// Why no fresh pixels could be returned for this capture.
#[derive(Debug, PartialEq, Eq)]
pub enum CaptureError {
    /// Another capture already owns this window.
    Busy,
    /// The deadline expired or the device cannot complete the copy.
    Unavailable,
    /// The requested pane has no visible rectangle on the presented frame.
    NotVisible,
}

#[derive(Debug, PartialEq, Eq)]
struct CapturePlan {
    rebuild: bool,
    full: bool,
}

/// Owned, tightly packed, top-down pixels from one presented frame or pane, still in the renderer's
/// BGRA order: a capture is taken on the event loop, and the caller's worker converts it.
#[derive(Debug, PartialEq, Eq)]
pub struct CapturedFrame {
    /// Physical width in pixels.
    pub width: u32,
    /// Physical height in pixels.
    pub height: u32,
    /// Four bytes per pixel, with no row padding.
    pub bgra: Vec<u8>,
}

impl CapturedFrame {
    /// The same pixels as RGBA, reordered in place.
    #[must_use]
    pub fn into_rgba(mut self) -> Vec<u8> {
        for pixel in self.bgra.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        self.bgra
    }
}

type CaptureResult = Result<CapturedFrame, CaptureError>;

#[derive(Default)]
pub(super) struct FrameCapture {
    pending: Option<Pending>,
}

struct Pending {
    pane: Option<u64>,
    expires: Instant,
    stage: Stage,
}

enum Stage {
    Waiting,
    Mapping {
        buffer: wgpu::Buffer,
        mapped: Arc<OnceLock<bool>>,
        wake: Instant,
        width: u32,
        height: u32,
        stride: usize,
    },
    Ready(CaptureResult),
}

impl FrameCapture {
    fn request_capture(
        &mut self,
        pane: Option<u64>,
        now: Instant,
        copyable: bool,
        trimmed: bool,
    ) -> Result<CapturePlan, CaptureError> {
        if self.pending.is_some() {
            // When: pending owns a request, a second caller cannot replace its target or deadline.
            return Err(CaptureError::Busy);
        }
        self.pending = Some(Pending { pane, expires: now + TIMEOUT, stage: Stage::Waiting });
        Ok(CapturePlan { rebuild: !copyable || trimmed, full: true })
    }

    fn deadline(&self) -> Option<Instant> {
        let pending = self.pending.as_ref()?;
        Some(match pending.stage {
            Stage::Waiting => pending.expires,
            Stage::Mapping { wake, .. } => wake.min(pending.expires),
            Stage::Ready(_) => pending.expires - TIMEOUT,
        })
    }

    // Copy only the authorized rectangle. Later redraws, resizes or tab changes cannot
    // change which coordinates were used to crop this presentation.
    fn presented_gpu(
        &mut self,
        outcome: &PresentOutcome,
        layout: &[PaneLayoutSnapshot],
        errors: &DeviceErrorState,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        texture: &wgpu::Texture,
    ) {
        let Some(pending) = self.awaiting(outcome) else {
            // When: no waiting request owns this outcome, avoid all GPU work.
            return;
        };
        let Some(_scope) = errors.enter_gpu_work("capture.copy") else {
            // When: enter_gpu_work refuses the copy, no buffer can complete this request.
            pending.stage = Stage::Ready(Err(CaptureError::Unavailable));
            return;
        };
        if !texture.usage().contains(wgpu::TextureUsages::COPY_SRC) {
            // When: texture lacks COPY_SRC, fail this capture before an invalid copy can stop the shared device.
            pending.stage = Stage::Ready(Err(CaptureError::Unavailable));
            return;
        }
        let Ok((left, top, width, height)) =
            crop(texture.width(), texture.height(), pending.pane, layout)
        else {
            // When: the pane is absent from this layout, never substitute the whole texture.
            pending.stage = Stage::Ready(Err(CaptureError::NotVisible));
            return;
        };
        let stride = padded_readback_row_bytes(width);
        let size = u64::from(stride) * u64::from(height);
        if size > device.limits().max_buffer_size {
            // When: size exceeds the device limit, refuse before creating an invalid buffer.
            pending.stage = Stage::Ready(Err(CaptureError::Unavailable));
            return;
        }
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("sonic-capture"),
            size,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        let mut source = texture.as_image_copy();
        source.origin = wgpu::Origin3d { x: left, y: top, z: 0 };
        encoder.copy_texture_to_buffer(
            source,
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(stride),
                    rows_per_image: Some(height),
                },
            },
            wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        );
        queue.submit([encoder.finish()]);
        let mapped = Arc::new(OnceLock::new());
        let done = Arc::clone(&mapped);
        buffer.slice(..).map_async(wgpu::MapMode::Read, move |result| {
            let _ = done.set(result.is_ok());
        });
        pending.stage = Stage::Mapping {
            buffer,
            mapped,
            wake: Instant::now() + MAP_TICK,
            width,
            height,
            stride: stride as usize,
        };
    }

    fn awaiting(&mut self, outcome: &PresentOutcome) -> Option<&mut Pending> {
        self.pending.as_mut().filter(|pending| {
            matches!(pending.stage, Stage::Waiting) && matches!(outcome, PresentOutcome::Presented)
        })
    }

    #[cfg(any(windows, test))]
    fn presented_software(
        &mut self,
        outcome: &PresentOutcome,
        layout: &[PaneLayoutSnapshot],
        width: u32,
        height: u32,
        bgra: &[u8],
    ) {
        if let Some(pending) = self.awaiting(outcome) {
            // The software frame is reused by the next blit; take the owned crop now.
            pending.stage = Stage::Ready(packed_frame(
                bgra,
                width,
                height,
                width as usize * 4,
                pending.pane,
                layout,
            ));
        }
    }

    fn tick(
        &mut self,
        now: Instant,
        errors: &DeviceErrorState,
        queue: Option<&wgpu::Queue>,
    ) -> Option<CaptureResult> {
        let mut pending = self.pending.take()?;
        if now >= pending.expires || !errors.accepts_gpu_work() {
            // When: pending expires or the device stops, dropping the slot detaches any late callback.
            return Some(Err(CaptureError::Unavailable));
        }
        if let Stage::Ready(result) = pending.stage {
            // When: the stage is Ready, return its owned pixels without resubmission.
            return Some(result);
        }
        if let Stage::Mapping { wake, buffer, mapped, width, height, stride } = &mut pending.stage {
            // When: pending is Mapping, only the bounded wake can advance its callback.
            if now >= *wake {
                // When: now reaches the wake, drive callbacks even if the window skips all draws.
                let Some(_scope) = errors.enter_gpu_work("capture.tick") else {
                    // When: enter_gpu_work refuses, drop the pending map without issuing another submission.
                    return Some(Err(CaptureError::Unavailable));
                };
                let Some(queue) = queue else {
                    // When: a GPU map has no queue, it cannot be driven by this presenter.
                    return Some(Err(CaptureError::Unavailable));
                };
                queue.submit([]);
                *wake = now + MAP_TICK;
                if let Some(success) = mapped.get() {
                    // When: mapped has a callback result, never use its bytes until success is confirmed.
                    if !*success || !errors.accepts_gpu_work() {
                        // When: success is false or the device stopped, the mapped memory cannot be read.
                        return Some(Err(CaptureError::Unavailable));
                    }
                    let Ok(view) = buffer.slice(..).get_mapped_range() else {
                        // When: get_mapped_range refuses access, do not deliver incomplete pixels.
                        return Some(Err(CaptureError::Unavailable));
                    };
                    let result = packed_frame(&view, *width, *height, *stride, None, &[]);
                    drop(view);
                    buffer.unmap();
                    return Some(result);
                }
            }
        }
        self.pending = Some(pending);
        None
    }
}

// The layout's logical-named fields already hold physical pixels. Round inward at
// fractional boundaries so a pane crop cannot include a neighboring pane's pixels.
fn crop(
    width: u32,
    height: u32,
    pane: Option<u64>,
    layout: &[PaneLayoutSnapshot],
) -> Result<(u32, u32, u32, u32), CaptureError> {
    let Some(id) = pane else {
        // When: no pane was selected, the caller authorized the whole window.
        return Ok((0, 0, width, height));
    };
    let rect = layout.iter().find(|rect| rect.id == id).ok_or(CaptureError::NotVisible)?;
    let left = rect.origin_x_logical.ceil() as u32;
    let top = rect.origin_y_logical.ceil() as u32;
    let right = ((rect.origin_x_logical + rect.w_logical).floor() as u32).min(width);
    let bottom = ((rect.origin_y_logical + rect.h_logical).floor() as u32).min(height);
    if right <= left || bottom <= top {
        // When: right or bottom leaves no area after clipping, the pane has no capturable pixels.
        return Err(CaptureError::NotVisible);
    }
    Ok((left, top, right - left, bottom - top))
}

fn packed_frame(
    bgra: &[u8],
    width: u32,
    height: u32,
    stride: usize,
    pane: Option<u64>,
    layout: &[PaneLayoutSnapshot],
) -> CaptureResult {
    if width == 0
        || height == 0
        || stride < width as usize * 4
        || bgra.len() / stride < height as usize
    {
        // When: stride or storage cannot cover the frame, never read a partial row.
        return Err(CaptureError::Unavailable);
    }
    let (left, top, width, height) = crop(width, height, pane, layout)?;
    let start = left as usize * 4;
    let end = start + width as usize * 4;
    let mut packed = Vec::with_capacity((end - start) * height as usize);
    for row in bgra.chunks_exact(stride).skip(top as usize).take(height as usize) {
        packed.extend_from_slice(&row[start..end]);
    }
    Ok(CapturedFrame { width, height, bgra: packed })
}

impl GpuRenderer {
    /// Reserve this window's next full frame and enable copyable GPU textures on demand.
    pub fn request_capture(&mut self, pane: Option<u64>, now: Instant) -> Result<(), CaptureError> {
        let Some(_scope) = self.device_errors.enter_gpu_work("capture.request") else {
            // When: enter_gpu_work refuses, the caller cannot receive a fresh presentation.
            return Err(CaptureError::Unavailable);
        };
        let plan = self.frame_capture.request_capture(
            pane,
            now,
            self.retained_frame_readback,
            self.frame_texture_trimmed,
        )?;
        if plan.rebuild && !self.uses_windows_software_presenter() {
            // The surface must support readback even after restoring a trimmed texture.
            self.retained_frame_readback = true;
            self.rebuild_frame_texture();
        }
        if plan.full {
            self.invalidate_retained_frame();
        }
        Ok(())
    }

    pub(super) fn capture_presented(&mut self) {
        if self.frame_capture.pending.is_none() {
            // When: no pending capture exists the ordinary presenter has no readback work.
            return;
        }
        let Some(_scope) = self.device_errors.enter_gpu_work("capture.presented") else {
            // When: enter_gpu_work refuses, the next tick reports device loss without any copy.
            return;
        };
        #[cfg(windows)]
        if self.uses_windows_software_presenter() {
            // When: uses_windows_software_presenter is true, the retained GPU texture is only a placeholder.
            if let Some(frame) = self.software_frame.as_ref() {
                let frame = frame.bgra_frame();
                self.frame_capture.presented_software(
                    &PresentOutcome::Presented,
                    &self.last_pane_layout,
                    frame.width(),
                    frame.height(),
                    frame.pixels(),
                );
            }
            return;
        }
        self.frame_capture.presented_gpu(
            &PresentOutcome::Presented,
            &self.last_pane_layout,
            &self.device_errors,
            &self.device,
            &self.queue,
            &self.frame_texture,
        );
    }

    /// Next bounded callback wake, or the deadline for a window that has not presented.
    pub fn capture_deadline(&self) -> Option<Instant> {
        self.frame_capture.deadline()
    }

    /// Drive a due map without polling or drawing, returning each terminal result once.
    pub fn capture_tick(&mut self, now: Instant) -> Option<CaptureResult> {
        let Some(_scope) = self.device_errors.enter_gpu_work("capture.service") else {
            // When: enter_gpu_work refuses service, abandon the buffer without another submission.
            self.cancel_capture();
            return Some(Err(CaptureError::Unavailable));
        };
        self.frame_capture.tick(now, &self.device_errors, Some(&self.queue))
    }

    /// Abandon a disconnected or revoked caller; a late callback has no route to a new slot.
    pub fn cancel_capture(&mut self) {
        self.frame_capture.pending = None;
    }
}

#[cfg(test)]
#[path = "frame_capture_tests.rs"]
mod frame_capture_tests;
