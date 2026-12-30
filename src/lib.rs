//! git-paw: land the branches any agent built.
//!
//! A pure core (`core`) behind six ports (`ports`), with use cases in `app`,
//! adapters in `adapters`, the config in `config` and the command line in
//! `cli`. The design is described in `docs/src/architecture.md`.

#![warn(clippy::unwrap_used, clippy::expect_used)]

pub mod adapters;
pub mod app;
pub mod args;
pub mod cli;
pub mod config;
pub mod core;
pub mod error;
pub mod output;
pub mod ports;
#[cfg(test)]
pub mod testing;
pub mod util;
