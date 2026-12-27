use super::*;

/// Build the master-side input writer for a freshly opened PTY. A writer's
/// destructor is part of the child's input stream, so one seam decides it per
/// platform: `portable-pty`'s Unix writer writes a newline and `VEOF` when
/// dropped, delivering input no source produced.
#[cfg(unix)]
pub(super) fn pty_writer(master: &dyn portable_pty::MasterPty) -> Result<InputWriter> {
    let writer = super::gather::WaitingWriter::of(master)?;
    Ok(InputWriter { write_now: writer.write_now(), writer: Box::new(writer) })
}

/// Build the master-side input writer for a freshly opened PTY. The console's input is a pipe,
/// whose end writes nothing when it closes.
#[cfg(windows)]
pub(super) fn pty_writer(master: &dyn portable_pty::MasterPty) -> Result<InputWriter> {
    master
        .downcast_ref::<super::pty_console::ConsoleMaster>()
        .ok_or_else(|| anyhow::anyhow!("the pane has another console"))?
        .input_writer()
}

/// A PTY's input for the writer thread, and the way a reply can use it without that thread.
pub(super) struct InputWriter {
    pub(super) writer: Box<dyn Write + Send>,
    /// Shares the writer's own handle, and must be dropped no later than it.
    pub(super) write_now: crate::reply_spool::WriteNow,
}

#[cfg(test)]
#[path = "pty_writer_file_tests.rs"]
mod pty_writer_file_tests;
