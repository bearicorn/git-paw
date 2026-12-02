//! The `cli-machine-output` contract: every `--json` command prints exactly
//! one versioned JSON object on stdout, keeps its human-mode exit code, leaves
//! stdout empty when it fails, and pins its document's key set.
//!
//! Every test runs the real binary against an isolated `HOME` and, where a
//! session is needed, a private tmux socket ([`TmuxTestEnv`]).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use serde_json::Value;
use serial_test::serial;
use tempfile::TempDir;

mod helpers;
use helpers::{TestRepo, TmuxTestEnv, setup_test_repo};

/// The commands that provide `--json`, as the `cli-machine-output` roster
/// names them.
const ROSTER: &[&str] = &[
    "status",
    "doctor",
    "approvals",
    "add",
    "remove",
    "list-clis",
    "config check",
    "finish",
    "replay",
];

static COUNTER: AtomicU64 = AtomicU64::new(0);

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn git_paw(dir: &Path, home: &Path) -> Command {
    let mut cmd = Command::new(assert_cmd::cargo::cargo_bin("git-paw"));
    cmd.current_dir(dir)
        .env("HOME", home)
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .env_remove("GIT_PAW_BROKER_URL");
    cmd
}

fn run(dir: &Path, home: &Path, tmux: Option<&TmuxTestEnv>, args: &[&str]) -> Output {
    let mut cmd = git_paw(dir, home);
    if let Some(tmux) = tmux {
        tmux.apply(&mut cmd);
    }
    cmd.args(args).output().expect("run git-paw")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// Asserts `out`'s stdout is exactly one JSON object with an integer
/// `schema_version` of 1, followed by a newline, with no escape byte, and
/// returns it.
fn document(out: &Output) -> Value {
    let stdout = &out.stdout;
    assert!(
        !stdout.contains(&0x1b),
        "stdout must carry no ESC byte; got:\n{}",
        text(stdout)
    );
    assert!(
        stdout.ends_with(b"\n"),
        "the document ends with a newline; got:\n{}",
        text(stdout)
    );
    let mut values = serde_json::Deserializer::from_slice(stdout).into_iter::<Value>();
    let doc = values
        .next()
        .expect("stdout holds a document")
        .unwrap_or_else(|e| panic!("stdout is not JSON ({e}):\n{}", text(stdout)));
    assert!(
        values.next().is_none(),
        "stdout holds exactly one document; got:\n{}",
        text(stdout)
    );
    assert!(doc.is_object(), "the document is an object: {doc}");
    assert!(
        doc["schema_version"].is_u64(),
        "schema_version is an integer: {doc}"
    );
    assert_eq!(doc["schema_version"], 1, "{doc}");
    doc
}

/// A JSON type a golden key set records.
#[derive(Debug, Clone, Copy)]
enum Ty {
    Int,
    Str,
    Bool,
    Arr,
    Obj,
    Null,
    StrOrNull,
    ObjOrNull,
}

impl Ty {
    fn matches(self, v: &Value) -> bool {
        match self {
            Self::Int => v.is_u64(),
            Self::Str => v.is_string(),
            Self::Bool => v.is_boolean(),
            Self::Arr => v.is_array(),
            Self::Obj => v.is_object(),
            Self::Null => v.is_null(),
            Self::StrOrNull => v.is_string() || v.is_null(),
            Self::ObjOrNull => v.is_object() || v.is_null(),
        }
    }
}

/// Asserts every key of the golden set is present in `v` with its type.
fn assert_keys(v: &Value, golden: &[(&str, Ty)]) {
    let obj = v
        .as_object()
        .unwrap_or_else(|| panic!("not an object: {v}"));
    for (key, ty) in golden {
        let value = obj
            .get(*key)
            .unwrap_or_else(|| panic!("key `{key}` missing from {v}"));
        assert!(ty.matches(value), "key `{key}` should be {ty:?}: {v}");
    }
}

const STATUS_KEYS: &[(&str, Ty)] = &[
    ("schema_version", Ty::Int),
    ("session", Ty::Str),
    ("status", Ty::Str),
    ("terminal_alive", Ty::Bool),
    ("broker", Ty::ObjOrNull),
    ("worktrees", Ty::Arr),
    ("usage_total", Ty::Obj),
    ("usage_by_profile", Ty::Obj),
    ("wave", Ty::ObjOrNull),
];
const STATUS_WORKTREE_KEYS: &[(&str, Ty)] = &[
    ("branch", Ty::Str),
    ("cli", Ty::Str),
    ("profile", Ty::StrOrNull),
    ("worktree_path", Ty::Str),
    ("cli_session_id", Ty::StrOrNull),
    ("usage", Ty::ObjOrNull),
];
const NO_SESSION_KEYS: &[(&str, Ty)] = &[("schema_version", Ty::Int), ("session", Ty::Null)];
const DOCTOR_KEYS: &[(&str, Ty)] = &[
    ("schema_version", Ty::Int),
    ("status", Ty::Str),
    ("checks", Ty::Arr),
];
const DOCTOR_CHECK_KEYS: &[(&str, Ty)] = &[
    ("id", Ty::Str),
    ("group", Ty::Str),
    ("name", Ty::Str),
    ("status", Ty::Str),
    ("detail", Ty::Str),
    ("remedy", Ty::StrOrNull),
];
const APPROVALS_KEYS: &[(&str, Ty)] = &[
    ("schema_version", Ty::Int),
    ("session", Ty::Str),
    ("approvals", Ty::Arr),
];
const APPROVAL_ENTRY_KEYS: &[(&str, Ty)] = &[
    ("pattern", Ty::Str),
    ("count", Ty::Int),
    ("suggested_target", Ty::Str),
    ("first_seen", Ty::Str),
    ("last_seen", Ty::Str),
];
const ADD_KEYS: &[(&str, Ty)] = &[
    ("schema_version", Ty::Int),
    ("session", Ty::Str),
    ("branch", Ty::Str),
    ("agent_id", Ty::Str),
    ("cli", Ty::Str),
    ("worktree_path", Ty::Str),
    ("paused", Ty::Bool),
    ("dry_run", Ty::Bool),
    ("launch_command", Ty::Str),
];
const REMOVE_KEYS: &[(&str, Ty)] = &[
    ("schema_version", Ty::Int),
    ("session", Ty::Str),
    ("branch", Ty::Str),
    ("worktree_path", Ty::Str),
    ("worktree_kept", Ty::Bool),
];
const CLIS_KEYS: &[(&str, Ty)] = &[("schema_version", Ty::Int), ("clis", Ty::Arr)];
const CLI_ENTRY_KEYS: &[(&str, Ty)] = &[
    ("name", Ty::Str),
    ("display_name", Ty::Str),
    ("source", Ty::Str),
    ("path", Ty::Str),
];

const FINISH_KEYS: &[(&str, Ty)] = &[
    ("schema_version", Ty::Int),
    ("target", Ty::Str),
    ("target_created", Ty::Bool),
    ("strategy", Ty::Str),
    ("broker_notified", Ty::Bool),
    ("branches", Ty::Arr),
    ("directives", Ty::Arr),
    ("error", Ty::StrOrNull),
];
const FINISH_BRANCH_KEYS: &[(&str, Ty)] = &[
    ("branch", Ty::Str),
    ("outcome", Ty::Str),
    ("reason", Ty::StrOrNull),
    ("target_tip", Ty::Str),
    ("worktree_removed", Ty::Bool),
    ("branch_deleted", Ty::Bool),
];

fn sessions_dir(home: &Path) -> PathBuf {
    let dir = if cfg!(target_os = "macos") {
        home.join("Library/Application Support/git-paw/sessions")
    } else {
        home.join(".local/share/git-paw/sessions")
    };
    fs::create_dir_all(&dir).expect("sessions dir");
    dir
}

fn tmux_available() -> bool {
    Command::new("tmux")
        .arg("-V")
        .output()
        .is_ok_and(|o| o.status.success())
}

// ---------------------------------------------------------------------------
// Roster guard
// ---------------------------------------------------------------------------

/// Every subcommand path (`config check` style) that defines `--json`.
fn json_commands(cmd: &clap::Command, prefix: &str, found: &mut Vec<String>) {
    for sub in cmd.get_subcommands() {
        let path = if prefix.is_empty() {
            sub.get_name().to_string()
        } else {
            format!("{prefix} {}", sub.get_name())
        };
        if sub.get_arguments().any(|a| a.get_long() == Some("json")) {
            found.push(path.clone());
        }
        json_commands(sub, &path, found);
    }
}

#[test]
fn the_json_flag_set_matches_the_roster() {
    use clap::CommandFactory;
    let mut found = Vec::new();
    json_commands(&git_paw::cli::Cli::command(), "", &mut found);
    found.sort();
    let mut roster: Vec<String> = ROSTER.iter().map(ToString::to_string).collect();
    roster.sort();
    assert_eq!(
        found, roster,
        "the subcommands defining --json must equal the cli-machine-output roster"
    );
}

#[test]
fn the_cli_reference_documents_every_roster_document() {
    let reference =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/src/cli-reference.md"))
            .expect("read the cli reference");
    for command in ROSTER {
        let heading = format!("### `git paw {command} --json`");
        let start = reference
            .find(&heading)
            .unwrap_or_else(|| panic!("the CLI reference has no `{heading}` section"));
        let body = &reference[start + heading.len()..];
        let end = body.find("\n#").unwrap_or(body.len());
        assert!(
            body[..end].contains("schema_version"),
            "the `{heading}` section must show schema_version"
        );
    }
}

// ---------------------------------------------------------------------------
// One versioned object per roster command, with and without forced color
// ---------------------------------------------------------------------------

/// `add` and `remove` need a live session; the session tests below run them
/// through the same [`document`] check.
#[test]
fn every_session_free_roster_command_prints_one_versioned_object() {
    let repo = setup_test_repo();
    let home = TempDir::new().expect("home");
    for color in [false, true] {
        for args in [
            &["status", "--json"][..],
            &["doctor", "--json"],
            &["approvals", "--session", "paw-none", "--json"],
            &["list-clis", "--json"],
            &["config", "check", "--json"],
        ] {
            let mut cmd = git_paw(repo.path(), home.path());
            if color {
                cmd.env("CLICOLOR_FORCE", "1").env("FORCE_COLOR", "1");
            }
            let out = cmd.args(args).output().expect("run");
            if args[0] != "doctor" {
                assert!(
                    out.status.success(),
                    "{args:?} failed: {}",
                    text(&out.stderr)
                );
            }
            document(&out);
        }
    }
}

// ---------------------------------------------------------------------------
// Failure semantics
// ---------------------------------------------------------------------------

#[test]
fn status_json_outside_a_repository_fails_like_human_mode_with_empty_stdout() {
    let outside = TempDir::new().expect("not a repo");
    let home = TempDir::new().expect("home");
    let human = run(outside.path(), home.path(), None, &["status"]);
    let json = run(outside.path(), home.path(), None, &["status", "--json"]);
    assert!(!json.status.success(), "status outside a repo fails");
    assert!(json.stdout.is_empty(), "stdout: {}", text(&json.stdout));
    assert_eq!(json.status.code(), human.status.code());
    assert_eq!(text(&json.stderr), text(&human.stderr));
}

#[test]
fn doctor_json_with_a_failing_check_prints_the_document_and_exits_non_zero() {
    // Outside a repository the "git repository" check fails.
    let outside = TempDir::new().expect("not a repo");
    let home = TempDir::new().expect("home");
    let out = run(outside.path(), home.path(), None, &["doctor", "--json"]);
    assert!(!out.status.success(), "a failing check exits non-zero");
    let doc = document(&out);
    assert_keys(&doc, DOCTOR_KEYS);
    assert_eq!(doc["status"], "fail");
    assert!(
        doc["checks"]
            .as_array()
            .expect("checks")
            .iter()
            .any(|c| c["id"] == "environment.git-repository" && c["status"] == "fail"),
        "{doc}"
    );
}

// ---------------------------------------------------------------------------
// doctor
// ---------------------------------------------------------------------------

#[test]
fn doctor_ids_are_well_formed_unique_and_stable_across_runs() {
    let repo = setup_test_repo();
    let home = TempDir::new().expect("home");
    let ids = |doc: &Value| -> Vec<String> {
        doc["checks"]
            .as_array()
            .expect("checks")
            .iter()
            .map(|c| {
                assert_keys(c, DOCTOR_CHECK_KEYS);
                c["id"].as_str().expect("id").to_string()
            })
            .collect()
    };
    let first = document(&run(repo.path(), home.path(), None, &["doctor", "--json"]));
    let second = document(&run(repo.path(), home.path(), None, &["doctor", "--json"]));
    assert_keys(&first, DOCTOR_KEYS);
    let first_ids = ids(&first);
    for id in &first_ids {
        let (group, check) = id.split_once('.').unwrap_or_else(|| panic!("{id}"));
        let ok = |part: &str| {
            !part.is_empty()
                && part
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        };
        assert!(ok(group) && ok(check), "malformed id `{id}`");
    }
    let mut unique = first_ids.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(
        unique.len(),
        first_ids.len(),
        "duplicate ids: {first_ids:?}"
    );
    let mut again = ids(&second);
    again.sort();
    assert_eq!(unique, again, "the same environment yields the same ids");
}

// ---------------------------------------------------------------------------
// approvals
// ---------------------------------------------------------------------------

#[test]
fn approvals_json_is_versioned_with_entry_keys() {
    use git_paw::supervisor::manual_approvals::{self, ManualApproval};
    let repo = setup_test_repo();
    let home = TempDir::new().expect("home");
    let session = "paw-approvals";
    let log = manual_approvals::log_path(
        repo.path(),
        &git_paw::domain::SessionName::from_recorded(session.to_string()),
    );
    for ts in ["2026-11-01T10:00:00Z", "2026-11-02T09:00:00Z"] {
        manual_approvals::append_line(
            &ManualApproval {
                timestamp: ts.to_string(),
                agent_id: "feat-x".to_string(),
                pattern: "cargo test".to_string(),
                first_seen: true,
                ..git_paw::supervisor::manual_approvals::test_support::manual_approval()
            },
            &log,
        )
        .expect("append");
    }
    let out = run(
        repo.path(),
        home.path(),
        None,
        &["approvals", "--session", session, "--json"],
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    let doc = document(&out);
    assert_keys(&doc, APPROVALS_KEYS);
    let entries = doc["approvals"].as_array().expect("approvals");
    assert_eq!(entries.len(), 1, "{doc}");
    assert_keys(&entries[0], APPROVAL_ENTRY_KEYS);
    assert_eq!(entries[0]["count"], 2);
}

#[test]
fn approvals_json_with_no_log_is_an_empty_array() {
    let repo = setup_test_repo();
    let home = TempDir::new().expect("home");
    let out = run(
        repo.path(),
        home.path(),
        None,
        &["approvals", "--session", "paw-quiet", "--json"],
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    let doc = document(&out);
    assert_keys(&doc, APPROVALS_KEYS);
    assert_eq!(doc["approvals"], serde_json::json!([]));
}

// ---------------------------------------------------------------------------
// list-clis
// ---------------------------------------------------------------------------

#[test]
fn list_clis_json_lists_a_custom_cli_as_custom() {
    let repo = setup_test_repo();
    let home = TempDir::new().expect("home");
    fs::create_dir_all(repo.path().join(".git-paw")).expect("mkdir");
    fs::write(
        repo.path().join(".git-paw/config.toml"),
        "[clis.my-agent]\ncommand = \"cat\"\ndisplay_name = \"My Agent\"\n",
    )
    .expect("write config");
    let out = run(repo.path(), home.path(), None, &["list-clis", "--json"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let doc = document(&out);
    assert_keys(&doc, CLIS_KEYS);
    let clis = doc["clis"].as_array().expect("clis");
    for entry in clis {
        assert_keys(entry, CLI_ENTRY_KEYS);
    }
    let mine = clis
        .iter()
        .find(|c| c["name"] == "my-agent")
        .unwrap_or_else(|| panic!("my-agent is listed: {doc}"));
    assert_eq!(mine["source"], "custom");
    assert_eq!(mine["display_name"], "My Agent");
    assert!(
        Path::new(mine["path"].as_str().expect("path")).is_absolute(),
        "{mine}"
    );
}

#[test]
fn list_clis_json_with_no_cli_is_an_empty_array() {
    // Detection always searches these directories besides PATH.
    let system = ["/usr/bin", "/bin", "/usr/local/bin"];
    if git_paw::detect::known_cli_names()
        .iter()
        .any(|name| system.iter().any(|dir| Path::new(dir).join(name).exists()))
    {
        eprintln!("skipping: a known AI CLI is installed in a system directory");
        return;
    }
    let repo = setup_test_repo();
    let home = TempDir::new().expect("home");
    let out = git_paw(repo.path(), home.path())
        .env("PATH", "/usr/bin:/bin")
        .args(["list-clis", "--json"])
        .output()
        .expect("run");
    assert!(out.status.success(), "{}", text(&out.stderr));
    let doc = document(&out);
    assert_eq!(doc["clis"], serde_json::json!([]));
}

// ---------------------------------------------------------------------------
// config check
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// status (receipt fixtures on a private tmux socket)
// ---------------------------------------------------------------------------

/// A repository with a hand-written session receipt and, optionally, a live
/// tmux session on a private socket.
struct StatusFixture {
    repo: TestRepo,
    home: TempDir,
    tmux: TmuxTestEnv,
    session: String,
}

impl StatusFixture {
    fn new() -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        Self {
            repo: setup_test_repo(),
            home: TempDir::new().expect("home"),
            tmux: TmuxTestEnv::new(),
            session: format!("paw-json-{}-{n}", std::process::id()),
        }
    }

    fn root(&self) -> PathBuf {
        fs::canonicalize(self.repo.path()).expect("canonical root")
    }

    /// Writes an `active` receipt with one `sleep` agent and no broker.
    fn receipt(&self) {
        let json = serde_json::json!({
            "session_name": self.session,
            "repo_path": self.root().to_string_lossy(),
            "project_name": "json",
            "created_at": "2026-05-01T00:00:00Z",
            "status": "active",
            "worktrees": [{
                "branch": "feat/alpha",
                "worktree_path": self.root().join("wt").to_string_lossy(),
                "cli": "sleep",
                "branch_created": true,
                "base_branch": "main",
            }],
        });
        fs::write(
            sessions_dir(self.home.path()).join(format!("{}.json", self.session)),
            serde_json::to_string_pretty(&json).expect("serialize"),
        )
        .expect("write receipt");
    }

    /// Starts the tmux session with one pane running `command`, or the
    /// default shell when `None`, and waits until the pane runs `expect`.
    fn tmux_session(&self, command: Option<&str>, expect: Option<&str>) {
        let mut cmd = Command::new("tmux");
        self.tmux.apply(&mut cmd).args([
            "new-session",
            "-d",
            "-s",
            &self.session,
            "-x",
            "200",
            "-y",
            "50",
        ]);
        if let Some(command) = command {
            cmd.arg(command);
        }
        assert!(cmd.status().expect("tmux").success(), "tmux new-session");
        let Some(expect) = expect else { return };
        helpers::wait_for_pane_command(&self.tmux, &self.session, expect, Duration::from_secs(10));
    }

    fn status_json(&self) -> Value {
        let out = run(
            self.repo.path(),
            self.home.path(),
            Some(&self.tmux),
            &["status", "--json"],
        );
        assert!(out.status.success(), "{}", text(&out.stderr));
        let doc = document(&out);
        assert!(
            doc.get("tmux_running").is_none(),
            "tmux_running is gone: {doc}"
        );
        doc
    }
}

impl Drop for StatusFixture {
    fn drop(&mut self) {
        let mut cmd = Command::new("tmux");
        let _ = self.tmux.apply(&mut cmd).args(["kill-server"]).output();
    }
}

#[test]
fn status_json_without_a_session_is_a_versioned_null_document() {
    let f = StatusFixture::new();
    let doc = f.status_json();
    assert_keys(&doc, NO_SESSION_KEYS);
    assert_eq!(
        doc,
        serde_json::json!({"schema_version": 1, "session": null})
    );
}

#[test]
#[serial]
fn status_json_reports_a_live_terminal_session_as_alive_with_no_broker() {
    if !tmux_available() {
        eprintln!("skipping: tmux not available");
        return;
    }
    let f = StatusFixture::new();
    f.receipt();
    f.tmux_session(Some("sleep 3600"), Some("sleep"));
    let doc = f.status_json();
    assert_keys(&doc, STATUS_KEYS);
    assert_keys(&doc["worktrees"][0], STATUS_WORKTREE_KEYS);
    assert_eq!(doc["session"], f.session.as_str());
    assert_eq!(doc["status"], "active");
    assert_eq!(doc["terminal_alive"], true);
    assert_eq!(doc["broker"], Value::Null, "no broker was recorded");
    assert_eq!(doc["wave"], Value::Null, "no broker answered");
    assert_eq!(
        doc["usage_total"]["cost"],
        Value::Null,
        "no cost was reported"
    );
    assert_eq!(doc["worktrees"][0]["branch"], "feat/alpha");
    assert_eq!(doc["worktrees"][0]["cli"], "sleep");
}

#[test]
#[serial]
fn status_json_reports_exited_agents_in_a_live_terminal_session_as_stopped_and_alive() {
    if !tmux_available() {
        eprintln!("skipping: tmux not available");
        return;
    }
    let f = StatusFixture::new();
    f.receipt();
    // The pane runs a bare shell: the agent CLI exited, the terminal is up.
    f.tmux_session(None, None);
    let doc = f.status_json();
    assert_eq!(doc["status"], "stopped", "{doc}");
    assert_eq!(doc["terminal_alive"], true, "{doc}");
}

#[test]
fn status_json_reports_a_stale_receipt_as_not_alive() {
    let f = StatusFixture::new();
    f.receipt();
    let doc = f.status_json();
    assert_keys(&doc, STATUS_KEYS);
    assert_eq!(doc["status"], "stale", "{doc}");
    assert_eq!(doc["terminal_alive"], false, "{doc}");
}

// ---------------------------------------------------------------------------
// A live session: status broker, add --json and remove --json
// ---------------------------------------------------------------------------

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .expect("bind")
        .local_addr()
        .expect("addr")
        .port()
}

/// Starts a bare broker-enabled session running `cat` on `branches`, and
/// returns its name.
fn start_session(
    repo: &Path,
    home: &Path,
    tmux: &TmuxTestEnv,
    port: u16,
    branches: &str,
) -> String {
    fs::create_dir_all(repo.join(".git-paw")).expect("mkdir");
    fs::write(
        repo.join(".git-paw/config.toml"),
        format!(
            "default_cli = \"cat\"\n\n[clis.cat]\ncommand = \"cat\"\n\n\
             [broker]\nenabled = true\nport = {port}\n"
        ),
    )
    .expect("write config");
    let out = run(
        repo,
        home,
        Some(tmux),
        &["start", "--cli", "cat", "--branches", branches],
    );
    let stdout = text(&out.stdout);
    assert!(
        out.status.success(),
        "start failed; stdout:\n{stdout}\nstderr:\n{}",
        text(&out.stderr)
    );
    stdout
        .lines()
        .find(|l| l.contains("tmux attach -t"))
        .and_then(|l| l.split_whitespace().last())
        .expect("session name in start stdout")
        .to_string()
}

fn kill(tmux: &TmuxTestEnv, session: &str) {
    let mut cmd = Command::new("tmux");
    let _ = tmux
        .apply(&mut cmd)
        .args(["kill-session", "-t", session])
        .output();
}

#[test]
fn add_json_without_a_session_leaves_stdout_empty() {
    let repo = setup_test_repo();
    let home = TempDir::new().expect("home");
    for args in [
        &["add", "feat/x", "--json"][..],
        &["add", "feat/x", "--dry-run", "--json"][..],
    ] {
        let out = run(repo.path(), home.path(), None, args);
        assert!(!out.status.success(), "{args:?} with no session fails");
        assert!(
            out.stdout.is_empty(),
            "{args:?} stdout: {}",
            text(&out.stdout)
        );
        assert!(
            text(&out.stderr).contains("no active session"),
            "{args:?}: {}",
            text(&out.stderr)
        );
    }
}

#[test]
#[serial]
fn a_live_session_reports_its_broker_and_adds_and_removes_agents_as_json() {
    if !tmux_available() {
        eprintln!("skipping: tmux not available");
        return;
    }
    let repo = setup_test_repo();
    let home = TempDir::new().expect("home");
    let tmux = TmuxTestEnv::new();
    let port = free_port();
    let session = start_session(repo.path(), home.path(), &tmux, port, "a");
    let json = |args: &[&str]| run(repo.path(), home.path(), Some(&tmux), args);

    // status: the broker the session recorded, running.
    let status = json(&["status", "--json"]);
    let plan_x = json(&["add", "feat/x", "--cli", "cat", "--dry-run", "--json"]);
    let add_x = json(&["add", "feat/x", "--cli", "cat", "--json"]);
    let remove_x = json(&["remove", "feat/x", "--json"]);
    let add_y = json(&["add", "feat/y", "--cli", "cat", "--json"]);
    let keep_y = json(&["remove", "feat/y", "--keep-worktree", "--json"]);
    // Dirty `a`'s worktree: a plain remove must refuse.
    let wt_a = repo.path().parent().expect("parent").join("repo-a");
    fs::write(wt_a.join("dirty.txt"), "uncommitted").expect("dirty");
    let refused = json(&["remove", "a", "--json"]);
    // A paused session holds the new agent until `git paw start`.
    let pause = json(&["pause"]);
    let add_z = json(&["add", "feat/z", "--cli", "cat", "--json"]);
    kill(&tmux, &session);

    assert!(status.status.success(), "{}", text(&status.stderr));
    let status = document(&status);
    assert_keys(&status, STATUS_KEYS);
    assert_eq!(status["status"], "active", "{status}");
    assert_eq!(status["terminal_alive"], true, "{status}");
    assert_eq!(
        status["broker"],
        serde_json::json!({"url": format!("http://127.0.0.1:{port}"), "state": "running"}),
    );

    assert!(plan_x.status.success(), "{}", text(&plan_x.stderr));
    let plan_x = document(&plan_x);
    assert_keys(&plan_x, ADD_KEYS);
    assert_eq!(plan_x["branch"], "feat/x");
    assert_eq!(plan_x["cli"], "cat");
    assert_eq!(plan_x["dry_run"], true);
    assert_eq!(plan_x["paused"], false);
    assert!(
        PathBuf::from(plan_x["worktree_path"].as_str().expect("path")).is_absolute(),
        "{plan_x}"
    );
    assert!(
        !plan_x["launch_command"]
            .as_str()
            .expect("command")
            .is_empty(),
        "{plan_x}"
    );

    assert!(add_x.status.success(), "{}", text(&add_x.stderr));
    let add_x = document(&add_x);
    assert_keys(&add_x, ADD_KEYS);
    assert_eq!(add_x["dry_run"], false);
    assert!(
        !add_x["launch_command"]
            .as_str()
            .expect("command")
            .is_empty(),
        "{add_x}"
    );
    assert_eq!(
        plan_x["worktree_path"], add_x["worktree_path"],
        "the plan names the worktree the real add creates"
    );
    assert_eq!(add_x["session"], session.as_str());
    assert_eq!(add_x["branch"], "feat/x");
    assert_eq!(add_x["agent_id"], "feat-x");
    assert_eq!(add_x["cli"], "cat");
    assert_eq!(add_x["paused"], false);
    assert!(add_x.get("pane_index").is_none(), "{add_x}");
    let wt_x = PathBuf::from(add_x["worktree_path"].as_str().expect("path"));

    assert!(remove_x.status.success(), "{}", text(&remove_x.stderr));
    let remove_x = document(&remove_x);
    assert_keys(&remove_x, REMOVE_KEYS);
    assert_eq!(remove_x["branch"], "feat/x");
    assert_eq!(remove_x["worktree_kept"], false);
    assert_eq!(
        PathBuf::from(remove_x["worktree_path"].as_str().expect("path")),
        wt_x
    );
    assert!(!wt_x.exists(), "the worktree was removed");

    assert!(add_y.status.success(), "{}", text(&add_y.stderr));
    let wt_y = PathBuf::from(document(&add_y)["worktree_path"].as_str().expect("path"));
    assert!(keep_y.status.success(), "{}", text(&keep_y.stderr));
    let keep_y = document(&keep_y);
    assert_eq!(keep_y["worktree_kept"], true);
    assert!(wt_y.exists(), "--keep-worktree leaves the worktree");

    assert!(!refused.status.success(), "dirty remove refuses");
    assert!(
        refused.stdout.is_empty(),
        "stdout: {}",
        text(&refused.stdout)
    );
    assert!(
        text(&refused.stderr).contains("dirty.txt"),
        "{}",
        text(&refused.stderr)
    );

    assert!(pause.status.success(), "{}", text(&pause.stderr));
    assert!(add_z.status.success(), "{}", text(&add_z.stderr));
    let add_z = document(&add_z);
    assert_eq!(add_z["paused"], true, "{add_z}");
}

// ---------------------------------------------------------------------------
// finish
// ---------------------------------------------------------------------------

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .expect("run git");
    assert!(out.status.success(), "git {args:?}: {}", text(&out.stderr));
    text(&out.stdout).trim().to_string()
}

/// `finish --json` carries the golden keys whether the branch is integrated
/// (exit 0) or refused (exit 3), and leaves stdout empty on a failure.
#[test]
fn finish_json_carries_the_golden_keys_on_success_and_refusal() {
    let home = TempDir::new().expect("home");
    for color in [false, true] {
        let repo = setup_test_repo();
        let root = repo.path();
        git(root, &["branch", "feat/ff"]);
        git(root, &["checkout", "-q", "feat/ff"]);
        fs::write(root.join("ff.txt"), "ff\n").expect("write");
        git(root, &["add", "ff.txt"]);
        git(root, &["commit", "-q", "-m", "ff"]);
        git(root, &["checkout", "-q", "main"]);

        let mut cmd = git_paw(root, home.path());
        if color {
            cmd.env("CLICOLOR_FORCE", "1").env("FORCE_COLOR", "1");
        }
        let out = cmd
            .args(["finish", "feat/ff", "--json"])
            .output()
            .expect("run");
        assert!(out.status.success(), "{}", text(&out.stderr));
        let doc = document(&out);
        assert_keys(&doc, FINISH_KEYS);
        assert_keys(&doc["branches"][0], FINISH_BRANCH_KEYS);

        // `main` now has a commit `feat/old` lacks: refused under ff-only.
        git(root, &["checkout", "-q", "-b", "feat/old", "HEAD~1"]);
        fs::write(root.join("old.txt"), "old\n").expect("write");
        git(root, &["add", "old.txt"]);
        git(root, &["commit", "-q", "-m", "old"]);
        git(root, &["checkout", "-q", "main"]);
        let out = run(root, home.path(), None, &["finish", "feat/old", "--json"]);
        assert_eq!(out.status.code(), Some(3), "{}", text(&out.stderr));
        let doc = document(&out);
        assert_keys(&doc, FINISH_KEYS);
        assert_keys(&doc["branches"][0], FINISH_BRANCH_KEYS);

        let out = run(root, home.path(), None, &["finish", "feat/ghost", "--json"]);
        assert_eq!(out.status.code(), Some(1));
        assert!(out.stdout.is_empty(), "stdout: {}", text(&out.stdout));
    }
}

// ---------------------------------------------------------------------------
// replay
// ---------------------------------------------------------------------------

/// Spec `cli-machine-output`, scenario "Both replay documents carry the
/// schema version", with the golden key sets of both documents.
#[test]
fn both_replay_documents_carry_the_schema_version() {
    let repo = setup_test_repo();
    let home = TempDir::new().expect("home");
    let record = repo.path().join(".git-paw/logs/paw-x-20261018T100000Z");
    fs::create_dir_all(&record).expect("record dir");
    fs::write(
        record.join("manifest.json"),
        r#"{"version":1,"session":"paw-x","repo_path":"/repo","started_at":"2026-10-18T10:00:00Z","agents":[{"agent_id":"feat-a","branch":"feat/a","cli":"codex","worktree_path":"/wt","start_commit":"","attached_at":"2026-10-18T10:00:01Z"}]}"#,
    )
    .expect("manifest");

    let out = run(repo.path(), home.path(), None, &["replay", "--json"]);
    assert!(out.status.success(), "{}", text(&out.stderr));
    let doc = document(&out);
    assert_keys(
        &doc,
        &[
            ("schema_version", Ty::Int),
            ("record", Ty::Str),
            ("session", Ty::Str),
            ("started_at", Ty::Str),
            ("entries", Ty::Arr),
            ("notes", Ty::Arr),
        ],
    );
    let entries = doc["entries"].as_array().expect("entries");
    assert_eq!(entries.len(), 2, "{doc}");
    for entry in entries {
        assert_keys(
            entry,
            &[
                ("at", Ty::Str),
                ("agent", Ty::StrOrNull),
                ("source", Ty::Str),
                ("kind", Ty::Str),
                ("summary", Ty::Str),
                ("repeat", Ty::Int),
            ],
        );
    }

    let out = run(
        repo.path(),
        home.path(),
        None,
        &["replay", "--list", "--json"],
    );
    assert!(out.status.success(), "{}", text(&out.stderr));
    let doc = document(&out);
    assert_keys(&doc, &[("schema_version", Ty::Int), ("records", Ty::Arr)]);
    let listed = &doc["records"][0];
    assert_keys(
        listed,
        &[
            ("name", Ty::Str),
            ("session", Ty::Str),
            ("started_at", Ty::Str),
            ("legacy", Ty::Bool),
            ("sources", Ty::Obj),
            ("agents", Ty::Arr),
        ],
    );
    assert_keys(
        &listed["sources"],
        &[
            ("manifest", Ty::Bool),
            ("events", Ty::Bool),
            ("terminal_capture", Ty::Bool),
        ],
    );
    assert_keys(
        &listed["agents"][0],
        &[
            ("agent_id", Ty::Str),
            ("branch", Ty::Str),
            ("cli", Ty::StrOrNull),
        ],
    );
}
