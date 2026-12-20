//! Opt-in retained-pixel proof. AppKit needs the process main thread, not a libtest worker.

#![warn(clippy::min_ident_chars)]

#[cfg(target_os = "macos")]
#[path = "native_projected_frame/macos.rs"]
mod macos;
#[cfg(target_os = "macos")]
#[path = "support/projected_idle_resize.rs"]
mod projected_idle_resize;

fn main() -> anyhow::Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    // Cargo may supply filters, --list, --ignored, --nocapture or a test-thread count.
    // None is permission to open a native window.
    if !args.iter().any(|arg| arg == "--run" || arg.as_encoded_bytes().starts_with(b"--run=")) {
        println!("NOT_EXERCISED: pass --run <fresh absolute scratch directory> on macOS");
        return Ok(());
    }
    anyhow::ensure!(args.len() == 2 && args[0] == "--run", "expected --run <fresh scratch>");
    #[cfg(target_os = "macos")]
    {
        macos::run(std::path::Path::new(&args[1]))
    }
    #[cfg(not(target_os = "macos"))]
    {
        anyhow::bail!("BLOCKED: native projected frames require macOS and hardware Metal")
    }
}
