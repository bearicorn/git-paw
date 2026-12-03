//! `safe-process-invocation` "Paths interpolated into shell contexts are
//! quoted", against a real tmux server: the `pipe-pane` recorder command
//! reaches the built `git paw __record` and writes the exact capture path,
//! whatever spaces, quotes or tmux format characters the paths hold.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use git_paw::tmux::{PaneSpec, TmuxSessionBuilder};
use serial_test::serial;
use tempfile::TempDir;

mod helpers;
use helpers::tmux_test_env;

fn tmux_available() -> bool {
    std::process::Command::new("tmux")
        .arg("-V")
        .output()
        .is_ok_and(|o| o.status.success())
}

/// Starts a one-pane session recording through `exe` into `log`, types
/// `echo <marker>` into it, and returns the recording once it holds the
/// marker or the budget runs out.
fn record_marker(exe: &Path, log: &Path, marker: &str) -> String {
    let env = tmux_test_env();
    let _guard = env.apply_to_process();
    let mut session = TmuxSessionBuilder::new("recorder-quoting")
        .add_pane(PaneSpec {
            branch: "main".to_owned(),
            worktree: "/tmp".to_owned(),
            cli_command: "true".to_owned(),
            ..Default::default()
        })
        .build()
        .expect("build session");
    let target = format!("{}:0.0", session.name);
    session.pipe_pane(&target, exe, log);
    session.execute().expect("session with pipe-pane executes");

    let mut send = std::process::Command::new("tmux");
    send.args([
        "send-keys",
        "-t",
        &target,
        &format!("echo {marker}"),
        "Enter",
    ]);
    env.apply(&mut send);
    assert!(send.status().expect("send marker").success());

    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let recorded = std::fs::read_to_string(log).unwrap_or_default();
        if recorded.contains(marker) || Instant::now() >= deadline {
            return recorded;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn built_binary() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_git-paw"))
}

/// The header and the output a recording holds.
fn header_and_output(recorded: &str) -> (serde_json::Value, String) {
    let mut lines = recorded.lines();
    let header = serde_json::from_str(lines.next().unwrap_or_default()).expect("header line");
    let output = git_paw::logging::cast::output_data(recorded);
    (header, output)
}

#[test]
#[serial]
fn recorder_writes_through_spaced_quoted_and_format_character_paths() {
    if !tmux_available() {
        eprintln!("skipping: tmux not available");
        return;
    }
    let tmp = TempDir::new().unwrap();
    // Binary path with a space.
    let bin_dir = tmp.path().join("My Tools");
    std::fs::create_dir_all(&bin_dir).unwrap();
    let exe = bin_dir.join("git-paw");
    std::os::unix::fs::symlink(built_binary(), &exe).unwrap();

    for (i, dir) in [
        // Logging to a path with a space.
        "My Project/logs",
        // Path containing a format character (and strftime's).
        "issue#2/#{pane_id}/%Y",
        // A single quote.
        "it's/logs",
        // Plain path is behavior-equivalent.
        "plain/logs",
    ]
    .into_iter()
    .enumerate()
    {
        let log_dir = tmp.path().join(dir);
        std::fs::create_dir_all(&log_dir).unwrap();
        let log = log_dir.join("main.cast");
        let marker = format!("paw-recorder-marker-{i}");

        let recorded = record_marker(&exe, &log, &marker);
        let (header, output) = header_and_output(&recorded);
        assert_eq!(header["version"], 2, "{dir}: {recorded:?}");
        assert!(header["width"].as_u64().is_some_and(|w| w > 0), "{header}");
        assert!(output.contains(&marker), "{dir}: {recorded:?}");
        // Nothing was written beside the intended file.
        assert_eq!(std::fs::read_dir(&log_dir).unwrap().count(), 1, "{dir}");
    }
    assert!(!tmp.path().join("My").exists(), "a path split on its space");
    assert!(!tmp.path().join("issue").exists(), "a path cut at its #");
}
