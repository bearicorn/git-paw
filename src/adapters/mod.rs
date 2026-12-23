//! Implementations of the four ports: system git, Unix processes, JSON state
//! files and the system clock.

pub mod clock_sys;
pub mod git_cli;
pub mod procs_unix;
pub mod store_fs;
