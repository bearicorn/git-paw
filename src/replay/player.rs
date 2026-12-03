//! Playing a terminal recording back in the viewer's terminal.
//!
//! git-paw has no terminal emulator of its own: the viewer's terminal does
//! the emulation while a player writes the recorded output at its pace.

use std::path::Path;

use crate::command_runner::{CommandRunner, RealCommandRunner};
use crate::error::PawError;

/// Plays an asciinema v2 recording in the viewer's terminal.
pub trait CastPlayer {
    /// Plays `cast` until it ends.
    ///
    /// # Errors
    /// Returns [`PawError::ReplayError`] when no player can run or the
    /// player fails.
    fn play(&self, cast: &Path) -> Result<(), PawError>;
}

/// The `asciinema` CLI on `PATH`, run as `asciinema play <cast>` with the
/// terminal inherited and no shell.
#[derive(Debug)]
pub struct Asciinema<R: CommandRunner = RealCommandRunner> {
    runner: R,
}

impl<R: CommandRunner> Asciinema<R> {
    /// The player running `asciinema` through `runner`.
    pub fn with_runner(runner: R) -> Self {
        Self { runner }
    }
}

impl<R: CommandRunner> CastPlayer for Asciinema<R> {
    fn play(&self, cast: &Path) -> Result<(), PawError> {
        let exe = which::which("asciinema").map_err(|_| {
            PawError::ReplayError(format!(
                "asciinema is not installed, so the recording cannot be played here. \
                 Install asciinema (https://docs.asciinema.org/manual/cli/installation/), \
                 or play {} with any asciinema v2 player.",
                cast.display()
            ))
        })?;
        let cast_arg = cast.to_string_lossy();
        let status = self
            .runner
            .run_inheriting_stdio(&exe.to_string_lossy(), &["play", &cast_arg])
            .map_err(|e| PawError::ReplayError(format!("cannot run asciinema: {e}")))?;
        if status.success {
            return Ok(());
        }
        let code = status
            .code
            .map_or_else(|| "a signal".to_string(), |c| format!("status {c}"));
        Err(PawError::ReplayError(format!(
            "asciinema exited with {code} playing {}",
            cast.display()
        )))
    }
}

/// Test doubles.
#[cfg(test)]
pub mod fake {
    use std::cell::RefCell;
    use std::path::{Path, PathBuf};

    use super::CastPlayer;
    use crate::error::PawError;

    /// Records each recording it is asked to play; fails when told to.
    #[derive(Debug, Default)]
    pub struct FakePlayer {
        /// The recordings played, in order.
        pub played: RefCell<Vec<PathBuf>>,
        /// The error every play returns, when set.
        pub fails_with: Option<String>,
    }

    impl CastPlayer for FakePlayer {
        fn play(&self, cast: &Path) -> Result<(), PawError> {
            self.played.borrow_mut().push(cast.to_path_buf());
            match &self.fails_with {
                Some(message) => Err(PawError::ReplayError(message.clone())),
                None => Ok(()),
            }
        }
    }
}
