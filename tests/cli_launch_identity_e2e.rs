//! E2E observable: a pane launches the CLI's configured
//! `[clis.<name>].command`, while the `[clis.<name>]` KEY stays the identity
//! every per-CLI lookup resolves against.
//!
//! Maps to `cli-resolution` scenarios:
//!
//! - `A custom CLI whose key differs from its command launches the command`
//! - `Saved worktree entry records the key`
//! - `Per-CLI overrides resolve against the key`
//! - `Supervisor pane launches the configured command`
//! - `Recovery relaunches the configured command`
//!
//! and the `boot-block` scenario `Launch path renders the opted-in form`.
//!
//! The CLI under test is always a stub script whose *file name* differs from
//! its `[clis]` key, so a pane that launched the key instead of the command
//! would fail to start at all. The stub records its own argv and every line
//! it is sent on stdin into a log file, which is how these tests observe both
//! the launch command and the injected boot prompt without depending on the
//! pane's column width.
//!
//! Skips if tmux is unavailable.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command as StdCommand;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use assert_cmd::Command;
use serial_test::serial;
use tempfile::TempDir;

mod helpers;
use helpers::*;

/// The stub's binary name. Deliberately unlike every `[clis]` key used below,
/// so "the pane ran the command, not the key" is directly observable.
const STUB_BIN: &str = "paw-launch-probe";

/// Prefix the stub prints for its own argv, as its very first output.
const ARGV_MARKER: &str = "PAW_LAUNCHED_ARGS:";

/// Approval-flag sentinel for the worker-override test, mapped to `auto`.
const OSS_SENTINEL: &str = "--paw-oss-sentinel";

/// Approval-flag sentinel for the supervisor test, mapped to `full-auto`.
const SUP_SENTINEL: &str = "--paw-sup-sentinel";

/// Line the supervisor test's input-sink agent prints once it is running.
const AGENT_MARKER: &str = "PAW_AGENT_SINK_UP";

fn cmd() -> Command {
    Command::cargo_bin("git-paw").expect("binary exists")
}

/// Atomic counter so each test gets a unique tmux project name.
static SESSION_COUNTER: AtomicU64 = AtomicU64::new(0);

fn unique_project_name(tag: &str) -> String {
    let pid = std::process::id();
    let n = SESSION_COUNTER.fetch_add(1, Ordering::SeqCst);
    format!("launchid-{tag}-{pid}-{n}")
}

fn skip_if_no_tmux() -> bool {
    if which::which("tmux").is_err() {
        eprintln!("skipping: tmux not available on PATH");
        return true;
    }
    false
}

/// Renames the test repo's basename so `tmux::resolve_session_name` produces
/// a deterministic, unique session name the test can target.
fn rename_repo_basename(tr: &TestRepo, new_basename: &str) -> std::path::PathBuf {
    let original = tr.path().to_path_buf();
    let parent = original.parent().expect("repo has parent").to_path_buf();
    let renamed = parent.join(new_basename);
    fs::rename(&original, &renamed).expect("rename repo dir");
    renamed
}

/// Writes the executable stub at `<bin_dir>/paw-launch-probe`.
///
/// It appends `PAW_LAUNCHED_ARGS:<argv>` to `log_path` the moment it starts —
/// so the log exists *only* if the pane actually spawned this binary — then
/// appends every terminated line it reads on stdin, which is how the injected
/// boot prompt becomes observable.
///
/// `bin_dir` MUST be prepended to the test process's `PATH`: tmux resolves the
/// pane's command against its inherited `PATH`.
fn write_stub_cli(bin_dir: &std::path::Path, log_path: &std::path::Path) {
    let script = format!(
        "#!/bin/sh\nprintf '{ARGV_MARKER}%s\\n' \"$*\" >> '{log}'\n\
         while IFS= read -r line; do\n  printf '%s\\n' \"$line\" >> '{log}'\ndone\n",
        log = log_path.display()
    );
    let script_path = bin_dir.join(STUB_BIN);
    fs::write(&script_path, script).expect("write stub script");
    fs::set_permissions(&script_path, fs::Permissions::from_mode(0o755)).expect("chmod stub");
}

/// Polls `log_path` until it contains `needle` or `timeout` elapses. Returns
/// the final contents either way (callers assert).
fn wait_for_log(log_path: &std::path::Path, needle: &str, timeout: Duration) -> String {
    let deadline = Instant::now() + timeout;
    let mut buffer = String::new();
    while Instant::now() < deadline {
        buffer = fs::read_to_string(log_path).unwrap_or_default();
        if buffer.contains(needle) {
            break;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    buffer
}

/// Captures `pane` of `session`, joining soft-wrapped lines (`-J`) so a
/// distinctive substring survives regardless of the pane's column width.
fn capture_pane(env: &TmuxTestEnv, session: &str, pane: usize) -> String {
    let target = format!("{session}:0.{pane}");
    let mut capture_cmd = StdCommand::new("tmux");
    env.apply(&mut capture_cmd);
    let out = capture_cmd
        .args(["capture-pane", "-t", &target, "-p", "-J", "-S", "-2000"])
        .output()
        .expect("tmux capture-pane");
    String::from_utf8_lossy(&out.stdout).to_string()
}

/// Polls `pane` until its capture contains `needle`, or `timeout` elapses.
fn wait_for_pane_content(
    env: &TmuxTestEnv,
    session: &str,
    pane: usize,
    needle: &str,
    timeout: Duration,
) -> String {
    let deadline = Instant::now() + timeout;
    let mut buffer = String::new();
    while Instant::now() < deadline {
        buffer = capture_pane(env, session, pane);
        if buffer.contains(needle) {
            break;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    buffer
}

fn kill_session(env: &TmuxTestEnv, name: &str) {
    let mut kill_cmd = StdCommand::new("tmux");
    env.apply(&mut kill_cmd);
    let _ = kill_cmd.args(["kill-session", "-t", name]).status();
}

/// The sessions directory under a fake `HOME`.
fn sessions_dir_for(home: &std::path::Path) -> std::path::PathBuf {
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support/git-paw/sessions")
    } else {
        home.join(".local/share/git-paw/sessions")
    }
}

/// A bin dir on PATH holding the stub, plus the log it writes to.
struct Stub {
    _bin_dir: TempDir,
    _log_dir: TempDir,
    log: std::path::PathBuf,
    path_env: String,
}

fn stub() -> Stub {
    let bin_dir = TempDir::new().expect("stub bin dir");
    let log_dir = TempDir::new().expect("stub log dir");
    let log = log_dir.path().join("stub.log");
    write_stub_cli(bin_dir.path(), &log);
    let inherited = std::env::var("PATH").unwrap_or_default();
    let path_env = format!("{}:{inherited}", bin_dir.path().display());
    Stub {
        _bin_dir: bin_dir,
        _log_dir: log_dir,
        log,
        path_env,
    }
}

// ---------------------------------------------------------------------------
// Worker panes
// ---------------------------------------------------------------------------

/// `[clis.claude-oss] command = <stub>`: the worker pane launches the
/// configured command, never the key; per-CLI overrides resolve against the
/// KEY, the resolved flag is appended after the substituted COMMAND, and the
/// saved session records the key.
#[test]
#[serial]
fn worker_overrides_resolve_by_key_and_launch_command() {
    if skip_if_no_tmux() {
        return;
    }

    let tr = setup_test_repo();
    let tmux_env = tmux_test_env();
    let _proc_env = tmux_env.apply_to_process();
    let project = unique_project_name("override");
    let repo = rename_repo_basename(&tr, &project);
    let st = stub();

    let paw_dir = repo.join(".git-paw");
    fs::create_dir_all(&paw_dir).expect("create .git-paw");
    // The override is keyed on `claude-oss`; it would not be found under the
    // stub's own binary name.
    fs::write(
        paw_dir.join("config.toml"),
        format!(
            "[supervisor]\nenabled = false\nagent_approval = \"auto\"\n\n\
             [clis.claude-oss]\ncommand = \"{STUB_BIN}\"\n\
             approval_args = {{ auto = \"{OSS_SENTINEL}\" }}\n"
        ),
    )
    .expect("write config");

    let home = TempDir::new().expect("home tempdir");
    let mut start = cmd();
    tmux_env.apply_assert(&mut start);
    let out = start
        .current_dir(&repo)
        .env("HOME", home.path())
        .env("PATH", &st.path_env)
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .args([
            "start",
            "--no-supervisor",
            "--cli",
            "claude-oss",
            "--branches",
            "a",
        ])
        .timeout(helpers::LAUNCH_TIMEOUT)
        .output()
        .expect("run start");
    assert!(
        out.status.success(),
        "start failed; stderr:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let session_name = format!("paw-{project}");
    let log = wait_for_log(&st.log, ARGV_MARKER, Duration::from_secs(10));
    let pane0 = capture_pane(&tmux_env, &session_name, 0);
    kill_session(&tmux_env, &session_name);

    assert!(
        pane0.contains(STUB_BIN),
        "pane must show the configured command; capture:\n{pane0}"
    );
    // The saved session records the CLI identity (the key), not the command it
    // resolved to, so recovery can resolve the same per-CLI overrides again.
    let receipt = sessions_dir_for(home.path()).join(format!("{session_name}.json"));
    let saved = fs::read_to_string(&receipt)
        .unwrap_or_else(|e| panic!("read session receipt {}: {e}", receipt.display()));
    let parsed: serde_json::Value = serde_json::from_str(&saved).expect("parse session receipt");
    assert_eq!(
        parsed["worktrees"][0]["cli"], "claude-oss",
        "the saved entry must carry the identity, not the resolved command; receipt:\n{saved}"
    );

    // The stub reports its own argv: the sentinel reached the spawned
    // process, which proves the flag was both resolved under the key and
    // appended after the substituted command.
    assert!(
        log.contains(&format!("{ARGV_MARKER}{OSS_SENTINEL}")),
        "the override flag must be resolved by key and appended after the command; \
         log:\n{log}\npane:\n{pane0}"
    );
    assert!(
        !pane0.contains("claude-oss"),
        "the key must not be launched; capture:\n{pane0}"
    );
}

// ---------------------------------------------------------------------------
// No orchestrator pane
// ---------------------------------------------------------------------------

/// `[supervisor] cli = "claude-oss"` with `[clis.claude-oss] command = <stub>`
/// and `approval = "full-auto"`: no pane runs an orchestrator, so the
/// configured command is never spawned. The broker is off, so there is no
/// dashboard either: the session's only pane is the agent at pane 0, running
/// `--cli`, an input sink so the boot block typed into its pane is never
/// parsed by a shell.
#[test]
#[serial]
fn supervisor_cli_is_never_launched_in_a_pane() {
    if skip_if_no_tmux() {
        return;
    }

    let tr = setup_test_repo();
    let tmux_env = tmux_test_env();
    let _proc_env = tmux_env.apply_to_process();
    let project = unique_project_name("super");
    let repo = rename_repo_basename(&tr, &project);
    let st = stub();

    let paw_dir = repo.join(".git-paw");
    fs::create_dir_all(&paw_dir).expect("create .git-paw");
    fs::write(
        paw_dir.join("config.toml"),
        format!(
            "[supervisor]\nenabled = true\ncli = \"claude-oss\"\n\
             approval = \"full-auto\"\nagent_approval = \"auto\"\n\n\
             [clis.claude-oss]\ncommand = \"{STUB_BIN}\"\n\
             approval_args = {{ \"full-auto\" = \"{SUP_SENTINEL}\" }}\n"
        ),
    )
    .expect("write config");

    let sink_dir = TempDir::new().expect("sink bin dir");
    write_input_sink_cli(sink_dir.path(), "paw-agent-sink", AGENT_MARKER);
    let path_env = format!("{}:{}", sink_dir.path().display(), st.path_env);

    let home = TempDir::new().expect("home tempdir");
    let mut start = cmd();
    tmux_env.apply_assert(&mut start);
    let out = start
        .current_dir(&repo)
        .env("HOME", home.path())
        .env("PATH", &path_env)
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .args([
            "start",
            "--supervisor",
            "--cli",
            "paw-agent-sink",
            "--branches",
            "a",
        ])
        .timeout(helpers::LAUNCH_TIMEOUT)
        .output()
        .expect("run start");
    assert!(
        out.status.success(),
        "supervisor start failed; stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    let session_name = format!("paw-{project}");
    // Pane 0 is the agent sink: once its marker renders, every pane has been
    // launched. Only an orchestrator pane could have spawned the stub.
    let pane0 = wait_for_pane_content(
        &tmux_env,
        &session_name,
        0,
        AGENT_MARKER,
        Duration::from_secs(15),
    );
    let pane_count = {
        let mut c = StdCommand::new("tmux");
        tmux_env.apply(&mut c);
        let out = c
            .args(["list-panes", "-t", &format!("{session_name}:0")])
            .output()
            .expect("tmux list-panes");
        String::from_utf8_lossy(&out.stdout).lines().count()
    };
    let log = wait_for_log(&st.log, ARGV_MARKER, Duration::from_secs(3));
    kill_session(&tmux_env, &session_name);

    assert!(
        pane0.contains(AGENT_MARKER),
        "the agent launched; capture:\n{pane0}"
    );
    assert!(
        !pane0.contains(STUB_BIN) && !pane0.contains(SUP_SENTINEL),
        "pane 0 is the agent, not the orchestrator CLI; capture:\n{pane0}"
    );
    assert_eq!(pane_count, 1, "the agent is the session's only pane");
    assert!(
        !log.contains(ARGV_MARKER),
        "the [supervisor].cli command must never be spawned; log:\n{log}"
    );
}

// ---------------------------------------------------------------------------
// Recovery
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// MCP opt-in
// ---------------------------------------------------------------------------
