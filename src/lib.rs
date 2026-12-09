//! git-paw — Parallel AI Worktrees.
//!
//! Orchestrates multiple AI coding CLI sessions across git worktrees
//! from a single terminal using tmux.
//!
//! # The library API is internal
//!
//! git-paw ships as a binary. This library target exists only to serve that
//! binary and the integration tests in `tests/` — it is **not** a stable
//! dependency surface, and it is **not** covered by semver. Every `pub` item
//! below may change or disappear in any release, including patch releases.
//! Depend on the `git-paw` CLI, not on this crate as a library.

#![warn(missing_docs)]
// `core-project-conventions`: no `unwrap()`/`expect()` in non-test code.
// `clippy.toml` exempts `#[cfg(test)]` code; `just lint`'s `-D warnings`
// turns a violation into a hard failure.
#![warn(clippy::unwrap_used, clippy::expect_used)]

/// Default boot-prompt settle delay (ms) before the submit `Enter`, used
/// for any CLI without a `[clis.<name>].submit_delay_ms` override.
///
/// At launch git-paw injects the boot block, waits this long for a
/// paste-aware CLI to settle the (often large) paste, then sends `Enter`
/// separately. A same-call trailing `Enter` does not reliably submit a
/// large paste on some CLIs (W15-1, 2026-05-31 dogfood); the split +
/// settle does. The value is intentionally CLI-agnostic — per-CLI tuning
/// lives in config (`[clis.<name>].submit_delay_ms`), not a hardcoded
/// CLI-name table.
pub const DEFAULT_SUBMIT_DELAY_MS: u64 = 1500;

pub mod agent_cli;
pub mod agents;
pub mod broker;
pub mod cli;
pub mod cli_setup;
pub mod command_runner;
pub mod commands;
pub mod config;
pub mod coordination;
pub mod dashboard;
pub mod delegate;
pub mod deprecation;
pub mod detect;
pub mod dirs;
pub mod doctor;
pub mod domain;
pub mod error;
pub mod freeze;
pub mod git;
pub mod init;
pub mod interactive;
pub mod live_cli;
pub mod lock;
pub mod logging;
pub mod mcp;
pub mod opsx;
pub mod output;
pub mod random;
pub mod replay;
pub mod selftest;
pub mod session;
mod skill_frontmatter;
pub mod skills;
/// The production-code filter shared with the integration-test source audits.
#[cfg(test)]
#[path = "../tests/helpers/source_scan.rs"]
pub(crate) mod source_scan;
pub mod specs;
mod static_regex;
pub mod supervisor;
pub mod surface;
pub mod surface_reading;
pub mod task_prompts;
pub mod terminal;
pub mod terminal_env;
#[cfg(test)]
mod test_support;
pub mod tmux;
pub mod usage;
pub mod worker;
pub mod worktree_provision;
