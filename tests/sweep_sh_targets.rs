//! `sweep.sh approve`, `capture` and `tell` take an agent id or a pane index
//! (`broker-agent-helper`: *sweep.sh approve refuses pane 0*, *sweep.sh
//! capture accepts an agent id*, *sweep.sh tell accepts a pane index*).
//!
//! A recording fake `tmux` serves a scripted capture and logs every call. A
//! `git` shim answers `git paw __pane` from a fixed map (agent `feat-x` owns
//! pane 2; nothing else resolves) and records `git paw __send`; every other
//! `git` call goes to the real git, and `git paw` to this build. The owner
//! rule behind `__pane` itself is covered in `src/commands/pane.rs`.

#[path = "helpers/packages.rs"]
mod packages;

#[path = "helpers/script_cmd.rs"]
mod script_cmd;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command as StdCommand;

use tempfile::TempDir;

const SESSION: &str = "paw-fake-targets";

const LIVE_PROMPT: &str =
    "Bash command\n  git status\nDo you want to proceed?\n❯ 1. Yes\n  2. No\n  Esc to cancel";

fn init_git_repo(dir: &Path) {
    let run = |args: &[&str]| {
        StdCommand::new("git")
            .current_dir(dir)
            .args(args)
            .output()
            .expect("git command");
    };
    run(&["init", "-q", "-b", "main"]);
    run(&["config", "user.email", "t@e.st"]);
    run(&["config", "user.name", "Test"]);
    fs::write(dir.join("README.md"), "x").expect("readme");
    run(&["add", "."]);
    run(&["commit", "-q", "-m", "init"]);
}

fn write_exec(path: &Path, body: &str) {
    fs::write(path, body).expect("write shim");
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("chmod shim");
}

struct Run {
    code: i32,
    stdout: String,
    output: String,
    tmux_log: Vec<String>,
    git_log: Vec<String>,
}

impl Run {
    fn sent_keys(&self) -> Vec<&str> {
        self.tmux_log
            .iter()
            .filter(|l| l.starts_with("send-keys"))
            .map(String::as_str)
            .collect()
    }

    fn captures(&self) -> Vec<&str> {
        self.tmux_log
            .iter()
            .filter(|l| l.starts_with("capture-pane"))
            .map(String::as_str)
            .collect()
    }

    fn calls(&self, sub: &str) -> Vec<&str> {
        self.git_log
            .iter()
            .filter(|l| l.starts_with(&format!("paw {sub}")))
            .map(String::as_str)
            .collect()
    }
}

/// Runs `sweep.sh <args>` with the fake tmux and the `git` shim. With
/// `pane_missing`, `git paw __pane` fails as on a git-paw without it.
fn run_sweep(args: &[&str], capture: &str, pane_missing: bool) -> Run {
    let mode = if pane_missing { "missing" } else { "" };
    run_sweep_with(args, capture, mode, "[]", None)
}

/// [`run_sweep`] with a discovery roster (`agents`, a JSON array) and an
/// optional `config.toml`. `pane_mode` makes `git paw __pane` fail:
/// `missing` as on a git-paw without it, `broken` with another error.
fn run_sweep_with(
    args: &[&str],
    capture: &str,
    pane_mode: &str,
    agents: &str,
    config: Option<&str>,
) -> Run {
    run_sweep_env(args, capture, pane_mode, agents, config, &[])
}

/// [`run_sweep_with`] with extra environment for the fakes:
/// `FAKE_PANE_CLI` (the CLI `__pane` names) and `FAKE_PANE_STDERR` (a line
/// `__pane` prints on stderr after its result).
fn run_sweep_env(
    args: &[&str],
    capture: &str,
    pane_mode: &str,
    agents: &str,
    config: Option<&str>,
    env: &[(&str, &str)],
) -> Run {
    let dir = TempDir::new().expect("tmp");
    let repo = dir.path().join("repo");
    fs::create_dir_all(&repo).expect("mk repo");
    init_git_repo(&repo);
    let sweep = packages::install_helper("sweep.sh", &repo.join(".git-paw/scripts"));
    let sessions = repo.join(".git-paw/sessions");
    fs::create_dir_all(&sessions).expect("mk sessions");
    fs::write(
        sessions.join(format!("{SESSION}.json")),
        format!("{{\"session_name\": \"{SESSION}\", \"agents\": {agents}}}"),
    )
    .expect("session json");
    if let Some(config) = config {
        fs::write(repo.join(".git-paw/config.toml"), config).expect("config");
    }

    let bin = dir.path().join("bin");
    fs::create_dir_all(&bin).expect("mk bin");
    write_exec(
        &bin.join("tmux"),
        "#!/bin/sh\n\
         echo \"$*\" >> \"${FAKE_TMUX_LOG}\"\n\
         case \"$1\" in\n\
           capture-pane) cat \"${FAKE_TMUX_CAPTURE}\" ;;\n\
         esac\n\
         exit 0\n",
    );
    let real_git = which::which("git").expect("git on PATH");
    write_exec(
        &bin.join("git"),
        &format!(
            "#!/usr/bin/env bash\n\
             if [[ \"$1\" == paw ]]; then echo \"$*\" >> \"${{FAKE_GIT_LOG}}\"; fi\n\
             if [[ \"$1\" == paw && \"$2\" == __pane ]]; then\n\
             \x20 if [[ \"${{FAKE_PANE_MODE:-}}\" == broken ]]; then echo \"error: config.toml is invalid\" >&2; exit 1; fi\n\
             \x20 if [[ \"${{FAKE_PANE_MODE:-}}\" == missing ]]; then echo \"error: unrecognized subcommand __pane\" >&2; exit 2; fi\n\
             \x20 case \"$3\" in\n\
             \x20   --agent=feat-x|--pane=2) echo \"feat-x 2 ${{FAKE_PANE_CLI:-}}\"; [[ -n \"${{FAKE_PANE_STDERR:-}}\" ]] && echo \"${{FAKE_PANE_STDERR}}\" >&2; exit 0 ;;\n\
             \x20   --agent=feat-zero) echo \"feat-zero 0\"; exit 0 ;;\n\
             \x20   --pane=*) echo \"refused: pane ${{3#--pane=}} belongs to no coding agent\"; exit 3 ;;\n\
             \x20   *) echo \"refused: \\`${{3#--agent=}}\\` is not a coding agent\"; exit 3 ;;\n\
             \x20 esac\n\
             fi\n\
             if [[ \"$1\" == paw && \"$2\" == __send ]]; then cat > /dev/null; echo delivered; exit 0; fi\n\
             exec {} \"$@\"\n",
            real_git.display()
        ),
    );

    let capture_file = dir.path().join("capture.txt");
    fs::write(&capture_file, capture).expect("capture");
    let tmux_log = dir.path().join("tmux.log");
    let git_log = dir.path().join("git.log");
    fs::write(&tmux_log, "").expect("tmux log");
    fs::write(&git_log, "").expect("git log");
    let path = format!(
        "{}:{}:{}",
        bin.display(),
        assert_cmd::cargo::cargo_bin("git-paw")
            .parent()
            .expect("binary dir")
            .display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let mut cmd = script_cmd::bash();
    cmd.arg(&sweep)
        .args(args)
        .current_dir(&repo)
        .env("PATH", path)
        .env("FAKE_TMUX_LOG", &tmux_log)
        .env("FAKE_TMUX_CAPTURE", &capture_file)
        .env("FAKE_GIT_LOG", &git_log)
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .stdin(std::process::Stdio::null());
    cmd.env("FAKE_PANE_MODE", pane_mode);
    cmd.envs(env.iter().copied());
    let out = cmd.output().expect("run sweep.sh");
    let lines = |p: &Path| -> Vec<String> {
        fs::read_to_string(p)
            .unwrap_or_default()
            .lines()
            .map(str::to_string)
            .collect()
    };
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    Run {
        code: out.status.code().unwrap_or(-1),
        output: format!("{stdout}{}", String::from_utf8_lossy(&out.stderr)),
        stdout,
        tmux_log: lines(&tmux_log),
        git_log: lines(&git_log),
    }
}

/// Spec scenario "approve by agent id reaches that agent's pane".
#[test]
fn approve_by_agent_id_keys_the_pane_its_worktree_owns() {
    let run = run_sweep(&["approve", "feat-x"], LIVE_PROMPT, false);
    assert_eq!(
        run.sent_keys(),
        vec![
            format!("send-keys -t {SESSION}:0.2 1"),
            format!("send-keys -t {SESSION}:0.2 Enter"),
        ],
        "{}",
        run.output
    );
    assert!(
        run.output.contains("approved pane 2") && run.output.contains("feat-x"),
        "the result line names the agent and the pane: {}",
        run.output
    );
}

/// Spec scenario "approve of an unknown agent id sends nothing".
#[test]
fn approve_of_an_unknown_agent_id_sends_nothing() {
    let run = run_sweep(&["approve", "feat-zzz"], LIVE_PROMPT, false);
    assert_ne!(run.code, 0, "{}", run.output);
    assert!(run.sent_keys().is_empty(), "{:?}", run.tmux_log);
    assert!(
        run.captures().is_empty(),
        "no pane read: {:?}",
        run.tmux_log
    );
}

/// An id on a git-paw without `__pane` fails with exit 4 and no keys.
#[test]
fn approve_by_agent_id_without_the_lookup_exits_four() {
    let run = run_sweep(&["approve", "feat-x"], LIVE_PROMPT, true);
    assert_eq!(run.code, 4, "{}", run.output);
    assert!(run.sent_keys().is_empty(), "{:?}", run.tmux_log);
}

/// Spec scenario "capture by agent id".
#[test]
fn capture_by_agent_id_reads_its_pane() {
    let run = run_sweep(&["capture", "feat-x"], "agent output line", false);
    assert_eq!(run.code, 0, "{}", run.output);
    assert_eq!(
        run.captures(),
        vec![format!("capture-pane -t {SESSION}:0.2 -p -S -50")]
    );
    assert!(run.stdout.contains("agent output line"), "{}", run.stdout);
}

/// Spec scenario "capture by pane index is unchanged": no lookup, pane 0
/// read as before.
#[test]
fn capture_by_pane_index_is_unchanged() {
    let run = run_sweep(&["capture", "0"], "dashboard line", false);
    assert_eq!(run.code, 0, "{}", run.output);
    assert_eq!(
        run.captures(),
        vec![format!("capture-pane -t {SESSION}:0.0 -p -S -50")]
    );
    assert!(run.calls("__pane").is_empty(), "{:?}", run.git_log);
    assert!(run.stdout.contains("dashboard line"), "{}", run.stdout);
}

/// Spec scenario "A pattern target is refused": never handed to tmux.
#[test]
fn capture_of_a_pattern_target_is_refused() {
    for target in [".", "[0-2]", "feat-zzz"] {
        let run = run_sweep(&["capture", target], "x", false);
        assert_ne!(run.code, 0, "{target}: {}", run.output);
        assert!(run.captures().is_empty(), "{target}: {:?}", run.tmux_log);
    }
    let run = run_sweep(&["capture", "."], "x", false);
    assert_eq!(run.code, 2, "{}", run.output);
}

/// Spec scenario "tell by pane index reaches the owning agent".
#[test]
fn tell_by_pane_index_sends_to_the_owning_agent() {
    let run = run_sweep(&["tell", "2", "please continue"], "", false);
    assert_eq!(run.code, 0, "{}", run.output);
    assert_eq!(run.stdout.trim(), "delivered");
    assert_eq!(run.calls("__send"), vec!["paw __send --agent=feat-x"]);
}

/// Spec scenario "tell to the dashboard pane is refused".
#[test]
fn tell_to_the_dashboard_pane_is_refused() {
    let run = run_sweep(&["tell", "0", "please continue"], "", false);
    assert_eq!(run.code, 3, "{}", run.output);
    assert!(run.stdout.starts_with("refused:"), "{}", run.stdout);
    assert!(run.calls("__send").is_empty(), "{:?}", run.git_log);
    assert!(run.sent_keys().is_empty());
}

/// `tell` by agent id still goes straight to `__send`, with no lookup.
#[test]
fn tell_by_agent_id_needs_no_lookup() {
    let run = run_sweep(&["tell", "feat-y", "hi"], "", false);
    assert_eq!(run.code, 0, "{}", run.output);
    assert!(run.calls("__pane").is_empty(), "{:?}", run.git_log);
    assert_eq!(run.calls("__send"), vec!["paw __send --agent=feat-y"]);
}

/// Review finding: an id target is gated and read by the agent that owns the
/// pane now, not by the roster's recorded `pane_index`. The roster still
/// records `feat-x` (a `mycli` agent whose durable-grant wording is
/// "remember this") at pane 3 and `feat-y` (`claude`) at pane 2, but
/// `feat-x`'s worktree owns pane 2 now. Reading pane 2 with `feat-y`'s
/// profile would miss the durable grant and press `1`.
#[test]
fn approve_by_agent_id_reads_the_owner_profile_not_the_recorded_pane() {
    let agents = r#"[
        {"branch_id": "feat-x", "worktree_path": "/wt/x", "pane_index": 3, "cli": "mycli"},
        {"branch_id": "feat-y", "worktree_path": "/wt/y", "pane_index": 2, "cli": "claude"}
    ]"#;
    let config = "[clis.mycli]\ncommand = \"mycli\"\n\n\
                  [clis.mycli.prompt_profile]\n\
                  broad_grant_marker = \"remember this\"\n";
    let capture = "Bash command\n  git status\nDo you want to proceed?\n\
                   \u{276f} 1. Yes, remember this\n  2. No\n  Esc to cancel";
    let run = run_sweep_with(&["approve", "feat-x"], capture, "", agents, Some(config));
    assert!(
        run.sent_keys().is_empty(),
        "{:?}\n{}",
        run.tmux_log,
        run.output
    );
    assert!(
        run.output.contains("durable grant") && run.output.contains("feat-x"),
        "{}",
        run.output
    );
}

/// The id gate is the binary's owner proof: a pane the recorded roster
/// does not list at that index is still approved when the id resolves to it.
#[test]
fn approve_by_agent_id_is_not_refused_by_a_stale_recorded_index() {
    let agents = r#"[
        {"branch_id": "feat-x", "worktree_path": "/wt/x", "pane_index": 3, "cli": "claude"}
    ]"#;
    let run = run_sweep_with(&["approve", "feat-x"], LIVE_PROMPT, "", agents, None);
    assert_eq!(
        run.sent_keys(),
        vec![
            format!("send-keys -t {SESSION}:0.2 1"),
            format!("send-keys -t {SESSION}:0.2 Enter"),
        ],
        "{}",
        run.output
    );
}

/// Review finding: exit 4 says the binary predates `__pane` only when the
/// subcommand is missing; any other failure is reported as it is.
#[test]
fn a_failing_lookup_is_told_apart_from_a_missing_one() {
    let missing = run_sweep(&["tell", "2", "hi"], "", true);
    assert_eq!(missing.code, 4, "{}", missing.output);
    assert!(missing.output.contains("predates"), "{}", missing.output);

    let broken = run_sweep_with(&["tell", "2", "hi"], "", "broken", "[]", None);
    assert_eq!(broken.code, 4, "{}", broken.output);
    assert!(
        broken.output.contains("config.toml is invalid") && !broken.output.contains("predates"),
        "{}",
        broken.output
    );
    assert!(broken.calls("__send").is_empty(), "{:?}", broken.git_log);
}

/// Review round 2: the result is read from `__pane`'s stdout only, so a
/// stderr line ending in a digit, printed after the result, cannot pick the
/// pane keys go to.
#[test]
fn a_trailing_stderr_line_cannot_choose_the_pane() {
    let run = run_sweep_env(
        &["approve", "feat-x"],
        LIVE_PROMPT,
        "",
        "[]",
        None,
        &[("FAKE_PANE_STDERR", "warning: config reloaded 7")],
    );
    assert_eq!(
        run.sent_keys(),
        vec![
            format!("send-keys -t {SESSION}:0.2 1"),
            format!("send-keys -t {SESSION}:0.2 Enter"),
        ],
        "{}",
        run.output
    );
}

/// Review round 2: with no readable roster, pane 0 is refused for an agent
/// id too.
#[test]
fn an_agent_id_resolving_to_pane_zero_without_a_roster_is_refused() {
    let run = run_sweep_with(&["approve", "feat-zero"], LIVE_PROMPT, "", "[]", None);
    assert!(run.sent_keys().is_empty(), "{:?}", run.tmux_log);
    assert!(run.output.contains("pane 0 excluded"), "{}", run.output);
}

/// Review round 2: the profile comes from the CLI `__pane` names for the
/// owning agent, even when the discovery roster does not list it.
#[test]
fn approve_reads_the_cli_the_lookup_names() {
    let config = "[clis.mycli]\ncommand = \"mycli\"\n\n\
                  [clis.mycli.prompt_profile]\n\
                  broad_grant_marker = \"remember this\"\n";
    let capture = "Bash command\n  git status\nDo you want to proceed?\n\
                   \u{276f} 1. Yes, remember this\n  2. No\n  Esc to cancel";
    let run = run_sweep_env(
        &["approve", "feat-x"],
        capture,
        "",
        "[]",
        Some(config),
        &[("FAKE_PANE_CLI", "mycli")],
    );
    assert!(
        run.sent_keys().is_empty(),
        "{:?}\n{}",
        run.tmux_log,
        run.output
    );
    assert!(run.output.contains("durable grant"), "{}", run.output);
}
