//! Whether git-paw may colour what it renders (`core-terminal-output`).
//!
//! One rule, from no-color.org: a `NO_COLOR` set to a non-empty value turns
//! colour off. The predicates here are pure — the caller reads the
//! environment once at startup and passes the value in — so every consumer
//! (the dashboard, the tmux session builder) is tested without touching the
//! process environment.

use std::ffi::OsStr;

/// The environment variable that turns colour off when non-empty.
pub const NO_COLOR: &str = "NO_COLOR";

/// Whether `no_color` (the value of `NO_COLOR`, if set) asks for no colour:
/// present and non-empty.
#[must_use]
pub fn no_color_requested(no_color: Option<&OsStr>) -> bool {
    no_color.is_some_and(|v| !v.is_empty())
}

/// Whether git-paw may emit colour: `NO_COLOR` is not requested and stdout is
/// a terminal.
#[must_use]
pub fn colour_enabled(no_color: Option<&OsStr>, stdout_is_tty: bool) -> bool {
    stdout_is_tty && !no_color_requested(no_color)
}

/// The `NO_COLOR` entry to copy into a launched session's environment, so the
/// processes git-paw starts inside the session (the dashboard among them) see
/// it too. `None` when `NO_COLOR` is not requested.
#[must_use]
pub fn no_color_session_entry(no_color: Option<&OsStr>) -> Option<(String, String)> {
    no_color_requested(no_color).then(|| {
        (
            NO_COLOR.to_string(),
            no_color.map_or_else(String::new, |v| v.to_string_lossy().into_owned()),
        )
    })
}

/// [`no_color_session_entry`] for git-paw's own environment at launch.
#[must_use]
pub fn launch_no_color_entry() -> Option<(String, String)> {
    no_color_session_entry(std::env::var_os(NO_COLOR).as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colour_is_enabled_only_on_a_terminal_without_no_color() {
        for (no_color, tty, expected) in [
            (None, true, true),
            (Some(""), true, true),
            (Some("1"), true, false),
            (Some("0"), true, false),
            (None, false, false),
            (Some(""), false, false),
            (Some("1"), false, false),
        ] {
            assert_eq!(
                colour_enabled(no_color.map(OsStr::new), tty),
                expected,
                "NO_COLOR={no_color:?} tty={tty}"
            );
        }
    }

    #[test]
    fn session_entry_copies_a_non_empty_no_color_only() {
        for (no_color, expected) in [
            (None, None),
            (Some(""), None),
            (Some("1"), Some(("NO_COLOR".to_string(), "1".to_string()))),
            (
                Some("yes"),
                Some(("NO_COLOR".to_string(), "yes".to_string())),
            ),
        ] {
            assert_eq!(
                no_color_session_entry(no_color.map(OsStr::new)),
                expected,
                "NO_COLOR={no_color:?}"
            );
        }
    }
}
