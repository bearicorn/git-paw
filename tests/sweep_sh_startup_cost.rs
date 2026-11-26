//! Loading `sweep.sh` costs at most one profile lookup (`broker-agent-helper`:
//! *Loading the helper costs at most one profile lookup*).
//!
//! A `git` shim on `PATH` logs every `git paw` call (by its arguments) and
//! hands each call on to the real git, which runs this build of `git-paw`.

#[path = "helpers/packages.rs"]
mod packages;

#[path = "helpers/script_cmd.rs"]
mod script_cmd;

use std::fmt::Write as _;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command as StdCommand;

use tempfile::TempDir;

const SESSION: &str = "paw-startup-cost";

struct Repo {
    _dir: TempDir,
    root: PathBuf,
    sweep: PathBuf,
    bin: PathBuf,
    log: PathBuf,
}

impl Repo {
    fn new() -> Self {
        let dir = TempDir::new().expect("tmp");
        let root = dir.path().join("repo");
        fs::create_dir_all(&root).expect("mk repo");
        let git = |args: &[&str]| {
            let out = StdCommand::new("git")
                .current_dir(&root)
                .args(args)
                .output()
                .expect("git");
            assert!(out.status.success(), "git {args:?}");
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.email", "t@e.st"]);
        git(&["config", "user.name", "Test"]);
        fs::write(root.join("README.md"), "x").expect("readme");
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "init"]);
        let sweep = packages::install_helper("sweep.sh", &root.join(".git-paw/scripts"));
        let sessions = root.join(".git-paw/sessions");
        fs::create_dir_all(&sessions).expect("mk sessions");
        fs::write(
            sessions.join(format!("{SESSION}.json")),
            format!("{{\"session_name\": \"{SESSION}\", \"agents\": []}}"),
        )
        .expect("session json");

        let bin = dir.path().join("bin");
        fs::create_dir_all(&bin).expect("mk bin");
        let real_git = which::which("git").expect("git on PATH");
        let shim = bin.join("git");
        fs::write(
            &shim,
            format!(
                "#!/usr/bin/env bash\n\
                 for a in \"$@\"; do\n\
                 \x20 if [[ \"$a\" == paw ]]; then echo \"$*\" >> \"${{GIT_PAW_CALLS}}\"; break; fi\n\
                 done\n\
                 exec {} \"$@\"\n",
                real_git.display()
            ),
        )
        .expect("write shim");
        fs::set_permissions(&shim, fs::Permissions::from_mode(0o755)).expect("chmod");
        // A fake tmux, so no verb reaches a real server.
        let tmux = bin.join("tmux");
        fs::write(&tmux, "#!/bin/sh\nexit 0\n").expect("write tmux");
        fs::set_permissions(&tmux, fs::Permissions::from_mode(0o755)).expect("chmod");
        let log = dir.path().join("calls.log");
        Self {
            _dir: dir,
            root,
            sweep,
            bin,
            log,
        }
    }

    fn path_env(&self) -> String {
        format!(
            "{}:{}:{}",
            self.bin.display(),
            assert_cmd::cargo::cargo_bin("git-paw")
                .parent()
                .expect("binary dir")
                .display(),
            std::env::var("PATH").unwrap_or_default()
        )
    }

    /// Runs `bash <script> <args>` and returns the logged `git paw` calls.
    fn run(&self, script: &Path, args: &[&str]) -> (String, Vec<String>) {
        fs::write(&self.log, "").expect("reset log");
        let out = script_cmd::bash()
            .arg(script)
            .args(args)
            .current_dir(&self.root)
            .env("PATH", self.path_env())
            .env("GIT_PAW_CALLS", &self.log)
            .env_remove("TMUX")
            .env_remove("TMUX_PANE")
            .stdin(std::process::Stdio::null())
            .output()
            .expect("run sweep.sh");
        let calls = fs::read_to_string(&self.log)
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect();
        (
            format!(
                "{}{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
            calls,
        )
    }
}

fn count(calls: &[String], sub: &str) -> usize {
    calls.iter().filter(|c| c.contains(sub)).count()
}

/// Spec scenario "Usage text runs no binary".
#[test]
fn the_usage_text_runs_no_git_paw_call() {
    let repo = Repo::new();
    let (out, calls) = repo.run(&repo.sweep, &["--help"]);
    assert!(out.contains("usage:"), "{out}");
    assert!(calls.is_empty(), "git paw calls: {calls:?}");
}

/// Spec scenario "Profile fields come from one call": a verb that reads the
/// prompt profile resolves the session CLI's fields with one call.
#[test]
fn a_profile_reading_verb_makes_one_profile_call() {
    let repo = Repo::new();
    fs::write(
        repo.root.join(".git-paw/config.toml"),
        "[broker]\nenabled = true\nport = 1\n",
    )
    .expect("config");
    let (out, calls) = repo.run(&repo.sweep, &["detect-stuck"]);
    assert_eq!(count(&calls, "__prompt-profile"), 1, "{calls:?}\n{out}");
    assert_eq!(count(&calls, "__broker-url"), 0, "pinned port: {calls:?}");
}

/// Spec scenario "Broker URL is resolved once and only on use": `events`
/// reads the broker's log and status, two calls, with one URL lookup.
#[test]
fn two_broker_calls_resolve_the_url_once() {
    let repo = Repo::new();
    let (out, calls) = repo.run(&repo.sweep, &["events", "0", "0"]);
    assert_eq!(count(&calls, "__broker-url"), 1, "{calls:?}\n{out}");
    assert_eq!(count(&calls, "__prompt-profile"), 0, "{calls:?}");
}

/// Spec scenario "Profile fields come from one call", second half: each
/// profile-derived value equals what the per-field lookup prints.
#[test]
fn profile_values_equal_the_per_field_lookup() {
    let repo = Repo::new();
    // Values unlike any default, carrying shell syntax: a value must arrive
    // as data, never run.
    fs::write(
        repo.root.join(".git-paw/config.toml"),
        r#"default_cli = "mycli"

[clis.mycli]
command = "mycli"

[clis.mycli.prompt_profile]
approval_markers = ["$(touch pwned)", "a `touch pwned2` b", "say \"hi\" it's"]
live_prompt_markers = ["approve this?"]
menu_cursor_glyphs = ["»", "$(touch pwned3)"]
broad_grant_marker = "remember this; don't $(touch pwned4)"
input_sigils = ["»"]
stream_error_markers = ["`oops`"]
context_bloat_pattern = "trim ([0-9]+)k now"
paste_buffer_pattern = "\"pasted\" '[0-9]'"
"#,
    )
    .expect("config");
    let source = fs::read_to_string(&repo.sweep).expect("read sweep.sh");
    let lib = source
        .trim_end()
        .strip_suffix("main \"$@\"")
        .expect("sweep.sh ends with its dispatch");
    let pairs = [
        ("STUCK_MARKERS_REGEX", "approval_markers"),
        ("LIVE_PROMPT_MARKERS_REGEX", "live_prompt_markers"),
        ("MENU_CURSOR_GLYPHS_REGEX", "menu_cursor_glyphs"),
        ("BROAD_GRANT_MARKER_REGEX", "broad_grant_marker"),
        ("INPUT_SIGILS_REGEX", "input_sigils"),
        ("STREAM_TIMEOUT_MARKERS_REGEX", "stream_error_markers"),
        ("CONTEXT_BLOAT_MARKER_REGEX", "context_bloat_pattern"),
        ("PASTE_BUFFER_MARKER_REGEX", "paste_buffer_pattern"),
    ];
    let mut driver = format!("{lib}\nensure_session_profile\n");
    for (var, _) in pairs {
        writeln!(driver, "printf '%s\\n' \"${{{var}}}\"").expect("write to a String");
    }
    let script = repo.sweep.with_file_name("sweep-driver.sh");
    fs::write(&script, driver).expect("write driver");
    let (out, calls) = repo.run(&script, &[]);
    assert_eq!(count(&calls, "__prompt-profile"), 1, "{calls:?}");

    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(lines.len(), pairs.len(), "{out}");
    for ((var, field), got) in pairs.iter().zip(lines) {
        let per_field = StdCommand::new(assert_cmd::cargo::cargo_bin("git-paw"))
            .args(["__prompt-profile", "--field", field])
            .current_dir(&repo.root)
            .output()
            .expect("run __prompt-profile");
        assert!(per_field.status.success());
        let expected = String::from_utf8_lossy(&per_field.stdout);
        assert_eq!(got, expected.trim_end_matches('\n'), "{var} vs {field}");
    }
    assert!(
        out.contains("approve this\\?"),
        "the override was read: {out}"
    );
    for marker in ["pwned", "pwned2", "pwned3", "pwned4"] {
        assert!(!repo.root.join(marker).exists(), "{marker} was run");
    }
}
