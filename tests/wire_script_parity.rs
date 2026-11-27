//! Every message the bundled helper scripts publish decodes through the
//! broker wire type and passes validation (`broker-protocol`, "Helper-built
//! messages decode through the broker wire type").
//!
//! Each publishing verb of `broker.sh` and `sweep.sh` runs against a local
//! listener that records the `POST /publish` body; the body is then decoded
//! with `BrokerMessage::from_json`, which goes through `broker::wire` and
//! validates.

#[path = "helpers/packages.rs"]
mod packages;

#[path = "helpers/script_cmd.rs"]
mod script_cmd;

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use git_paw::broker::messages::BrokerMessage;
use git_paw::session::{Session, SessionMode, SessionStatus, save_session_in};
use tempfile::TempDir;

const CREDENTIAL: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// A listener recording every `POST` body and answering it 202; any other
/// request gets an empty `/status`-shaped body.
fn spawn_recorder() -> (u16, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let bodies = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&bodies);
    std::thread::spawn(move || {
        for socket in listener.incoming().flatten() {
            let mut reader = BufReader::new(socket);
            let mut request_line = String::new();
            if reader.read_line(&mut request_line).is_err() {
                continue;
            }
            let mut content_length = 0usize;
            loop {
                let mut header = String::new();
                if reader.read_line(&mut header).is_err() || header.trim().is_empty() {
                    break;
                }
                if let Some((name, value)) = header.split_once(':')
                    && name.eq_ignore_ascii_case("content-length")
                {
                    content_length = value.trim().parse().unwrap_or(0);
                }
            }
            let mut body = vec![0u8; content_length];
            let _ = reader.read_exact(&mut body);
            let mut socket = reader.into_inner();
            if request_line.starts_with("POST") {
                recorded
                    .lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&body).to_string());
                let _ = socket.write_all(
                    b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
            } else {
                let reply = r#"{"git_paw":true,"agents":[]}"#;
                let _ = write!(
                    socket,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                );
            }
        }
    });
    (port, bodies)
}

/// A repository wired to the recorder on `port`, with the bundled helpers
/// under `.git-paw/scripts/`, and a session under `home` carrying the
/// authority credential the root-side verbs read through `git paw __authority`.
fn fixture(dir: &Path, home: &Path, port: u16) -> PathBuf {
    let git = |args: &[&str]| {
        assert!(
            Command::new("git")
                .args(args)
                .current_dir(dir)
                .status()
                .unwrap()
                .success(),
            "git {args:?}"
        );
    };
    git(&["init", "-q", "--initial-branch=main"]);
    git(&["config", "user.email", "fixture@example.invalid"]);
    git(&["config", "user.name", "fixture"]);
    let paw = dir.join(".git-paw");
    fs::create_dir_all(paw.join("scripts")).unwrap();
    fs::write(
        paw.join("config.toml"),
        format!("[broker]\nenabled = true\nport = {port}\nbind = \"127.0.0.1\"\n"),
    )
    .unwrap();
    packages::install_package("coordination", &paw.join("scripts"));
    packages::install_package("orchestrator", &paw.join("scripts"));
    fs::write(dir.join("seed.txt"), "seed\n").unwrap();
    git(&["add", "seed.txt"]);
    git(&["commit", "-q", "-m", "seed"]);
    let repo = git_paw::git::validate_repo(dir).unwrap();

    let sessions = if cfg!(target_os = "macos") {
        home.join("Library/Application Support/git-paw/sessions")
    } else {
        home.join(".local/share/git-paw/sessions")
    };
    let session = Session {
        session_name: git_paw::domain::SessionName::from_recorded("paw-parity".to_string()),
        repo_path: repo.clone(),
        project_name: "parity".to_string(),
        created_at: SystemTime::UNIX_EPOCH,
        status: SessionStatus::Active,
        worktrees: Vec::new(),
        broker_port: Some(port),
        broker_bind: Some("127.0.0.1".to_string()),
        broker_log_path: None,
        mode: SessionMode::Bare,
        dashboard_pane: None,
        layout: None,
        broker_authority: Some(CREDENTIAL.to_string()),
        grid: None,
        orchestrator_invocations: Vec::new(),
        ..git_paw::session::test_support::session()
    };
    save_session_in(&session, &sessions).unwrap();
    repo
}

/// Runs `.git-paw/scripts/<script> args` at `repo` with the built binary
/// first on `PATH`, asserting it succeeds.
fn run(repo: &Path, home: &Path, script: &str, args: &[&str]) {
    let bin_dir = Path::new(env!("CARGO_BIN_EXE_git-paw")).parent().unwrap();
    let path = format!(
        "{}:{}",
        bin_dir.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let out = script_cmd::bash()
        .arg(format!(".git-paw/scripts/{script}"))
        .args(args)
        .current_dir(repo)
        .env("HOME", home)
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("TMUX")
        .env_remove("TMUX_PANE")
        .env("PATH", path)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{script} {args:?} failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

fn tools_available() -> bool {
    ["bash", "curl", "git", "python3"]
        .iter()
        .all(|tool| which::which(tool).is_ok())
}

#[test]
fn every_helper_publishing_verb_decodes_through_the_wire_type() {
    if !tools_available() {
        eprintln!("skipping: bash/curl/git/python3 not all on PATH");
        return;
    }
    let (port, bodies) = spawn_recorder();
    let dir = TempDir::new().unwrap();
    let home = TempDir::new().unwrap();
    let repo = fixture(dir.path(), home.path(), port);

    let verbs: &[(&str, &[&str], &str)] = &[
        (
            "broker.sh",
            &["--agent", "feat-x", "status", "working on it"],
            "agent.status",
        ),
        (
            "broker.sh",
            &[
                "--agent",
                "feat-x",
                "artifact",
                "--exports",
                "a,b",
                "--files",
                "src/a.rs",
            ],
            "agent.artifact",
        ),
        (
            "broker.sh",
            &["--agent", "feat-x", "blocked", "the parser", "feat-y"],
            "agent.blocked",
        ),
        (
            "broker.sh",
            &["--agent", "feat-x", "question", "which type?"],
            "agent.question",
        ),
        (
            "broker.sh",
            &[
                "--agent",
                "feat-x",
                "intent",
                "wire the parser",
                "src/a.rs,src/b.rs",
                "600",
                "--region",
                "src/a.rs#function=parse",
            ],
            "agent.intent",
        ),
        (
            "sweep.sh",
            &["feedback-gate", "feat-x", "tests", "cargo test failed"],
            "agent.feedback",
        ),
        (
            "sweep.sh",
            &["verified", "--sha", "abc123", "feat-x", "all gates pass"],
            "agent.verified",
        ),
        ("sweep.sh", &["status-publish", "sweeping"], "agent.status"),
        (
            "sweep.sh",
            &[
                "learn",
                "stuck_duration",
                "feat-x stalled",
                r#"{"minutes":12}"#,
            ],
            "agent.learning",
        ),
    ];

    for (script, args, expected_type) in verbs {
        let before = bodies.lock().unwrap().len();
        run(&repo, home.path(), script, args);
        let captured = bodies.lock().unwrap()[before..].to_vec();
        assert_eq!(
            captured.len(),
            1,
            "{script} {args:?} publishes one message: {captured:?}"
        );
        let body = &captured[0];
        let msg = BrokerMessage::from_json(body)
            .unwrap_or_else(|e| panic!("{script} {args:?} body does not decode: {e}\n{body}"));
        let value = git_paw::broker::wire::to_value(&msg).unwrap();
        assert_eq!(value["type"], *expected_type, "{script} {args:?}");
        // Scenario "Git-paw's own root publishes use the new identity": the
        // raw body, before any broker-side normalization.
        if *script == "sweep.sh" {
            assert!(
                body.contains("\"orchestrator\"") && !body.contains("supervisor"),
                "{script} {args:?} publishes as orchestrator: {body}"
            );
        }
    }
}
