//! Shared support for in-crate tests that start a real tmux session.

use std::path::{Path, PathBuf};

/// Name prefix of every test socket directory under [`socket_base`].
const TMUX_DIR_PREFIX: &str = "git-paw-tmux-";

/// `/tmp` when it is a writable directory, else [`std::env::temp_dir`]: the
/// base `scripts/test-runner.sh` and `tests/helpers::socket_base` use.
fn socket_base() -> PathBuf {
    let tmp = Path::new("/tmp");
    if tmp.is_dir() && tempfile::tempfile_in(tmp).is_ok() {
        tmp.to_path_buf()
    } else {
        std::env::temp_dir()
    }
}

/// Panics unless this process is isolated from the user's tmux server: `TMUX`
/// unset or empty, and `TMUX_TMPDIR` naming a test socket directory under
/// [`socket_base`]. `cargo test` runs the unit-test binary through
/// `scripts/test-runner.sh`, which sets both. Call before starting tmux.
pub(crate) fn assert_isolated() {
    let tmux = std::env::var_os("TMUX").unwrap_or_default();
    let tmpdir = std::env::var_os("TMUX_TMPDIR").map(PathBuf::from);
    let in_test_dir = tmpdir.as_deref().is_some_and(|dir| {
        dir.parent() == Some(socket_base().as_path())
            && dir
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(TMUX_DIR_PREFIX))
    });
    assert!(
        tmux.is_empty() && in_test_dir,
        "this test process is not isolated from your tmux server (TMUX={}).\n\
         Run tests with `cargo test`: the repository's test runner isolates them.\n\
         To run a test binary by hand:\n  \
         env -u TMUX -u TMUX_PANE TMUX_TMPDIR=\"$(mktemp -d /tmp/git-paw-tmux-XXXXXX)\" <binary>",
        tmux.to_string_lossy()
    );
}
