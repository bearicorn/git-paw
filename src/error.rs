//! Errors and exit codes.
//!
//! A command either returns an [`Exit`] (it ran: done, or stopped short) or a
//! [`PawError`] (it failed, or refused before doing anything). Both map to the
//! exit-code contract every command shares.

use std::fmt;

/// Exit codes, the same for every command.
pub mod code {
    /// Done.
    pub const DONE: i32 = 0;
    /// An error.
    pub const ERROR: i32 = 1;
    /// Nothing attempted: a refusal, a declined prompt, a removed command.
    pub const NOT_ATTEMPTED: i32 = 2;
    /// Ran but stopped short: a held branch, a failed check.
    pub const STOPPED_SHORT: i32 = 3;
}

/// How a command that ran ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    /// Everything asked for was done.
    Done,
    /// Nothing was attempted.
    NotAttempted,
    /// It ran, but something was held, skipped or failed.
    StoppedShort,
}

impl Exit {
    /// The process exit code.
    pub fn code(self) -> i32 {
        match self {
            Exit::Done => code::DONE,
            Exit::NotAttempted => code::NOT_ATTEMPTED,
            Exit::StoppedShort => code::STOPPED_SHORT,
        }
    }

    /// The worse of two outcomes, for a command made of several steps.
    #[must_use]
    pub fn worst(self, other: Exit) -> Exit {
        if self == Exit::StoppedShort || other == Exit::StoppedShort {
            Exit::StoppedShort
        } else if self == Exit::NotAttempted || other == Exit::NotAttempted {
            Exit::NotAttempted
        } else {
            Exit::Done
        }
    }
}

/// Why a command failed or refused. Every message says what to do next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PawError {
    /// Something failed (exit 1).
    Failed(String),
    /// The command refused before changing anything (exit 2).
    Refused(String),
    /// A signal stopped the command after it put back what it changed
    /// (exit 128 + the signal number).
    Interrupted(i32),
}

impl PawError {
    /// A failure with this message.
    pub fn failed(msg: impl Into<String>) -> Self {
        PawError::Failed(msg.into())
    }

    /// A refusal with this message.
    pub fn refused(msg: impl Into<String>) -> Self {
        PawError::Refused(msg.into())
    }

    /// The process exit code.
    pub fn code(&self) -> i32 {
        match self {
            PawError::Failed(_) => code::ERROR,
            PawError::Refused(_) => code::NOT_ATTEMPTED,
            PawError::Interrupted(sig) => 128 + sig,
        }
    }
}

impl fmt::Display for PawError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PawError::Failed(m) | PawError::Refused(m) => f.write_str(m),
            PawError::Interrupted(sig) => {
                write!(f, "stopped by signal {sig}; put back what it had rebased")
            }
        }
    }
}

impl std::error::Error for PawError {}

impl From<std::io::Error> for PawError {
    fn from(e: std::io::Error) -> Self {
        PawError::Failed(e.to_string())
    }
}

/// The result every fallible function in git-paw returns.
pub type Result<T> = std::result::Result<T, PawError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_codes_follow_the_contract() {
        assert_eq!(Exit::Done.code(), 0);
        assert_eq!(PawError::failed("x").code(), 1);
        assert_eq!(PawError::refused("x").code(), 2);
        assert_eq!(Exit::StoppedShort.code(), 3);
        assert_eq!(PawError::Interrupted(2).code(), 130);
        assert_eq!(PawError::Interrupted(15).code(), 143);
        assert_eq!(PawError::Interrupted(1).code(), 129);
    }

    #[test]
    fn worst_prefers_stopped_short_then_not_attempted() {
        assert_eq!(Exit::Done.worst(Exit::StoppedShort), Exit::StoppedShort);
        assert_eq!(Exit::NotAttempted.worst(Exit::Done), Exit::NotAttempted);
        assert_eq!(
            Exit::NotAttempted.worst(Exit::StoppedShort),
            Exit::StoppedShort
        );
        assert_eq!(Exit::Done.worst(Exit::Done), Exit::Done);
    }
}
