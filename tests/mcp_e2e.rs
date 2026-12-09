//! End-to-end tests for the `git paw mcp` stdio server.
//!
//! Layer 3 of design D6: spawn the real binary, drive a JSON-RPC lifecycle
//! over stdin/stdout, and assert framing + degradation behaviour. Also covers
//! the live-broker read path (intents/conflicts) against a real broker, and a
//! source-level audit that no agent CLI is ever spawned.
//!
//! No tmux is required — the MCP server never touches tmux.

// Test ergonomics: JSON-RPC helpers take owned `serde_json::Value` params (the
// `json!` call sites build owned values), and the lifecycle test is a single
// linear script.
#![allow(clippy::needless_pass_by_value, clippy::too_many_lines)]

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

mod helpers;
use helpers::{PawChild, spawn_paw_child};

/// Allocates an OS-assigned ephemeral broker port (`bind 127.0.0.1:0`, read
/// back, release), matching `tests/e2e_supervisor_stop.rs::pick_broker_port`.
/// Replaces the former `BASE + (process::id() % N)` scheme (F8 root cause),
/// which keyed the port on the PID modulo a small constant and collided
/// across concurrent test runs.
fn pick_broker_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .expect("bind ephemeral port")
        .local_addr()
        .expect("read local addr")
        .port()
}

/// Initialises a throwaway git repo at `dir` with one commit on `main`.
fn git_init_with_commit(dir: &Path) {
    run_git(dir, &["init", "-q", "-b", "main"]);
    run_git(dir, &["config", "user.email", "t@example.com"]);
    run_git(dir, &["config", "user.name", "Test"]);
    std::fs::write(dir.join("README.md"), "hello\n").unwrap();
    run_git(dir, &["add", "."]);
    run_git(dir, &["commit", "-q", "-m", "init"]);
}

fn run_git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .current_dir(dir)
        .args(args)
        .status()
        .expect("git runs")
        .success();
    assert!(ok, "git {args:?} failed");
}

/// A line-delimited JSON-RPC client driving the spawned MCP server.
struct McpClient {
    /// The server's isolated `HOME` when [`McpClient::spawn`] made one.
    _home: Option<tempfile::TempDir>,
    child: PawChild,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next_id: i64,
    /// Every non-empty line received on stdout (for the "JSON-only" assertion).
    received: Vec<String>,
}

impl McpClient {
    /// Spawns `git paw mcp --repo <repo>` with a fresh tempdir `HOME` and
    /// `XDG_DATA_HOME` / `XDG_CONFIG_HOME` removed, so no user skill override
    /// on the developer's machine reaches the server.
    fn spawn(repo: &Path) -> Self {
        let home = tempfile::tempdir().unwrap();
        let client = Self::spawn_with(repo, home.path(), |_| {});
        Self {
            _home: Some(home),
            ..client
        }
    }

    /// Spawns `git paw mcp --repo <repo>` with `HOME` at `home` and the XDG
    /// overrides removed; `customize` adjusts the command before the
    /// isolation is applied (e.g. a current directory or an ambient env var
    /// the isolation must defeat).
    fn spawn_with(repo: &Path, home: &Path, customize: impl FnOnce(&mut Command)) -> Self {
        let bin = env!("CARGO_BIN_EXE_git-paw");
        let mut command = Command::new(bin);
        customize(&mut command);
        command
            .env("HOME", home)
            .env_remove("XDG_DATA_HOME")
            .env_remove("XDG_CONFIG_HOME")
            .args(["mcp", "--repo", repo.to_str().unwrap()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        let mut child = spawn_paw_child(&mut command);
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Self {
            _home: None,
            child,
            stdin,
            stdout,
            next_id: 0,
            received: Vec::new(),
        }
    }

    fn send_line(&mut self, value: &Value) {
        let line = serde_json::to_string(value).unwrap();
        self.stdin.write_all(line.as_bytes()).unwrap();
        self.stdin.write_all(b"\n").unwrap();
        self.stdin.flush().unwrap();
    }

    /// Reads the next non-empty stdout line, asserting it is valid JSON, and
    /// returns the parsed value.
    fn read_message(&mut self) -> Value {
        loop {
            let mut line = String::new();
            let n = self.stdout.read_line(&mut line).expect("read stdout");
            assert!(n != 0, "server closed stdout before a response was read");
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            self.received.push(trimmed.to_string());
            return serde_json::from_str(trimmed)
                .unwrap_or_else(|e| panic!("stdout line is not valid JSON ({e}): {trimmed}"));
        }
    }

    /// Sends a request and reads messages until the matching id response
    /// arrives (skipping any notifications).
    fn request(&mut self, method: &str, params: Value) -> Value {
        self.next_id += 1;
        let id = self.next_id;
        self.send_line(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        }));
        loop {
            let msg = self.read_message();
            if msg.get("id").and_then(Value::as_i64) == Some(id) {
                return msg;
            }
            // Otherwise it is a notification; keep reading.
        }
    }

    fn notify(&mut self, method: &str, params: Value) {
        self.send_line(&json!({ "jsonrpc": "2.0", "method": method, "params": params }));
    }

    /// Performs the MCP initialize handshake and returns the result object.
    fn initialize(&mut self) -> Value {
        let resp = self.request(
            "initialize",
            json!({
                "protocolVersion": "2025-06-18",
                "capabilities": {},
                "clientInfo": { "name": "git-paw-e2e", "version": "0" },
            }),
        );
        self.notify("notifications/initialized", json!({}));
        resp.get("result").cloned().expect("initialize result")
    }

    /// Calls a tool and returns the `result` object.
    fn call_tool(&mut self, name: &str, arguments: Value) -> Value {
        let resp = self.request(
            "tools/call",
            json!({ "name": name, "arguments": arguments }),
        );
        resp.get("result")
            .cloned()
            .unwrap_or_else(|| panic!("tools/call {name} returned no result: {resp}"))
    }

    /// Closes stdin and asserts the process exits 0 within `timeout`.
    fn shutdown_and_assert_clean_exit(mut self, timeout: Duration) {
        // Dropping stdin closes the server's input → EOF → clean exit.
        drop(self.stdin);
        let start = Instant::now();
        loop {
            if let Some(status) = self.child.try_wait().expect("try_wait") {
                assert!(
                    status.success(),
                    "server exited non-zero on stdin EOF: {status}"
                );
                return;
            }
            if start.elapsed() > timeout {
                let _ = self.child.kill();
                panic!("server did not exit within {timeout:?} after stdin EOF");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

#[test]
fn full_lifecycle_initialize_list_call_shutdown() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("proj");
    std::fs::create_dir(&repo).unwrap();
    git_init_with_commit(&repo);

    let mut client = McpClient::spawn(&repo);

    // initialize → advertises protocol version + tools capability.
    let init = client.initialize();
    assert!(
        init.get("protocolVersion").is_some(),
        "missing protocolVersion: {init}"
    );
    assert!(
        init.pointer("/capabilities/tools").is_some(),
        "server must advertise tools capability: {init}"
    );
    assert!(
        init.pointer("/serverInfo/name").is_some(),
        "missing serverInfo: {init}"
    );

    // tools/list → every tool carries a name + inputSchema (object root).
    let list = client.request("tools/list", json!({}));
    let tools = list
        .pointer("/result/tools")
        .and_then(Value::as_array)
        .expect("tools array");
    let names: Vec<&str> = tools
        .iter()
        .filter_map(|t| t.get("name").and_then(Value::as_str))
        .collect();
    for expected in [
        "get_intents",
        "get_intent",
        "get_conflicts",
        "get_adrs",
        "get_adr",
        "get_test_strategy",
        "get_security_checklist",
        "get_dod",
        "check_dod",
        "get_constitution",
        "get_specs",
        "get_spec",
        "get_tasks",
        "get_task",
        "get_dependency_graph",
        "get_skill",
        "get_session_status",
        "get_session_summary",
        "get_learnings",
        "get_branches",
        "get_recent_commits",
        "get_diff",
    ] {
        assert!(
            names.contains(&expected),
            "tools/list missing {expected}: {names:?}"
        );
    }
    for tool in tools {
        let schema = tool.get("inputSchema").expect("inputSchema present");
        assert_eq!(
            schema.get("type").and_then(Value::as_str),
            Some("object"),
            "inputSchema root type must be object for {:?}",
            tool.get("name")
        );
    }

    // Cold repo: coordination + session degrade to empty/null.
    let intents = client.call_tool("get_intents", json!({}));
    assert_eq!(
        intents.pointer("/structuredContent/intents"),
        Some(&json!([])),
        "cold repo get_intents must be empty: {intents}"
    );
    let conflicts = client.call_tool("get_conflicts", json!({}));
    assert_eq!(
        conflicts.pointer("/structuredContent/conflicts"),
        Some(&json!([]))
    );
    let session = client.call_tool("get_session_status", json!({}));
    assert_eq!(
        session.pointer("/structuredContent/session"),
        Some(&json!(null)),
        "cold repo session must be null: {session}"
    );
    let dod = client.call_tool("get_dod", json!({}));
    assert_eq!(
        dod.pointer("/structuredContent/content"),
        Some(&json!(null))
    );

    // Git tools work without any session.
    let branches = client.call_tool("get_branches", json!({}));
    let bs = branches
        .pointer("/structuredContent/branches")
        .and_then(Value::as_array)
        .expect("branches array");
    assert!(
        bs.iter()
            .any(|b| b.get("name").and_then(Value::as_str) == Some("main"))
    );

    // get_skill renders the embedded coordination skill.
    let skill = client.call_tool("get_skill", json!({ "name": "coordination" }));
    let content = skill
        .pointer("/structuredContent/skill/content")
        .and_then(Value::as_str)
        .expect("rendered skill content");
    assert!(!content.is_empty());
    assert!(
        !content.contains("{{BRANCH_ID}}"),
        "placeholders should be substituted in rendered skill"
    );

    // Unknown skill → null payload + message, NOT a transport error.
    let unknown_skill = client.call_tool("get_skill", json!({ "name": "does-not-exist" }));
    assert_eq!(
        unknown_skill.pointer("/structuredContent/skill"),
        Some(&json!(null))
    );

    // Unknown tool → JSON-RPC error, server keeps running.
    let resp = client.request(
        "tools/call",
        json!({ "name": "no_such_tool", "arguments": {} }),
    );
    assert!(
        resp.get("error").is_some(),
        "unknown tool must yield an error: {resp}"
    );
    // Server still alive: a follow-up request succeeds.
    let after = client.call_tool("get_branches", json!({}));
    assert!(after.pointer("/structuredContent/branches").is_some());

    // Every stdout line we observed was valid JSON (asserted in read_message).
    assert!(!client.received.is_empty());

    client.shutdown_and_assert_clean_exit(Duration::from_secs(2));
}

/// `mcp-agent-publish` "Publish tools act as the calling agent only": a
/// server resolved to the main working tree is a root session and publishes
/// as `supervisor`, never as an agent derived from the default branch (the
/// phantom `agent-main`). Asserted against a live broker's log by the unit
/// test `mcp::tools::publish::tests::a_root_session_publishes_worker_events_as_supervisor`.
///
/// This is the "server keeps running" half, which needs the real spawned
/// binary: with no session there is no broker, so the publish degrades to an
/// MCP-level error that names the missing broker — not a refusal to publish
/// from the main working tree — and the server keeps serving.
#[test]
fn a_root_session_publish_without_a_broker_errors_and_the_server_keeps_running() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("proj");
    std::fs::create_dir(&repo).unwrap();
    git_init_with_commit(&repo);

    let mut client = McpClient::spawn(&repo);
    client.initialize();

    let resp = client.request(
        "tools/call",
        json!({ "name": "publish_status", "arguments": { "message": "booting" } }),
    );
    let error = resp
        .get("error")
        .unwrap_or_else(|| panic!("publishing with no broker must error: {resp}"));
    let message = error
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or_default();
    assert!(
        message.contains("no active broker"),
        "the error should name the missing broker: {resp}"
    );
    assert!(
        !message.contains("main working tree"),
        "a root session is not refused for being the main working tree: {resp}"
    );

    // Server still alive: a follow-up request succeeds.
    let after = client.call_tool("get_branches", json!({}));
    assert!(after.pointer("/structuredContent/branches").is_some());

    client.shutdown_and_assert_clean_exit(Duration::from_secs(2));
}

#[test]
fn cold_repo_specs_and_learnings_are_empty() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("proj");
    std::fs::create_dir(&repo).unwrap();
    git_init_with_commit(&repo);

    let mut client = McpClient::spawn(&repo);
    client.initialize();

    let specs = client.call_tool("get_specs", json!({}));
    assert_eq!(specs.pointer("/structuredContent/specs"), Some(&json!([])));

    let learnings = client.call_tool("get_learnings", json!({}));
    let sections = learnings
        .pointer("/structuredContent/sections")
        .and_then(Value::as_array)
        .expect("sections array");
    assert!(
        sections.iter().all(|s| s
            .pointer("/entries")
            .and_then(Value::as_array)
            .unwrap()
            .is_empty()),
        "cold repo learnings sections must all be empty"
    );

    client.shutdown_and_assert_clean_exit(Duration::from_secs(2));
}

#[test]
fn invalid_spec_type_exits_nonzero_with_clear_message() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("proj");
    std::fs::create_dir(&repo).unwrap();
    git_init_with_commit(&repo);
    std::fs::create_dir(repo.join(".git-paw")).unwrap();
    std::fs::write(
        repo.join(".git-paw/config.toml"),
        "[specs]\ntype = \"unrecognised\"\n",
    )
    .unwrap();

    let bin = env!("CARGO_BIN_EXE_git-paw");
    let home = tempfile::tempdir().unwrap();
    let output = Command::new(bin)
        .env("HOME", home.path())
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .args(["mcp", "--repo", repo.to_str().unwrap()])
        .stdin(Stdio::null())
        .output()
        .expect("run git paw mcp");

    assert!(
        !output.status.success(),
        "invalid [specs].type must exit non-zero"
    );
    let stderr = String::from_utf8_lossy(&output.stderr).to_lowercase();
    assert!(
        stderr.contains("invalid") && stderr.contains("specs"),
        "stderr should identify the invalid spec type, got: {stderr}"
    );
}

// mcp-server "Hard errors only for malformed configuration" / "Project
// knowledge tools" — Scenario: A Superpowers repository is served.
#[test]
fn superpowers_repo_starts_serves_and_renders_skill() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("proj");
    std::fs::create_dir(&repo).unwrap();
    git_init_with_commit(&repo);
    std::fs::create_dir(repo.join(".git-paw")).unwrap();
    std::fs::write(
        repo.join(".git-paw/config.toml"),
        "[specs]\ntype = \"superpowers\"\ndir = \"docs/superpowers/plans\"\n",
    )
    .unwrap();
    let plans_dir = repo.join("docs/superpowers/plans");
    std::fs::create_dir_all(&plans_dir).unwrap();
    std::fs::write(
        plans_dir.join("2026-01-01-add-auth.md"),
        "# Add auth Implementation Plan\n\n\
         **Goal:** Add token auth to the API\n\n\
         ---\n\n\
         ### Task 1: Validation\n\n\
         - [ ] **Step 1: Write the failing test**\n",
    )
    .unwrap();

    // `git paw mcp` starts and serves rather than exiting non-zero.
    let mut client = McpClient::spawn(&repo);
    client.initialize();

    // get_specs() lists the plan with backend "superpowers".
    let specs = client.call_tool("get_specs", json!({}));
    let entries = specs
        .pointer("/structuredContent/specs")
        .and_then(Value::as_array)
        .expect("specs array");
    assert_eq!(entries.len(), 1, "one entry for the in-scope plan");
    assert_eq!(
        entries[0].get("backend").and_then(Value::as_str),
        Some("superpowers")
    );

    // get_skill renders the Superpowers spec-path doctrine, not the
    // no-backend sentinel.
    let skill = client.call_tool("get_skill", json!({ "name": "supervisor" }));
    let content = skill
        .pointer("/structuredContent/skill/content")
        .and_then(Value::as_str)
        .expect("rendered skill content");
    assert!(
        content.contains("docs/superpowers/plans"),
        "skill content should render the Superpowers spec-path doctrine: {content}"
    );
    assert!(
        !content.contains("no spec backend resolved for this session"),
        "skill content should not fall back to the no-backend sentinel: {content}"
    );

    client.shutdown_and_assert_clean_exit(Duration::from_secs(2));
}

#[test]
fn optional_parameters_are_marked_optional_in_schema() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("proj");
    std::fs::create_dir(&repo).unwrap();
    git_init_with_commit(&repo);

    let mut client = McpClient::spawn(&repo);
    client.initialize();
    let list = client.request("tools/list", json!({}));
    let tools = list
        .pointer("/result/tools")
        .and_then(Value::as_array)
        .expect("tools array");
    let commits = tools
        .iter()
        .find(|t| t.get("name").and_then(Value::as_str) == Some("get_recent_commits"))
        .expect("get_recent_commits tool");
    let required: Vec<&str> = commits
        .pointer("/inputSchema/required")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    assert!(
        required.contains(&"branch"),
        "branch must be required: {required:?}"
    );
    assert!(
        !required.contains(&"limit"),
        "limit (with a default) must be optional: {required:?}"
    );

    client.shutdown_and_assert_clean_exit(Duration::from_secs(2));
}

#[test]
fn non_git_repo_exits_nonzero_with_clear_message() {
    let tmp = tempfile::tempdir().unwrap();
    let not_repo = tmp.path().join("plain");
    std::fs::create_dir(&not_repo).unwrap();

    let bin = env!("CARGO_BIN_EXE_git-paw");
    let home = tempfile::tempdir().unwrap();
    let output = Command::new(bin)
        .env("HOME", home.path())
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .args(["mcp", "--repo", not_repo.to_str().unwrap()])
        .stdin(Stdio::null())
        .output()
        .expect("run git paw mcp");

    assert!(
        !output.status.success(),
        "non-git --repo must exit non-zero"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.to_lowercase().contains("not a git repository"),
        "stderr should explain the failure, got: {stderr}"
    );
}

#[test]
fn no_agent_cli_binary_is_spawned_anywhere_in_mcp_module() {
    // Guardrail (spec: no agent CLI as inference backend): the only external
    // process `src/mcp/` may spawn is `git`. Assert no Command::new(...) targets
    // an agent CLI binary across the module tree.
    let mcp_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join("mcp");
    let forbidden = [
        "claude",
        "claude-oss",
        "gemini",
        "codex",
        "aider",
        "opencode",
        "vibe",
        "amp",
        "qwen",
    ];
    let mut offenders = Vec::new();
    visit_rs(&mcp_dir, &mut |path, contents| {
        for bin in forbidden {
            let needle = format!("Command::new(\"{bin}\"");
            if contents.contains(&needle) {
                offenders.push(format!("{}: spawns {bin}", path.display()));
            }
        }
    });
    assert!(
        offenders.is_empty(),
        "agent CLI spawn(s) found under src/mcp/: {offenders:?}"
    );
}

fn visit_rs(dir: &Path, f: &mut impl FnMut(&Path, &str)) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            visit_rs(&path, f);
        } else if path.extension().is_some_and(|e| e == "rs")
            && let Ok(contents) = std::fs::read_to_string(&path)
        {
            f(&path, &contents);
        }
    }
}

// --- Active-session read path against a real broker -----------------------

use git_paw::broker::delivery::publish_message;
use git_paw::broker::messages::{BrokerMessage, FileIntent, IntentPayload};
use git_paw::broker::{BrokerState, WatchTarget, start_broker_with};
use git_paw::config::BrokerConfig;
use git_paw::mcp::RepoContext;
use git_paw::mcp::query;

fn intent_msg(agent: &str, files: &[&str], summary: &str) -> BrokerMessage {
    BrokerMessage::Intent {
        agent_id: agent.to_string(),
        payload: IntentPayload {
            files: files
                .iter()
                .map(|f| FileIntent::Path((*f).to_string()))
                .collect(),
            summary: summary.to_string(),
            valid_for_seconds: 600,
        },
    }
}

#[test]
fn active_broker_populates_intents_and_conflicts() {
    let tmp = tempfile::tempdir().unwrap();
    let config = BrokerConfig {
        enabled: true,
        port: Some(pick_broker_port()),
        bind: "127.0.0.1".to_string(),
        ..Default::default()
    };
    let state = BrokerState::new(None);
    let wt = |a: &str| WatchTarget {
        agent_id: a.to_string(),
        cli: "claude".to_string(),
        worktree_path: tmp.path().to_path_buf(),
        ..Default::default()
    };
    // Skip gracefully if the port is busy locally.
    let Ok(handle) =
        start_broker_with(&config, state, vec![wt("feat-a"), wt("feat-b")], None, 3600)
    else {
        return;
    };

    // Two agents declaring overlapping intent on the same file → forward conflict.
    publish_message(
        &handle.state,
        &intent_msg("feat-a", &["src/shared.rs"], "edit shared"),
    );
    publish_message(
        &handle.state,
        &intent_msg("feat-b", &["src/shared.rs"], "also edit shared"),
    );

    let ctx = RepoContext {
        root: tmp.path().to_path_buf(),
        git_paw_dir: None,
        broker_url: Some(handle.url.clone()),
        server_name: "git-paw".to_string(),
        is_main_worktree: false,
        allow_repo_writes: false,
        authority: None,
        ..Default::default()
    };

    let intents = query::intents::active_intents(&ctx);
    assert_eq!(
        intents.len(),
        2,
        "both active intents should be read over HTTP"
    );
    assert!(intents.iter().any(|i| i.branch_id == "feat-a"));
    assert!(
        intents
            .iter()
            .any(|i| i.files.contains(&"src/shared.rs".to_string()))
    );

    // Single-agent lookup.
    let one = query::intents::intent_for(&ctx, "feat-b").expect("feat-b intent");
    assert_eq!(one.summary, "also edit shared");

    // Conflict reconstruction detects the overlap.
    let conflicts = query::conflicts::conflicts(&ctx);
    assert_eq!(
        conflicts.len(),
        1,
        "overlapping intents should yield one conflict"
    );
    assert_eq!(
        conflicts[0].branches,
        ["feat-a".to_string(), "feat-b".to_string()]
    );
    assert!(
        conflicts[0]
            .files
            .iter()
            .any(|f| f.contains("src/shared.rs"))
    );
}

// --- mcp-server: event wait tool + session wave ---------------------------

/// Builds a broker and a `RepoContext` pointing at it. Returns `None` when
/// the port is busy, which makes the caller inconclusive rather than failing.
fn broker_and_ctx(stall_minutes: u64) -> Option<(git_paw::broker::BrokerHandle, RepoContext)> {
    let tmp = tempfile::tempdir().ok()?;
    let config = BrokerConfig {
        enabled: true,
        port: Some(pick_broker_port()),
        bind: "127.0.0.1".to_string(),
        wave_stall_minutes: Some(stall_minutes),
        ..Default::default()
    };
    let handle = start_broker_with(&config, BrokerState::new(None), Vec::new(), None, 3600).ok()?;
    let ctx = RepoContext {
        root: tmp.path().to_path_buf(),
        git_paw_dir: None,
        broker_url: Some(handle.url.clone()),
        server_name: "git-paw".to_string(),
        is_main_worktree: false,
        allow_repo_writes: false,
        authority: None,
        ..Default::default()
    };
    // The temp dir only has to outlive the context's root path, which nothing
    // in these tests reads from disk.
    std::mem::forget(tmp);
    Some((handle, ctx))
}

fn status_msg(agent: &str, status: &str) -> BrokerMessage {
    BrokerMessage::Status {
        agent_id: agent.to_string(),
        payload: git_paw::broker::messages::StatusPayload {
            status: status.to_string(),
            ..Default::default()
        },
    }
}

/// `mcp-server` scenario "Waiting returns new entries": a publish during the
/// wait reaches the caller before the timeout, with the cursor advanced.
#[test]
fn wait_for_events_returns_an_entry_published_during_the_wait() {
    let Some((handle, ctx)) = broker_and_ctx(30) else {
        return;
    };
    // Seed the log to sequence 4.
    for n in 0..4 {
        publish_message(
            &handle.state,
            &status_msg(&format!("feat-seed{n}"), "working"),
        );
    }

    let publisher = std::sync::Arc::clone(&handle.state);
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(400));
        publish_message(&publisher, &status_msg("feat-late", "working"));
    });

    let started = std::time::Instant::now();
    let snapshot = query::events::wait_for_events(&ctx, 4, 30);

    assert!(!snapshot.no_session);
    assert_eq!(snapshot.entries.len(), 1, "exactly the new entry");
    assert_eq!(snapshot.last_seq, 5);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(20),
        "the wait must end on the publish, not run to the 30s timeout"
    );
}

/// `mcp-server` scenario "A timed-out wait still reports the wave": the whole
/// point of carrying the wave — a waiter that learned nothing new still
/// learns the wave has stalled.
#[test]
fn a_timed_out_wait_still_reports_a_stalled_wave() {
    let Some((handle, ctx)) = broker_and_ctx(1) else {
        return;
    };
    for n in 0..9 {
        publish_message(
            &handle.state,
            &status_msg(&format!("feat-seed{n}"), "working"),
        );
    }
    let aged = handle.state.wave_status().last_progress_unix_secs - 600;
    handle.state.set_last_progress_unix_secs(aged);

    let snapshot = query::events::wait_for_events(&ctx, 9, 2);

    assert!(snapshot.entries.is_empty(), "nothing was published");
    assert_eq!(snapshot.last_seq, 9, "the cursor must not rewind");
    let wave = snapshot
        .wave
        .expect("a reachable broker must report its wave");
    assert!(
        wave.stalled,
        "the wave is ten minutes idle under a 1m threshold"
    );
}

/// `mcp-server` scenario "A restarted broker is visible to the caller":
/// `wait_for_events` passes the serving broker's epoch through, and a
/// replacement broker reports a different one — the client's signal that
/// its cursor is stale and must go back to 0.
#[test]
fn wait_for_events_reports_an_epoch_that_changes_with_the_broker() {
    let Some((first, first_ctx)) = broker_and_ctx(30) else {
        return;
    };
    publish_message(&first.state, &status_msg("feat-a", "working"));

    let snapshot = query::events::wait_for_events(&first_ctx, 0, 1);
    let epoch = snapshot.epoch.expect("a reachable broker names itself");
    assert_eq!(epoch, first.state.epoch());

    let Some((second, second_ctx)) = broker_and_ctx(30) else {
        return;
    };
    let after = query::events::wait_for_events(&second_ctx, 0, 1);

    assert_ne!(
        after.epoch.expect("epoch"),
        epoch,
        "a different broker must be distinguishable, or a client keeps a \
         cursor that silently skips everything the new broker appends"
    );
    drop(second);
}

/// `mcp-server` scenario "Stalled wave reaches the orchestrator":
/// `get_session_status` carries the same wave object.
#[test]
fn get_session_status_reports_a_stalled_wave() {
    let repo = tempfile::tempdir().unwrap();
    git_init_with_commit(repo.path());

    let config = BrokerConfig {
        enabled: true,
        port: Some(pick_broker_port()),
        bind: "127.0.0.1".to_string(),
        wave_stall_minutes: Some(1),
        ..Default::default()
    };
    let Ok(handle) = start_broker_with(&config, BrokerState::new(None), Vec::new(), None, 3600)
    else {
        return;
    };
    let aged = handle.state.wave_status().last_progress_unix_secs - 600;
    handle.state.set_last_progress_unix_secs(aged);

    // A session receipt the MCP session read can resolve, in a sessions
    // directory of this test's own — no `HOME` mutation, which would reach
    // every other test sharing this process.
    let sessions = tempfile::tempdir().unwrap();
    let sessions_dir = sessions.path();
    let canonical = repo.path().canonicalize().unwrap();
    std::fs::write(
        sessions_dir.join("paw-wave.json"),
        serde_json::json!({
            "session_name": "paw-wave",
            "repo_path": canonical.to_string_lossy(),
            "project_name": "wave",
            "created_at": "2026-05-01T00:00:00Z",
            "status": "active",
            "worktrees": [],
            "broker_port": config.port,
            "broker_bind": "127.0.0.1",
        })
        .to_string(),
    )
    .unwrap();

    let ctx = RepoContext {
        root: canonical,
        git_paw_dir: None,
        broker_url: Some(handle.url.clone()),
        server_name: "git-paw".to_string(),
        is_main_worktree: false,
        allow_repo_writes: false,
        authority: None,
        ..Default::default()
    };

    let snapshot = query::session::session_status_in(&ctx, sessions_dir)
        .expect("the seeded session must resolve");
    let wave = snapshot
        .wave
        .expect("a reachable broker must report its wave");
    assert!(wave.stalled, "got {wave:?}");
}

// ---------------------------------------------------------------------------
// mcp-server: "get_skill reports the source the production resolver chose".
// ---------------------------------------------------------------------------

/// The user skill-override directory `git-paw` reads for a process whose
/// `HOME` is `home` and whose `XDG_CONFIG_HOME` is unset.
fn user_skills_dir(home: &Path) -> std::path::PathBuf {
    let config = if cfg!(target_os = "macos") {
        home.join("Library").join("Application Support")
    } else {
        home.join(".config")
    };
    config.join("git-paw").join("agent-skills")
}

/// Writes `<level_dir>/<name>/SKILL.md` with valid frontmatter and `body`.
fn write_skill(level_dir: &Path, name: &str, body: &str) {
    let dir = level_dir.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: override\n---\n\n{body}"),
    )
    .unwrap();
}

/// Calls `get_skill(name)` and returns `(source, content)`.
fn get_skill(client: &mut McpClient, name: &str) -> (String, String) {
    let resp = client.call_tool("get_skill", json!({ "name": name }));
    let field = |f: &str| {
        resp.pointer(&format!("/structuredContent/skill/{f}"))
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("get_skill({name}) has no {f}: {resp}"))
            .to_string()
    };
    (field("source"), field("content"))
}

/// A repository with one commit, under a fresh tempdir.
fn repo_fixture() -> (tempfile::TempDir, std::path::PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("proj");
    std::fs::create_dir(&repo).unwrap();
    git_init_with_commit(&repo);
    (tmp, repo)
}

/// The repository's commit, refs and working-tree status. The file
/// [`snapshot`] skips `.git`, so this is what shows a write to git itself.
fn git_state(repo: &Path) -> [String; 3] {
    let out = |args: &[&str]| {
        let o = Command::new("git")
            .current_dir(repo)
            .args(args)
            .output()
            .expect("git runs");
        assert!(o.status.success(), "git {args:?} failed");
        String::from_utf8(o.stdout).expect("git output is UTF-8")
    };
    [
        out(&["rev-parse", "HEAD"]),
        out(&["for-each-ref"]),
        out(&["status", "--porcelain"]),
    ]
}

/// Every file under `dir`, recursively, with its length. `.git` is skipped:
/// git can tidy it in the background after a commit, so files there come and
/// go while the walk runs.
fn snapshot(dir: &Path) -> Vec<(std::path::PathBuf, u64)> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for entry in std::fs::read_dir(&d).unwrap().flatten() {
            let path = entry.path();
            if entry.file_name() == ".git" {
                continue;
            }
            if path.is_dir() {
                stack.push(path);
            } else {
                out.push((path.clone(), entry.metadata().unwrap().len()));
            }
        }
    }
    out.sort();
    out
}

#[test]
fn get_skill_reports_a_user_override_as_user_override() {
    let (_tmp, repo) = repo_fixture();
    let home = tempfile::tempdir().unwrap();
    write_skill(
        &user_skills_dir(home.path()),
        "coordination",
        "USER-OVERRIDE-MARKER",
    );

    let mut client = McpClient::spawn_with(&repo, home.path(), |_| {});
    client.initialize();
    let (source, content) = get_skill(&mut client, "coordination");
    assert_eq!(source, "user_override");
    assert!(content.contains("USER-OVERRIDE-MARKER"), "{content}");
    client.shutdown_and_assert_clean_exit(Duration::from_secs(10));
}

#[test]
fn get_skill_with_repo_reads_that_repositorys_override_from_an_outside_cwd() {
    let (tmp, repo) = repo_fixture();
    write_skill(
        &repo.join(".agents").join("skills"),
        "coordination",
        "REPO-OVERRIDE-MARKER",
    );
    let outside = tmp.path().join("elsewhere");
    std::fs::create_dir(&outside).unwrap();
    let home = tempfile::tempdir().unwrap();

    let mut client = McpClient::spawn_with(&repo, home.path(), |c| {
        c.current_dir(&outside);
    });
    client.initialize();
    let (source, content) = get_skill(&mut client, "coordination");
    assert_eq!(source, "standard");
    assert!(content.contains("REPO-OVERRIDE-MARKER"), "{content}");
    client.shutdown_and_assert_clean_exit(Duration::from_secs(10));
}

#[test]
fn get_skill_in_a_linked_worktree_ignores_the_worktrees_override() {
    let (tmp, repo) = repo_fixture();
    let linked = tmp.path().join("linked");
    run_git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feat/x",
            linked.to_str().unwrap(),
        ],
    );
    write_skill(
        &linked.join(".agents").join("skills"),
        "coordination",
        "WORKTREE-ONLY-MARKER",
    );
    let home = tempfile::tempdir().unwrap();

    let mut client = McpClient::spawn_with(&linked, home.path(), |_| {});
    client.initialize();
    let (source, content) = get_skill(&mut client, "coordination");
    assert_eq!(source, "embedded");
    assert!(!content.contains("WORKTREE-ONLY-MARKER"));
    client.shutdown_and_assert_clean_exit(Duration::from_secs(10));
}

#[test]
fn get_skill_with_no_override_reports_embedded_and_writes_nothing() {
    let (tmp, repo) = repo_fixture();
    let home = tempfile::tempdir().unwrap();
    let before = (snapshot(tmp.path()), snapshot(home.path()));
    let git_before = git_state(&repo);

    let mut client = McpClient::spawn_with(&repo, home.path(), |_| {});
    client.initialize();
    let (source, _) = get_skill(&mut client, "coordination");
    assert_eq!(source, "embedded");
    client.shutdown_and_assert_clean_exit(Duration::from_secs(10));

    assert_eq!(before, (snapshot(tmp.path()), snapshot(home.path())));
    assert_eq!(git_before, git_state(&repo), "HEAD, refs or status changed");
}

/// skill-agent / *The cli-setup skill is not overridable*: served embedded
/// with a repository override (and a user override) present.
#[test]
fn get_skill_serves_cli_setup_embedded_despite_overrides() {
    let (_tmp, repo) = repo_fixture();
    write_skill(
        &repo.join(".agents").join("skills"),
        "cli-setup",
        "REPO-CLI-SETUP-MARKER",
    );
    let home = tempfile::tempdir().unwrap();
    write_skill(
        &user_skills_dir(home.path()),
        "cli-setup",
        "USER-CLI-SETUP-MARKER",
    );

    let mut client = McpClient::spawn_with(&repo, home.path(), |_| {});
    client.initialize();
    let (source, content) = get_skill(&mut client, "cli-setup");
    assert_eq!(source, "embedded");
    assert!(!content.contains("CLI-SETUP-MARKER"));
    assert!(content.contains("git paw setup-cli"));
    client.shutdown_and_assert_clean_exit(Duration::from_secs(10));
}

/// core-ci-hygiene / *Binary tests also remove `XDG_CONFIG_HOME`*, scenario "A
/// real user override does not change a binary test's output": an ambient
/// `XDG_CONFIG_HOME` holding a coordination override is defeated by the
/// standard isolation.
#[test]
fn an_ambient_xdg_config_home_override_does_not_reach_a_binary_test() {
    let (_tmp, repo) = repo_fixture();
    let ambient = tempfile::tempdir().unwrap();
    write_skill(
        &ambient.path().join("git-paw").join("agent-skills"),
        "coordination",
        "AMBIENT-OVERRIDE-MARKER",
    );
    let home = tempfile::tempdir().unwrap();

    let mut client = McpClient::spawn_with(&repo, home.path(), |c| {
        c.env("XDG_CONFIG_HOME", ambient.path());
    });
    client.initialize();
    let (source, content) = get_skill(&mut client, "coordination");
    assert_eq!(source, "embedded");
    assert!(!content.contains("AMBIENT-OVERRIDE-MARKER"));
    client.shutdown_and_assert_clean_exit(Duration::from_secs(10));
}

/// skill-agent scenario "A path-shaped skill name never reads outside the
/// override directories": `get_skill` answers `skill: null`.
#[test]
fn get_skill_with_a_path_shaped_name_reads_nothing_outside_the_override_dirs() {
    let (_tmp, repo) = repo_fixture();
    // `<repo>/.agents/skills/../x/SKILL.md` is `<repo>/.agents/x/SKILL.md`.
    write_skill(&repo.join(".agents"), "x", "ESCAPED-MARKER");
    let home = tempfile::tempdir().unwrap();

    let mut client = McpClient::spawn_with(&repo, home.path(), |_| {});
    client.initialize();
    for name in ["../x", "..", "a/b"] {
        let resp = client.call_tool("get_skill", json!({ "name": name }));
        assert_eq!(
            resp.pointer("/structuredContent/skill"),
            Some(&json!(null)),
            "{name}: {resp}"
        );
        assert!(!resp.to_string().contains("ESCAPED-MARKER"), "{resp}");
    }
    client.shutdown_and_assert_clean_exit(Duration::from_secs(10));
}

/// `mcp-server` scenarios "A delegate's MCP server has no root tools" and "A
/// by-name call is refused": a server started with `GIT_PAW_DELEGATE` at the
/// main working tree of a repository that consents to repository writes
/// advertises none of the root-only or write tools, and refuses one by name.
#[test]
fn a_delegates_mcp_server_has_no_root_tools() {
    let (_tmp, repo) = repo_fixture();
    std::fs::create_dir_all(repo.join(".git-paw")).unwrap();
    std::fs::write(
        repo.join(".git-paw/config.toml"),
        "[mcp]\nallow_repo_writes = true\n",
    )
    .unwrap();
    let home = tempfile::tempdir().unwrap();
    let mut client = McpClient::spawn_with(&repo, home.path(), |cmd| {
        cmd.env("GIT_PAW_DELEGATE", "explorer");
    });
    client.initialize();
    let list = client.request("tools/list", json!({}));
    let names: Vec<String> = list["result"]["tools"]
        .as_array()
        .expect("tools array")
        .iter()
        .filter_map(|t| t["name"].as_str().map(str::to_string))
        .collect();
    for root_only in [
        "publish_verified",
        "publish_feedback",
        "start_session",
        "pause_session",
        "stop_session",
        "purge_session",
        "create_spec",
        "write_spec_artifact",
        "publish_status",
        "publish_artifact",
        "publish_blocked",
        "publish_question",
    ] {
        assert!(
            !names.iter().any(|n| n == root_only),
            "{root_only} advertised inside a delegate run: {names:?}"
        );
    }
    let resp = client.request(
        "tools/call",
        json!({ "name": "publish_verified", "arguments": { "agent_id": "feat-x", "message": "ok" } }),
    );
    let message = resp["error"]["message"].as_str().unwrap_or_default();
    assert!(message.contains("delegate run"), "{resp}");
    let resp = client.request(
        "tools/call",
        json!({ "name": "publish_status", "arguments": { "status": "working" } }),
    );
    let message = resp["error"]["message"].as_str().unwrap_or_default();
    assert!(message.contains("delegate run"), "{resp}");
    assert!(
        names.iter().any(|n| n == "get_session_status"),
        "read tools stay: {names:?}"
    );
    client.shutdown_and_assert_clean_exit(Duration::from_secs(10));
}

// ---------------------------------------------------------------------------
// mcp-server: "Session status reports the session mode in coordinated terms"
// and skill-agent: "The supervisor skill name is a deprecated alias".
// ---------------------------------------------------------------------------

/// The snapshot of a session file with `mode` (absent when `None`).
fn snapshot_for_mode(mode: Option<&str>) -> git_paw::mcp::query::session::SessionSnapshot {
    let repo = tempfile::tempdir().unwrap();
    git_init_with_commit(repo.path());
    let canonical = repo.path().canonicalize().unwrap();
    let sessions = tempfile::tempdir().unwrap();
    let mut file = serde_json::json!({
        "session_name": "paw-mode",
        "repo_path": canonical.to_string_lossy(),
        "project_name": "mode",
        "created_at": "2026-05-01T00:00:00Z",
        "status": "active",
        "worktrees": [],
    });
    if let Some(mode) = mode {
        file["mode"] = serde_json::json!(mode);
    }
    std::fs::write(sessions.path().join("paw-mode.json"), file.to_string()).unwrap();
    let ctx = RepoContext {
        root: canonical,
        git_paw_dir: None,
        broker_url: None,
        server_name: "git-paw".to_string(),
        is_main_worktree: false,
        allow_repo_writes: false,
        authority: None,
        ..Default::default()
    };
    query::session::session_status_in(&ctx, sessions.path()).expect("the session resolves")
}

#[test]
fn session_status_reports_session_mode_beside_the_deprecated_mode() {
    for (file_mode, session_mode, mode) in [
        (Some("supervisor"), "coordinated", "supervisor"),
        (Some("coordinated"), "coordinated", "supervisor"),
        (Some("bare"), "bare", "bare"),
        (None, "bare", "bare"),
    ] {
        let snapshot = snapshot_for_mode(file_mode);
        assert_eq!(snapshot.session_mode, session_mode, "{file_mode:?}");
        assert_eq!(snapshot.mode, mode, "{file_mode:?}");
    }
}

#[test]
fn the_session_schema_marks_mode_deprecated() {
    let schema = serde_json::to_value(rmcp::schemars::schema_for!(
        git_paw::mcp::query::session::SessionSnapshot
    ))
    .unwrap();
    let properties = &schema["properties"];
    assert!(properties.get("session_mode").is_some(), "{schema}");
    assert_eq!(properties["mode"]["deprecated"], true, "{schema}");
    assert!(
        properties["session_mode"].get("deprecated").is_none(),
        "{schema}"
    );
}

/// Runs one `get_skill` call over stdio and returns (stdout lines, stderr).
fn get_skill_over_stdio(repo: &Path, home: &Path, name: &str) -> (Vec<Value>, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_git-paw"))
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env_remove("XDG_DATA_HOME")
        .args(["mcp", "--repo", repo.to_str().unwrap()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn git paw mcp");
    let mut stdin = child.stdin.take().unwrap();
    for message in [
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-06-18", "capabilities": {},
            "clientInfo": {"name": "git-paw-e2e", "version": "0"}}}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized", "params": {}}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": {"name": "get_skill", "arguments": {"name": name}}}),
    ] {
        writeln!(stdin, "{message}").unwrap();
    }
    // Give the call time to answer before EOF ends the session.
    std::thread::sleep(Duration::from_millis(1500));
    drop(stdin);
    let out = child.wait_with_output().expect("server exits");
    let lines = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| {
            serde_json::from_str(l).unwrap_or_else(|e| panic!("non-JSON stdout line {l:?}: {e}"))
        })
        .collect();
    (lines, String::from_utf8_lossy(&out.stderr).into_owned())
}

fn skill_content(lines: &[Value]) -> String {
    lines
        .iter()
        .find(|m| m["id"] == 2)
        .and_then(|m| m.pointer("/result/structuredContent/skill/content"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("no get_skill result in {lines:?}"))
        .to_string()
}

#[test]
fn the_old_skill_name_warns_on_stderr_and_still_works() {
    let repo = tempfile::tempdir().unwrap();
    git_init_with_commit(repo.path());
    let home = tempfile::tempdir().unwrap();

    let (old_lines, old_stderr) = get_skill_over_stdio(repo.path(), home.path(), "supervisor");
    let (new_lines, new_stderr) = get_skill_over_stdio(repo.path(), home.path(), "orchestrator");

    assert_eq!(skill_content(&old_lines), skill_content(&new_lines));
    let warnings: Vec<&str> = old_stderr
        .lines()
        .filter(|l| l.contains("is deprecated"))
        .collect();
    assert_eq!(warnings.len(), 1, "{old_stderr}");
    assert!(
        warnings[0].contains("supervisor") && warnings[0].contains("orchestrator"),
        "{}",
        warnings[0]
    );
    assert!(!new_stderr.contains("is deprecated"), "{new_stderr}");
}

#[test]
fn a_legacy_override_directory_warns() {
    let repo = tempfile::tempdir().unwrap();
    git_init_with_commit(repo.path());
    let home = tempfile::tempdir().unwrap();
    let config_dir = if cfg!(target_os = "macos") {
        home.path().join("Library/Application Support")
    } else {
        home.path().join(".config")
    };
    let legacy = config_dir.join("git-paw/agent-skills/supervisor");
    std::fs::create_dir_all(&legacy).unwrap();
    std::fs::write(
        legacy.join("SKILL.md"),
        "---\nname: orchestrator\ndescription: legacy override\n---\nLEGACY OVERRIDE BODY\n",
    )
    .unwrap();

    let (lines, stderr) = get_skill_over_stdio(repo.path(), home.path(), "orchestrator");
    assert!(skill_content(&lines).contains("LEGACY OVERRIDE BODY"));
    let warnings: Vec<&str> = stderr
        .lines()
        .filter(|l| l.contains("is deprecated"))
        .collect();
    assert_eq!(warnings.len(), 1, "{stderr}");
    assert!(warnings[0].contains("supervisor/") && warnings[0].contains("orchestrator/"));
}
