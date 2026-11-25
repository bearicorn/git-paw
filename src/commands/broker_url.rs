//! `git paw __broker-url` — the effective broker URL for a repository.
//!
//! The bundled helpers ask for it when neither `GIT_PAW_BROKER_URL` nor a
//! pinned `[broker] port` is set, so the per-repository default port is
//! computed in Rust only.

use std::path::Path;

use crate::commands::Output;
use crate::error::PawError;

/// The broker URL readers use for the repository containing `cwd`: the
/// session's recorded address, else the pinned port, else the
/// per-repository default. A config that will not load uses the defaults.
///
/// The caller prints it; this function writes only the config's warnings,
/// to `out`.
///
/// # Errors
/// Returns an error when `cwd` is not inside a git repository.
pub fn broker_url(cwd: &Path, out: &mut dyn Output) -> Result<String, PawError> {
    let repo_root = crate::git::validate_repo(cwd)?;
    let broker = crate::config::load_config(&repo_root, None)
        .map(|loaded| loaded.emit(out).broker)
        .unwrap_or_default();
    Ok(crate::session::effective_broker(&broker, &repo_root).url())
}
