//! Broker integration tests.
//!
//! Tests the broker lifecycle wiring: hidden `__dashboard` subcommand,
//! session state broker fields, tmux `set_environment`, start/stop/purge/status.

use std::path::PathBuf;
use std::time::SystemTime;

use serial_test::serial;
use tempfile::TempDir;

use git_paw::session::{
    Session, SessionMode, SessionStatus, WorktreeEntry, delete_session_in, load_session_from,
    save_session_in,
};

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn make_session_with_broker(suffix: &str) -> Session {
    Session {
        session_name: git_paw::domain::SessionName::from_recorded(format!("paw-broker-{suffix}")),
        repo_path: PathBuf::from(format!("/tmp/fake-broker-repo-{suffix}")),
        project_name: format!("broker-{suffix}"),
        created_at: SystemTime::now(),
        status: SessionStatus::Active,
        worktrees: vec![WorktreeEntry {
            branch: "feat/auth".to_string(),
            worktree_path: git_paw::domain::WorktreePath::new(PathBuf::from(format!(
                "/tmp/wt-{suffix}-auth"
            ))),
            cli: "claude".to_string(),
            profile: None,
            branch_created: false,
            base_branch: None,
            pending_boot_prompt: None,
            pending_entry_point: None,
            runtime_slot: None,
            cli_session_id: None,
            conversation_started: None,
            spec_id: None,
            ..git_paw::session::test_support::worktree_entry()
        }],
        broker_port: Some(9119),
        broker_bind: Some("127.0.0.1".to_string()),
        broker_log_path: Some(PathBuf::from(format!("/tmp/broker-{suffix}.log"))),
        mode: SessionMode::Bare,
        dashboard_pane: Some(0),
        layout: Some(git_paw::session::PaneLayout::Grid),
        broker_authority: None,
        grid: None,
        orchestrator_invocations: Vec::new(),
        ..git_paw::session::test_support::session()
    }
}

fn make_session_without_broker(suffix: &str) -> Session {
    Session {
        session_name: git_paw::domain::SessionName::from_recorded(format!("paw-nobroker-{suffix}")),
        repo_path: PathBuf::from(format!("/tmp/fake-nobroker-repo-{suffix}")),
        project_name: format!("nobroker-{suffix}"),
        created_at: SystemTime::now(),
        status: SessionStatus::Active,
        worktrees: vec![WorktreeEntry {
            branch: "feat/auth".to_string(),
            worktree_path: git_paw::domain::WorktreePath::new(PathBuf::from(format!(
                "/tmp/wt-{suffix}-auth"
            ))),
            cli: "claude".to_string(),
            profile: None,
            branch_created: false,
            base_branch: None,
            pending_boot_prompt: None,
            pending_entry_point: None,
            runtime_slot: None,
            cli_session_id: None,
            conversation_started: None,
            spec_id: None,
            ..git_paw::session::test_support::worktree_entry()
        }],
        broker_port: None,
        broker_bind: None,
        broker_log_path: None,
        mode: SessionMode::Bare,
        dashboard_pane: None,
        layout: Some(git_paw::session::PaneLayout::Grid),
        broker_authority: None,
        grid: None,
        orchestrator_invocations: Vec::new(),
        ..git_paw::session::test_support::session()
    }
}

// ---------------------------------------------------------------------------
// 10.5: __dashboard has no $TMUX gate (broker-host-separation)
// ---------------------------------------------------------------------------

/// `broker-runtime` *Dashboard subcommand runs a thin broker client*: the
/// dashboard SHALL NOT require `$TMUX`. Run outside tmux in a directory that
/// is not a repository, it fails on the repository check — not on a refusal
/// to run outside tmux.
#[test]
#[serial]
fn dashboard_outside_tmux_is_not_refused() {
    let dir = TempDir::new().unwrap();
    let output = assert_cmd::Command::cargo_bin("git-paw")
        .unwrap()
        .arg("__dashboard")
        .env_remove("TMUX")
        .current_dir(dir.path())
        .output()
        .expect("run git-paw __dashboard");

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !stderr.contains("internal command") && !stderr.contains("inside tmux"),
        "the dashboard must not refuse to run outside tmux, got: {stderr}"
    );
    assert!(
        stderr.to_lowercase().contains("git repository"),
        "outside a repository the dashboard fails on the repository check, got: {stderr}"
    );
}

// ---------------------------------------------------------------------------
// 10.6: Session state JSON includes broker fields when enabled
// ---------------------------------------------------------------------------

#[test]
#[serial]
fn session_state_includes_broker_fields_when_enabled() {
    let dir = TempDir::new().unwrap();
    let session = make_session_with_broker("state-check");
    save_session_in(&session, dir.path()).unwrap();

    let loaded = load_session_from(&session.session_name, dir.path())
        .unwrap()
        .expect("session should exist");

    assert_eq!(loaded.broker_port, Some(9119));
    assert_eq!(loaded.broker_bind.as_deref(), Some("127.0.0.1"));
    assert!(loaded.broker_log_path.is_some());
}

#[test]
#[serial]
fn session_state_omits_broker_fields_when_disabled() {
    let dir = TempDir::new().unwrap();
    let session = make_session_without_broker("state-check");
    save_session_in(&session, dir.path()).unwrap();

    let json =
        std::fs::read_to_string(dir.path().join(format!("{}.json", session.session_name))).unwrap();
    assert!(!json.contains("broker_port"));
    assert!(!json.contains("broker_bind"));
    assert!(!json.contains("broker_log_path"));
}

// ---------------------------------------------------------------------------
// 10.8: purge removes broker.log
// ---------------------------------------------------------------------------

#[test]
#[serial]
fn purge_removes_broker_log_when_exists() {
    let dir = TempDir::new().unwrap();
    let log_path = dir.path().join("broker.log");
    std::fs::write(&log_path, "test log content").unwrap();

    let mut session = make_session_with_broker("purge-log");
    session.broker_log_path = Some(log_path.clone());
    save_session_in(&session, dir.path()).unwrap();

    // Simulate purge: remove broker log, then session
    if let Some(ref path) = session.broker_log_path {
        let _ = std::fs::remove_file(path);
    }
    delete_session_in(&session.session_name, dir.path()).unwrap();

    assert!(
        !log_path.exists(),
        "broker.log should be deleted after purge"
    );
}

// Per-session log naming and the "purging one session spares its neighbour"
// behaviour are covered where the real flows run: `git paw purge --force`
// through the CLI in `tests/broker_repo_identity_e2e.rs`, and
// `session::resolve_broker_log_path` in `src/session.rs`. A simulated purge
// here would pass even if every launcher reverted to the shared `broker.log`.

#[test]
#[serial]
fn purge_succeeds_when_broker_log_does_not_exist() {
    let dir = TempDir::new().unwrap();
    let log_path = dir.path().join("nonexistent-broker.log");

    let mut session = make_session_with_broker("purge-nolog");
    session.broker_log_path = Some(log_path);
    save_session_in(&session, dir.path()).unwrap();

    // Simulate purge with missing log — should not panic or error
    if let Some(ref path) = session.broker_log_path {
        let _ = std::fs::remove_file(path);
    }
    delete_session_in(&session.session_name, dir.path()).unwrap();
}

// ---------------------------------------------------------------------------
// Backward compatibility: v0.2.0 sessions load correctly
// ---------------------------------------------------------------------------

#[test]
#[serial]
fn v020_session_loads_with_broker_fields_as_none() {
    let dir = TempDir::new().unwrap();
    let json = serde_json::json!({
        "session_name": "paw-legacy-project",
        "repo_path": "/tmp/legacy",
        "project_name": "legacy",
        "created_at": "2024-03-23T12:00:00Z",
        "status": "active",
        "worktrees": [{
            "branch": "main",
            "worktree_path": "/tmp/wt-main",
            "cli": "claude"
        }]
    });

    std::fs::write(
        dir.path().join("paw-legacy-project.json"),
        serde_json::to_string_pretty(&json).unwrap(),
    )
    .unwrap();

    let loaded = load_session_from(
        &git_paw::domain::SessionName::from_recorded("paw-legacy-project".to_string()),
        dir.path(),
    )
    .unwrap()
    .expect("v0.2.0 session should load");

    assert!(loaded.broker_port.is_none());
    assert!(loaded.broker_bind.is_none());
    assert!(loaded.broker_log_path.is_none());
    assert_eq!(loaded.worktrees.len(), 1);
}

// ---------------------------------------------------------------------------
// Tmux builder: set_environment integration
// ---------------------------------------------------------------------------

#[test]
#[serial]
fn tmux_builder_with_dashboard_pane_and_env_var() {
    use git_paw::tmux::{PaneSpec, TmuxSessionBuilder};

    let session = TmuxSessionBuilder::new("broker-test")
        .dashboard(PaneSpec {
            branch: "dashboard".to_string(),
            worktree: "/tmp/repo".to_string(),
            cli_command: "git paw __dashboard".to_string(),
            ..Default::default()
        })
        .add_pane(PaneSpec {
            branch: "feat/auth".to_string(),
            worktree: "/tmp/wt-auth".to_string(),
            cli_command: "claude".to_string(),
            ..Default::default()
        })
        .set_environment("GIT_PAW_BROKER_URL", "http://127.0.0.1:9119")
        .build()
        .unwrap();

    let cmds = session.command_strings();

    // Dashboard is pane 0
    let pane0_cmds: Vec<&String> = cmds.iter().filter(|c| c.contains(":0.0")).collect();
    assert!(
        pane0_cmds.iter().any(|c| c.contains("__dashboard")),
        "pane 0 should run __dashboard"
    );

    // Agent is pane 1
    let pane1_cmds: Vec<&String> = cmds.iter().filter(|c| c.contains(":0.1")).collect();
    assert!(
        pane1_cmds.iter().any(|c| c.contains("claude")),
        "pane 1 should run claude"
    );

    // set-environment before send-keys
    let first_env = cmds
        .iter()
        .position(|c| c.contains("set-environment") && c.contains("GIT_PAW_BROKER_URL"))
        .expect("should have set-environment");
    let first_send = cmds
        .iter()
        .position(|c| c.contains("send-keys"))
        .expect("should have send-keys");
    assert!(first_env < first_send);

    // Total of 3 send-keys: pane 0 dashboard + pane 1 cd && claude (actually 2 send-keys)
    let send_keys: Vec<&String> = cmds.iter().filter(|c| c.contains("send-keys")).collect();
    assert_eq!(send_keys.len(), 2, "should have 2 send-keys commands");
}

// ---------------------------------------------------------------------------
// BrokerConfig
// ---------------------------------------------------------------------------

#[test]
#[serial]
fn broker_config_defaults() {
    use git_paw::config::BrokerConfig;

    let config = BrokerConfig::default();
    assert!(!config.enabled);
    assert_eq!(config.port, None);
    assert_eq!(config.bind, "127.0.0.1");
    assert_eq!(config.url(), "http://127.0.0.1:9119");
}

#[test]
#[serial]
fn broker_config_parses_from_toml() {
    let toml_str = r#"
[broker]
enabled = true
port = 8080
bind = "0.0.0.0"
"#;
    let config: git_paw::config::PawConfig = toml_str.parse().unwrap();
    let broker = &config.broker;
    assert!(broker.enabled);
    assert_eq!(broker.port, Some(8080));
    assert_eq!(broker.bind, "0.0.0.0");
    assert_eq!(broker.url(), "http://127.0.0.1:8080");
}

#[test]
#[serial]
fn missing_broker_section_defaults_to_disabled() {
    let toml_str = "default_cli = \"claude\"\n";
    let config: git_paw::config::PawConfig = toml_str.parse().unwrap();
    assert!(!config.broker.enabled);
    assert_eq!(config.broker.port, None);
}

// ===========================================================================
// E2E tests requiring tmux / HTTP broker
// ===========================================================================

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

/// Starts a broker on a unique free port and returns the handle + URL.
///
/// Takes a closure that creates a fresh `BrokerState` on each retry attempt,
/// since `start_broker` consumes the state by value.
fn spawn_test_broker_with<F>(make_state: F) -> (git_paw::broker::BrokerHandle, String)
where
    F: Fn() -> git_paw::broker::BrokerState,
{
    let mut port = pick_broker_port();
    let mut attempts = 0;
    loop {
        let config = git_paw::config::BrokerConfig {
            enabled: true,
            port: Some(port),
            bind: "127.0.0.1".to_string(),
            ..Default::default()
        };
        match git_paw::broker::start_broker(&config, make_state(), Vec::new()) {
            Ok(handle) => {
                let url = config.url();
                return (handle, url);
            }
            Err(_) if attempts < 10 => {
                port = pick_broker_port();
                attempts += 1;
            }
            Err(e) => panic!("failed to start test broker after retries: {e}"),
        }
    }
}

/// Helper to make HTTP requests to the broker using raw TCP.
fn http_req(
    url: &str,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &str,
) -> (u16, String) {
    use std::fmt::Write as _;
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use std::time::Duration;

    let addr = url.strip_prefix("http://").unwrap_or(url);
    let mut stream = TcpStream::connect(addr).expect("failed to connect to broker");
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok();
    stream.set_write_timeout(Some(Duration::from_secs(5))).ok();

    let mut request = format!("{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n");
    for (key, value) in headers {
        let _ = write!(request, "{key}: {value}\r\n");
    }
    if !body.is_empty() {
        let _ = write!(request, "Content-Length: {}\r\n", body.len());
    }
    request.push_str("\r\n");
    request.push_str(body);

    stream
        .write_all(request.as_bytes())
        .expect("failed to write request");

    let mut response = String::new();
    stream.read_to_string(&mut response).ok();

    // Parse status code
    let header_section = response.split("\r\n\r\n").next().unwrap_or("");
    let status_line = header_section.lines().next().unwrap_or("");
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);

    // Extract body (handle chunked)
    let body_raw = response
        .split_once("\r\n\r\n")
        .map_or_else(String::new, |(_, b)| b.to_string());
    let body_decoded = if header_section
        .to_lowercase()
        .contains("transfer-encoding: chunked")
    {
        decode_chunked_body(&body_raw)
    } else {
        body_raw
    };

    (status, body_decoded)
}

fn decode_chunked_body(body: &str) -> String {
    let mut result = String::new();
    let mut remaining = body;
    loop {
        let line_end = remaining.find("\r\n").unwrap_or(remaining.len());
        let size_str = &remaining[..line_end];
        let size = usize::from_str_radix(size_str.trim(), 16).unwrap_or(0);
        if size == 0 {
            break;
        }
        remaining = &remaining[line_end + 2..];
        if remaining.len() >= size {
            result.push_str(&remaining[..size]);
            remaining = &remaining[size..];
            if remaining.starts_with("\r\n") {
                remaining = &remaining[2..];
            }
        } else {
            break;
        }
    }
    result
}

// ---------------------------------------------------------------------------
// Test 1: Full orchestration — publish via HTTP, poll back via HTTP
// ---------------------------------------------------------------------------

#[test]
#[serial]
fn full_orchestration_publish_poll_status_via_http() {
    let (handle, url) = spawn_test_broker_with(|| git_paw::broker::BrokerState::new(None));

    // Step 1: POST agent.status for agent "feat-alpha"
    let (status, _) = http_req(
        &url,
        "POST",
        "/publish",
        &[("Content-Type", "application/json")],
        r#"{"type":"agent.status","agent_id":"feat-alpha","payload":{"status":"working","modified_files":[]}}"#,
    );
    assert_eq!(status, 202, "status publish should return 202");

    // Register a second agent so artifact broadcast has a target
    let (status, _) = http_req(
        &url,
        "POST",
        "/publish",
        &[("Content-Type", "application/json")],
        r#"{"type":"agent.status","agent_id":"feat-beta","payload":{"status":"idle","modified_files":[]}}"#,
    );
    assert_eq!(status, 202, "second agent status should return 202");

    // Step 2: POST agent.artifact from alpha (broadcasts to beta)
    let (status, _) = http_req(
        &url,
        "POST",
        "/publish",
        &[("Content-Type", "application/json")],
        r#"{"type":"agent.artifact","agent_id":"feat-alpha","payload":{"status":"done","exports":[],"modified_files":["src/lib.rs"]}}"#,
    );
    assert_eq!(status, 202, "artifact publish should return 202");

    // Step 3: GET /messages/feat-beta?since=0 — verify the artifact is in beta's inbox
    let (status, body) = http_req(&url, "GET", "/messages/feat-beta?since=0", &[], "");
    assert_eq!(status, 200);
    let json: serde_json::Value = serde_json::from_str(&body).expect("valid JSON from /messages");
    let messages = json["messages"].as_array().expect("messages is array");
    assert_eq!(messages.len(), 1, "beta should have exactly 1 artifact");
    let last_seq = json["last_seq"].as_u64().expect("last_seq is number");
    assert!(last_seq > 0, "last_seq should be positive");

    // Step 4: GET /messages/feat-beta?since=<last_seq> — should be empty (cursor advanced)
    let path = format!("/messages/feat-beta?since={last_seq}");
    let (status, body) = http_req(&url, "GET", &path, &[], "");
    assert_eq!(status, 200);
    let json: serde_json::Value = serde_json::from_str(&body).expect("valid JSON");
    let messages = json["messages"].as_array().expect("messages is array");
    assert!(
        messages.is_empty(),
        "no new messages after cursor, got {}",
        messages.len()
    );

    // Step 5: GET /status — verify both agents appear with correct statuses
    let (status, body) = http_req(&url, "GET", "/status", &[], "");
    assert_eq!(status, 200);
    let json: serde_json::Value = serde_json::from_str(&body).expect("valid JSON from /status");
    assert_eq!(json["git_paw"], true);
    let agents = json["agents"].as_array().expect("agents is array");
    assert_eq!(agents.len(), 2, "should have 2 agents");

    // Check that alpha has status "done" (updated by artifact) and beta has "idle"
    let alpha_entry = agents
        .iter()
        .find(|a| a["agent_id"] == "feat-alpha")
        .expect("alpha should be in agents list");
    assert_eq!(alpha_entry["status"], "done");
    let beta_entry = agents
        .iter()
        .find(|a| a["agent_id"] == "feat-beta")
        .expect("beta should be in agents list");
    assert_eq!(beta_entry["status"], "idle");

    // Drop handle and verify port is freed
    let addr: std::net::SocketAddr = url
        .strip_prefix("http://")
        .unwrap()
        .parse()
        .expect("valid socket addr");
    drop(handle);
    std::thread::sleep(std::time::Duration::from_millis(100));
    let result = std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_millis(500));
    assert!(
        result.is_err(),
        "port should be freed after handle is dropped"
    );
}

// ---------------------------------------------------------------------------
// Supervisor messages: agent.verified and agent.feedback end-to-end
// ---------------------------------------------------------------------------

#[test]
#[serial]
fn http_publish_and_poll_verified_and_feedback() {
    let (handle, url) = spawn_test_broker_with(|| {
        git_paw::broker::BrokerState::new(None).with_authority(Some("test-authority".to_string()))
    });

    // Register three agents via agent.status so their inboxes exist.
    for agent in ["feat-errors", "feat-detect", "supervisor"] {
        let body = format!(
            r#"{{"type":"agent.status","agent_id":"{agent}","payload":{{"status":"working","modified_files":[]}}}}"#
        );
        let (status, _) = http_req(
            &url,
            "POST",
            "/publish",
            &[("Content-Type", "application/json")],
            &body,
        );
        assert_eq!(status, 202);
    }

    // Publish agent.verified from supervisor for feat-errors, carrying the
    // session's authority credential (broker-protocol "Verified with the
    // credential is accepted": 202 and broadcast exactly as before).
    let (status, _) = http_req(
        &url,
        "POST",
        "/publish",
        &[
            ("Content-Type", "application/json"),
            ("X-Paw-Authority", "test-authority"),
        ],
        r#"{"type":"agent.verified","agent_id":"feat-errors","payload":{"verified_by":"supervisor","message":"all tests pass"}}"#,
    );
    assert_eq!(status, 202, "verified publish should return 202");

    // Publish agent.feedback from supervisor for feat-errors.
    let (status, _) = http_req(
        &url,
        "POST",
        "/publish",
        &[
            ("Content-Type", "application/json"),
            ("X-Paw-Authority", "test-authority"),
        ],
        r#"{"type":"agent.feedback","agent_id":"feat-errors","payload":{"from":"supervisor","errors":["missing doc comment"]}}"#,
    );
    assert_eq!(status, 202, "feedback publish should return 202");

    // feat-errors should receive both the broadcast verified and the targeted feedback.
    let (status, body) = http_req(&url, "GET", "/messages/feat-errors?since=0", &[], "");
    assert_eq!(status, 200);
    let json: serde_json::Value = serde_json::from_str(&body).expect("valid JSON");
    let messages = json["messages"].as_array().expect("messages is array");
    assert_eq!(messages.len(), 2, "feat-errors should have 2 messages");
    let types: Vec<&str> = messages.iter().filter_map(|m| m["type"].as_str()).collect();
    assert!(types.contains(&"agent.verified"));
    assert!(types.contains(&"agent.feedback"));

    // feat-detect should only receive the broadcast verified, not the feedback.
    let (status, body) = http_req(&url, "GET", "/messages/feat-detect?since=0", &[], "");
    assert_eq!(status, 200);
    let json: serde_json::Value = serde_json::from_str(&body).expect("valid JSON");
    let messages = json["messages"].as_array().expect("messages is array");
    assert_eq!(messages.len(), 1, "feat-detect should only see verified");
    assert_eq!(messages[0]["type"], "agent.verified");

    // supervisor (sender) should receive neither message.
    let (status, body) = http_req(&url, "GET", "/messages/supervisor?since=0", &[], "");
    assert_eq!(status, 200);
    let json: serde_json::Value = serde_json::from_str(&body).expect("valid JSON");
    let messages = json["messages"].as_array().expect("messages is array");
    assert!(
        messages.is_empty(),
        "supervisor should not receive its own messages"
    );

    drop(handle);
}

// ---------------------------------------------------------------------------
// Supervisor answers: agent.answer end-to-end (agent-answer-variant)
// ---------------------------------------------------------------------------

#[test]
#[serial]
fn http_publish_and_poll_answer_targets_only_the_answered_agent() {
    let (handle, url) = spawn_test_broker_with(|| git_paw::broker::BrokerState::new(None));

    // Register three agents via agent.status so their inboxes exist.
    for agent in ["feat-auth", "feat-peer", "supervisor"] {
        let body = format!(
            r#"{{"type":"agent.status","agent_id":"{agent}","payload":{{"status":"working","modified_files":[]}}}}"#
        );
        let (status, _) = http_req(
            &url,
            "POST",
            "/publish",
            &[("Content-Type", "application/json")],
            &body,
        );
        assert_eq!(status, 202);
    }

    // Publish agent.answer from supervisor for feat-auth.
    let (status, _) = http_req(
        &url,
        "POST",
        "/publish",
        &[("Content-Type", "application/json")],
        r#"{"type":"agent.answer","agent_id":"feat-auth","payload":{"from":"supervisor","answer":"Use the existing helper; do not add a dependency","re":"add crate X?"}}"#,
    );
    assert_eq!(status, 202, "answer publish should return 202");

    // feat-auth (the target) receives the answer with all fields intact.
    let (status, body) = http_req(&url, "GET", "/messages/feat-auth?since=0", &[], "");
    assert_eq!(status, 200);
    let json: serde_json::Value = serde_json::from_str(&body).expect("valid JSON");
    let messages = json["messages"].as_array().expect("messages is array");
    assert_eq!(
        messages.len(),
        1,
        "feat-auth should have exactly the answer"
    );
    assert_eq!(messages[0]["type"], "agent.answer");
    assert_eq!(messages[0]["payload"]["from"], "orchestrator");
    assert_eq!(
        messages[0]["payload"]["answer"],
        "Use the existing helper; do not add a dependency"
    );
    assert_eq!(messages[0]["payload"]["re"], "add crate X?");

    // feat-peer (a peer) does not receive the answer.
    let (status, body) = http_req(&url, "GET", "/messages/feat-peer?since=0", &[], "");
    assert_eq!(status, 200);
    let json: serde_json::Value = serde_json::from_str(&body).expect("valid JSON");
    let messages = json["messages"].as_array().expect("messages is array");
    assert!(messages.is_empty(), "feat-peer must not receive the answer");

    // supervisor (the sender) does not receive its own answer.
    let (status, body) = http_req(&url, "GET", "/messages/supervisor?since=0", &[], "");
    assert_eq!(status, 200);
    let json: serde_json::Value = serde_json::from_str(&body).expect("valid JSON");
    let messages = json["messages"].as_array().expect("messages is array");
    assert!(
        messages.is_empty(),
        "supervisor should not receive its own answer"
    );

    drop(handle);
}

// ---------------------------------------------------------------------------
// Test 2: __dashboard subcommand — TMUX env var path
// ---------------------------------------------------------------------------

#[test]
fn dashboard_subcommand_parses_as_the_dashboard_variant() {
    use git_paw::cli::{Cli, Command};

    let cli = <Cli as clap::Parser>::try_parse_from(["git-paw", "__dashboard"])
        .expect("__dashboard should parse");
    assert!(
        matches!(cli.command, Some(Command::Dashboard)),
        "should parse as Dashboard variant"
    );
}

// ---------------------------------------------------------------------------
// Test 3: Broker log flush on shutdown
// ---------------------------------------------------------------------------

#[test]
#[serial]
fn broker_log_flush_on_shutdown() {
    let tmp = TempDir::new().unwrap();
    let log_path = tmp.path().join("broker.log");

    // Build a broker with log_path configured
    let mut port = pick_broker_port();
    let mut attempts = 0;

    let (handle, url) = loop {
        let config = git_paw::config::BrokerConfig {
            enabled: true,
            port: Some(port),
            bind: "127.0.0.1".to_string(),
            ..Default::default()
        };
        match git_paw::broker::start_broker(
            &config,
            git_paw::broker::BrokerState::new(Some(log_path.clone())),
            Vec::new(),
        ) {
            Ok(h) => {
                let u = config.url();
                break (h, u);
            }
            Err(_) if attempts < 10 => {
                port = pick_broker_port();
                attempts += 1;
            }
            Err(e) => panic!("failed to start test broker: {e}"),
        }
    };

    // Publish 5 messages via HTTP
    for i in 0..5 {
        let body = if i == 0 {
            // First message registers the agent
            r#"{"type":"agent.status","agent_id":"feat-flush","payload":{"status":"working","modified_files":[]}}"#
                .to_string()
        } else {
            r#"{"type":"agent.artifact","agent_id":"feat-flush","payload":{"status":"done","exports":[],"modified_files":["src/lib.rs"]}}"#
                .to_string()
        };
        let (status, _) = http_req(
            &url,
            "POST",
            "/publish",
            &[("Content-Type", "application/json")],
            &body,
        );
        assert_eq!(status, 202, "message {i} should be accepted");
    }

    // Drop the handle — triggers flush thread shutdown + final flush
    drop(handle);

    // Read the log file and verify it contains 5 lines
    let content = std::fs::read_to_string(&log_path).expect("log file should exist after flush");
    let lines: Vec<&str> = content.lines().collect();
    assert_eq!(
        lines.len(),
        5,
        "log file should contain 5 lines, got {}:\n{}",
        lines.len(),
        content
    );

    // Each line should match the Display format: [seq] timestamp [agent_id] message
    for (i, line) in lines.iter().enumerate() {
        let expected_seq = format!("[{}]", i + 1);
        assert!(
            line.starts_with(&expected_seq),
            "line {i} should start with {expected_seq}, got: {line}"
        );
        assert!(
            line.contains("[feat-flush]"),
            "line {i} should contain [feat-flush], got: {line}"
        );
    }
}

// ---------------------------------------------------------------------------
// supervisor-launch scenario "Drive-loop escalations create no supervisor row"
// ---------------------------------------------------------------------------

/// The drive loop records each escalation as an `agent.question` from the
/// `supervisor` wire identity. Only status-kind messages populate the
/// roster, so with no external orchestrator publishing its own status the
/// broker's `/status` lists no `supervisor` row — however many escalations
/// the loop has recorded.
#[test]
#[serial]
fn drive_loop_escalations_create_no_supervisor_row() {
    use git_paw::broker::messages::{BrokerMessage, QuestionPayload};
    use git_paw::supervisor::drive::{Escalation, ROOT_AGENT_ID};

    let (handle, url) = spawn_test_broker_with(|| git_paw::broker::BrokerState::new(None));

    // The exact message the loop's broker sink publishes for an escalation.
    let escalation = Escalation {
        agent_id: "feat-a".to_string(),
        verdict: "permission-prompt".to_string(),
        command: "cargo build".to_string(),
    };
    let msg = BrokerMessage::Question {
        agent_id: ROOT_AGENT_ID.to_string(),
        payload: QuestionPayload {
            question: escalation.question(),
        },
    };
    git_paw::broker::publish::publish_to_broker_http(&url, &msg).expect("escalation publishes");

    let (status, body) = http_req(&url, "GET", "/status", &[], "");
    assert_eq!(status, 200);
    let parsed: serde_json::Value = serde_json::from_str(&body).expect("status json");
    let agents = parsed["agents"].as_array().expect("agents array");
    assert!(
        agents.iter().all(|a| a["agent_id"] != ROOT_AGENT_ID),
        "an escalation must not create a supervisor roster row: {body}"
    );

    drop(handle);
}

// ---------------------------------------------------------------------------
// The root identity is `orchestrator`; `supervisor` is a deprecated alias
// rewritten at the wire edge (broker-protocol, "The root session's broker
// identity is orchestrator").
// ---------------------------------------------------------------------------

fn publish_json(url: &str, body: &str, authority: Option<&str>) -> (u16, String) {
    let mut headers = vec![("Content-Type", "application/json")];
    if let Some(credential) = authority {
        headers.push(("X-Paw-Authority", credential));
    }
    http_req(url, "POST", "/publish", &headers, body)
}

fn inbox(url: &str, agent: &str) -> Vec<serde_json::Value> {
    let (status, body) = http_req(url, "GET", &format!("/messages/{agent}?since=0"), &[], "");
    assert_eq!(status, 200, "GET /messages/{agent}: {body}");
    let json: serde_json::Value = serde_json::from_str(&body).expect("valid JSON");
    json["messages"].as_array().cloned().unwrap_or_default()
}

/// Scenario "The old spelling is stored as the new one".
#[test]
#[serial]
fn the_old_root_spelling_is_stored_as_the_new_one() {
    let (handle, url) = spawn_test_broker_with(|| git_paw::broker::BrokerState::new(None));
    let (status, _) = publish_json(
        &url,
        r#"{"type":"agent.status","agent_id":"supervisor","payload":{"status":"working","modified_files":[]}}"#,
        None,
    );
    assert_eq!(status, 202);

    let (_, body) = http_req(&url, "GET", "/status", &[], "");
    let json: serde_json::Value = serde_json::from_str(&body).expect("valid JSON");
    let ids: Vec<&str> = json["agents"]
        .as_array()
        .expect("agents array")
        .iter()
        .filter_map(|a| a["agent_id"].as_str())
        .collect();
    assert!(ids.contains(&"orchestrator"), "{ids:?}");
    assert!(!ids.contains(&"supervisor"), "{ids:?}");
    drop(handle);
}

/// Scenario "Both inbox paths serve the root inbox".
#[test]
#[serial]
fn both_inbox_paths_serve_the_root_inbox() {
    let (handle, url) = spawn_test_broker_with(|| git_paw::broker::BrokerState::new(None));
    let (status, _) = publish_json(
        &url,
        r#"{"type":"agent.question","agent_id":"feat-a","payload":{"question":"merge first?"}}"#,
        None,
    );
    assert_eq!(status, 202);

    for path in ["orchestrator", "supervisor"] {
        let messages = inbox(&url, path);
        assert!(
            messages.iter().any(|m| m["type"] == "agent.question"),
            "/messages/{path}: {messages:?}"
        );
    }
    drop(handle);
}

/// Scenario "Sender fields are normalized".
#[test]
#[serial]
fn sender_fields_are_normalized_and_routed() {
    let (handle, url) = spawn_test_broker_with(|| git_paw::broker::BrokerState::new(None));
    publish_json(
        &url,
        r#"{"type":"agent.status","agent_id":"orchestrator","payload":{"status":"working","modified_files":[]}}"#,
        None,
    );
    let (status, _) = publish_json(
        &url,
        r#"{"type":"agent.blocked","agent_id":"feat-a","payload":{"needs":"a decision","from":"supervisor"}}"#,
        None,
    );
    assert_eq!(status, 202);

    let messages = inbox(&url, "orchestrator");
    let blocked = messages
        .iter()
        .find(|m| m["type"] == "agent.blocked")
        .unwrap_or_else(|| panic!("blocked routed to the orchestrator inbox: {messages:?}"));
    assert_eq!(blocked["payload"]["from"], "orchestrator", "{blocked}");

    let (_, log) = http_req(&url, "GET", "/log", &[], "");
    assert!(
        !log.contains("\"supervisor\""),
        "the log never carries the old spelling: {log}"
    );
    drop(handle);
}

/// Scenario "The verify nudge uses the new type and the old one decodes"
/// (the HTTP half; the decode half is a unit test of the wire mapper).
#[test]
#[serial]
fn the_verify_nudge_uses_the_new_type() {
    let (handle, url) = spawn_test_broker_with(|| {
        git_paw::broker::BrokerState::new(None).with_verify_on_commit_nudge(true)
    });
    let (status, _) = publish_json(
        &url,
        r#"{"type":"agent.artifact","agent_id":"feat-a","payload":{"status":"committed","exports":[],"modified_files":["src/a.rs"]}}"#,
        None,
    );
    assert_eq!(status, 202);

    let messages = inbox(&url, "orchestrator");
    assert!(
        messages
            .iter()
            .any(|m| m["type"] == "orchestrator.verify-now" && m["branch_id"] == "feat-a"),
        "{messages:?}"
    );
    drop(handle);
}

/// Scenario "The old spelling cannot bypass verdict authority".
#[test]
#[serial]
fn the_old_spelling_cannot_bypass_verdict_authority() {
    let (handle, url) = spawn_test_broker_with(|| {
        git_paw::broker::BrokerState::new(None).with_authority(Some("test-authority".to_string()))
    });
    let mut refusals = Vec::new();
    for from in ["supervisor", "orchestrator"] {
        let body = format!(
            r#"{{"type":"agent.feedback","agent_id":"feat-a","payload":{{"from":"{from}","errors":["x"]}}}}"#
        );
        refusals.push(publish_json(&url, &body, None));
    }
    assert_ne!(
        refusals[0].0, 202,
        "the old spelling is refused: {refusals:?}"
    );
    assert_eq!(
        refusals[0], refusals[1],
        "both spellings meet the same refusal"
    );
    drop(handle);
}
