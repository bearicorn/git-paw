//! git-paw: land the branches any agent built.
//!
//! A pure core (`core`) behind four ports (`ports`), with use cases in `app`,
//! adapters in `adapters`, the config in `config` and the command line in
//! `cli`. The design is described in `docs/src/architecture.md`.

pub mod adapters;
pub mod app;
pub mod cli;
pub mod config;
pub mod core;
pub mod error;
pub mod ports;
pub mod util;
