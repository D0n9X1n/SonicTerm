//! A device for windows the CPU draws on a Windows host without a GPU.
//!
//! The software presenter composes each frame in memory and hands it to GDI, so no texture, shader
//! or swapchain of its device is ever read. Without a GPU, Direct3D would still load its software
//! rasterizer, compile every shader and commit tens of megabytes for them, and a window would wait
//! for all of it. Such a window gets wgpu's no-op device instead: every object the renderer keeps
//! exists and is validated, and nothing stands behind it.
//!
//! Leaving the software presenter needs a real device. The renderer then retires this one, and the
//! App's device recovery negotiates its replacement like any other.

use super::*;

/// Whether windows in `mode` are drawn by the CPU here with no use for a real device.
///
/// A named `WGPU_BACKEND` asks for that backend, and a query that fails leaves the choice to wgpu.
pub(super) fn cpu_draws_alone(mode: SoftwareRenderMode) -> bool {
    cfg!(target_os = "windows")
        && mode != SoftwareRenderMode::Off
        && std::env::var_os("WGPU_BACKEND").is_none()
        && !has_hardware_adapter().unwrap_or(true)
}

/// Whether Windows lists an adapter that is not one of its own software rasterizers.
#[cfg(target_os = "windows")]
fn has_hardware_adapter() -> windows::core::Result<bool> {
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIFactory1, DXGI_ERROR_NOT_FOUND};
    let factory: IDXGIFactory1 =
        // SAFETY: the call has no arguments and returns an owned interface.
        unsafe { CreateDXGIFactory1() }?;
    for index in 0.. {
        let listed =
            // SAFETY: `factory` is live, and an index past the last adapter is a normal error.
            unsafe { factory.EnumAdapters1(index) };
        if listed.as_ref().is_err_and(|error| error.code() == DXGI_ERROR_NOT_FOUND) {
            // When: `listed` is DXGI_ERROR_NOT_FOUND, every adapter was read.
            break;
        }
        let adapter = listed?;
        let description =
            // SAFETY: `adapter` is live, and the description is returned by value.
            unsafe { adapter.GetDesc1() }?;
        let named = String::from_utf16_lossy(&description.Description);
        if !is_software_adapter(description.Flags, named.trim_end_matches('\0')) {
            // When: is_software_adapter is false, a real device can draw.
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether a DXGI adapter with these `flags` and `name` draws on the CPU. A display that Windows'
/// own rasterizer drives is listed without the software flag, so its name counts too.
#[cfg_attr(not(target_os = "windows"), allow(dead_code, reason = "only Windows lists adapters"))]
fn is_software_adapter(flags: u32, name: &str) -> bool {
    const DXGI_ADAPTER_FLAG_SOFTWARE: u32 = 2;
    flags & DXGI_ADAPTER_FLAG_SOFTWARE != 0
        || device_policy::software_rendering_from(name, wgpu::DeviceType::Other)
}

#[cfg(not(target_os = "windows"))]
fn has_hardware_adapter() -> Result<bool> {
    Ok(true)
}

/// An instance whose only adapter is the no-op one.
pub(super) fn cpu_instance() -> Instance {
    let mut descriptor = InstanceDescriptor::new_without_display_handle();
    descriptor.backends = wgpu::Backends::NOOP;
    descriptor.backend_options.noop.enable = true;
    Instance::new(descriptor)
}

/// The adapter of a [`cpu_instance`], which supports no surface and so cannot be asked for one.
pub(super) async fn cpu_adapter(instance: &Instance) -> Option<wgpu::Adapter> {
    instance.enumerate_adapters(wgpu::Backends::NOOP).await.pop()
}

/// Whether `adapter` has no real device behind it.
pub(super) fn is_cpu_adapter(adapter: &wgpu::Adapter) -> bool {
    adapter.get_info().backend == wgpu::Backend::Noop
}

/// Refuse to draw through `adapter` when nothing behind it draws and the window is not `degraded`
/// to the CPU: the mode can change between a device request and the window that gets its result.
pub(super) fn check_presenter(adapter: &wgpu::Adapter, degraded: bool) -> Result<()> {
    if is_cpu_adapter(adapter) && !degraded {
        // When: is_cpu_adapter holds without degraded, the window would stay blank.
        return Err(anyhow!(
            "this window needs a graphics device, and the one offered draws nothing"
        ));
    }
    Ok(())
}

impl GpuRenderer {
    /// Retire a no-op device that can no longer draw this window, so that recovery replaces it.
    /// Every window shares the device, so only the first call does anything.
    pub(super) fn retire_cpu_device(&self) {
        if !is_cpu_adapter(&self.adapter) {
            // When: is_cpu_adapter is false, the device can draw this window already.
            return;
        }
        if let Some(_scope) = self.device_errors.enter_gpu_work("cpu_device.retire") {
            // Admitted, so no other window has retired the shared device yet.
            tracing::info!(
                generation = self.device_errors.generation(),
                "windows leave CPU drawing; requesting a graphics device"
            );
            crate::device_errors::destroy_and_await_loss(&self.device, &self.device_errors);
        }
    }
}

#[cfg(test)]
#[path = "cpu_device_tests.rs"]
mod cpu_device_tests;
