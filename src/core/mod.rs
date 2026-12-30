//! The pure core: every decision as a function over data. Nothing here
//! touches files, processes, git or the clock; `tests/architecture.rs` fails
//! the build if it does.

pub mod forecast;
pub mod land;
pub mod own;
pub mod provision;
pub mod requests;
pub mod ticks;
pub mod verify;
