//! `git paw __record` — writes a surface's output stream to an asciinema v2
//! recording (see [`crate::logging::cast`]).
//!
//! The terminal backend pipes each coding agent's surface into this command
//! for the session's lifetime. It writes only the path it is given and never
//! talks to the broker or the network.

use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

use crate::error::PawError;
use crate::logging::cast::{Encoder, Existing, Header, existing};
use crate::logging::private::{RECORD_FILE_MODE, is_symlink};

/// Bytes read from the stream at a time.
const READ_SIZE: usize = 64 * 1024;

fn io_error(what: &str, path: &Path, e: &std::io::Error) -> PawError {
    PawError::SessionError(format!("failed to {what} {}: {e}", path.display()))
}

/// Records `input` until it ends into `path`, for a `cols` × `rows` surface.
///
/// A new or empty `path` gets a header first. An existing recording is
/// appended to, timed from its own header, with a resize event first when
/// the size changed. Every event line is written as it is made, so a killed
/// recorder loses at most the line it was writing.
///
/// # Errors
/// Returns [`PawError::SessionError`] without writing when `path` is a
/// symbolic link or holds something other than a recording, and when it
/// cannot be read, opened or written.
pub fn record(path: &Path, cols: u16, rows: u16, input: &mut dyn Read) -> Result<(), PawError> {
    if is_symlink(path) {
        return Err(PawError::SessionError(format!(
            "refusing to record through the symbolic link {}",
            path.display()
        )));
    }
    let contents = match std::fs::read(path) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(io_error("read", path, &e)),
    };
    let started = Instant::now();
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default();

    let mut lines = Vec::new();
    let (mut encoder, offset) = match existing(&contents) {
        Existing::Corrupt => {
            return Err(PawError::SessionError(format!(
                "{} is not an asciinema v2 recording; leaving it unchanged",
                path.display()
            )));
        }
        Existing::Fresh => {
            lines.push(Header::new(cols, rows, now.as_secs()).encode());
            (
                Encoder::default(),
                Duration::from_nanos(now.subsec_nanos().into()),
            )
        }
        Existing::Continue { header, last } => {
            let offset = now.saturating_sub(Duration::from_secs(header.timestamp));
            let mut encoder = Encoder::after(last);
            if (header.width, header.height) != (cols, rows) {
                lines.push(encoder.resize(cols, rows, offset));
            }
            (encoder, offset)
        }
    };

    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .create(true)
        .mode(RECORD_FILE_MODE)
        .open(path)
        .map_err(|e| io_error("open", path, &e))?;
    let mut write = |line: &str| {
        file.write_all(format!("{line}\n").as_bytes())
            .map_err(|e| io_error("write", path, &e))
    };
    for line in &lines {
        write(line)?;
    }

    let mut buf = vec![0u8; READ_SIZE];
    loop {
        let n = match input.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => {
                return Err(PawError::SessionError(format!(
                    "failed to read output: {e}"
                )));
            }
        };
        if let Some(line) = encoder.output(&buf[..n], offset + started.elapsed()) {
            write(&line)?;
        }
    }
    if let Some(line) = encoder.finish(offset + started.elapsed()) {
        write(&line)?;
    }
    Ok(())
}
