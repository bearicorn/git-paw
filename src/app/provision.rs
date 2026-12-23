//! `git paw provision`.

use crate::cli::output::Output;
use crate::error::{Exit, PawError, Result};

/// Runs the command.
pub fn run(_args: &impl std::fmt::Debug, _out: &mut Output) -> Result<Exit> {
    Err(PawError::failed("not built yet"))
}
