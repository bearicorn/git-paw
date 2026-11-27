//! `verification-lifecycle` review round 1: a restarted broker restores the
//! freeze and the last verified tip from the agent worktree's marker files,
//! and records a verified tip there for the next restart.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

use git_paw::broker::{BrokerState, WatchTarget, start_broker};
use git_paw::config::BrokerConfig;

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .expect("git");
    assert!(out.status.success(), "git {args:?}");
}

fn http(port: u16, method: &str, path: &str, body: &str) -> String {
    let addr = format!("127.0.0.1:{port}");
    let mut stream = TcpStream::connect(&addr).expect("connect");
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok();
    let req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nContent-Type: application/json\r\n\
         X-Paw-Authority: c0ffee\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(req.as_bytes()).expect("write");
    let mut raw = String::new();
    stream.read_to_string(&mut raw).expect("read");
    raw.split_once("\r\n\r\n")
        .map_or_else(String::new, |(_, b)| b.to_string())
}

#[test]
fn a_restarted_broker_restores_the_freeze_and_the_verified_tip() {
    let tmp = tempfile::TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["config", "user.email", "t@e.st"]);
    git(&repo, &["config", "user.name", "T"]);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "base"]);
    let wt = tmp.path().join("wt");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feat/x",
            wt.to_str().unwrap(),
        ],
    );
    let gitdir = git_paw::freeze::linked_gitdir(&wt).expect("linked gitdir");
    std::fs::write(gitdir.join("paw-frozen"), "abc123\n").unwrap();
    std::fs::write(gitdir.join("paw-verified"), "aaa111\n").unwrap();

    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let config = BrokerConfig {
        enabled: true,
        port: Some(port),
        bind: "127.0.0.1".to_string(),
        ..Default::default()
    };
    let state = BrokerState::new(None).with_authority(Some("c0ffee".to_string()));
    let handle = start_broker(
        &config,
        state,
        vec![WatchTarget {
            agent_id: "feat-x".to_string(),
            cli: String::new(),
            worktree_path: wt.clone(),
            ..Default::default()
        }],
    )
    .expect("start broker");

    let status: serde_json::Value =
        serde_json::from_str(&http(port, "GET", "/status", "")).expect("status json");
    assert_eq!(status["frozen"], serde_json::json!({"feat-x": "abc123"}));
    assert_eq!(
        status["verified_shas"],
        serde_json::json!({"feat-x": "aaa111"})
    );

    // A newly verified tip is recorded beside the worktree for the next start.
    http(
        port,
        "POST",
        "/publish",
        r#"{"type":"agent.verified","agent_id":"feat-x","payload":{"verified_by":"orchestrator","message":"ok","sha":"bbb222"}}"#,
    );
    assert_eq!(
        std::fs::read_to_string(gitdir.join("paw-verified"))
            .unwrap()
            .trim(),
        "bbb222"
    );

    // A freeze whose marker is removed without a verdict (`sweep.sh
    // unfreeze`) no longer shows in /status.
    http(
        port,
        "POST",
        "/publish",
        r#"{"type":"orchestrator.freeze","agent_id":"feat-x","sha":"ccc333"}"#,
    );
    std::fs::write(gitdir.join("paw-frozen"), "ccc333\n").unwrap();
    let status: serde_json::Value =
        serde_json::from_str(&http(port, "GET", "/status", "")).expect("status json");
    assert_eq!(status["frozen"], serde_json::json!({"feat-x": "ccc333"}));
    std::fs::remove_file(gitdir.join("paw-frozen")).unwrap();
    let status: serde_json::Value =
        serde_json::from_str(&http(port, "GET", "/status", "")).expect("status json");
    assert!(status.get("frozen").is_none(), "{status}");
    drop(handle);
}
