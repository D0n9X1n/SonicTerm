use super::*;

/// Build the master-side input writer for a freshly opened PTY. A writer's
/// destructor is part of the child's input stream, so one seam decides it per
/// platform: `portable-pty`'s Unix writer writes a newline and `VEOF` when
/// dropped, delivering input no source produced.
#[cfg(unix)]
pub(super) fn pty_writer(master: &dyn portable_pty::MasterPty) -> Result<Box<dyn Write + Send>> {
    Ok(Box::new(super::gather::WaitingWriter::of(master)?))
}

/// Build the master-side input writer for a freshly opened PTY. Non-Unix keeps
/// `portable-pty`'s writer, whose ConPTY destructor writes nothing.
#[cfg(not(unix))]
pub(super) fn pty_writer(master: &dyn portable_pty::MasterPty) -> Result<Box<dyn Write + Send>> {
    master.take_writer()
}

#[cfg(test)]
#[path = "pty_writer_file_tests.rs"]
mod pty_writer_file_tests;
