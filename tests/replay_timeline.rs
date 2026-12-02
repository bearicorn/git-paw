//! End-to-end `git paw replay` over a recorded session: a session record
//! (manifest and broker events), a repository holding each agent's commits,
//! and a Claude-format transcript under a private `CLAUDE_CONFIG_DIR`. No
//! tmux is needed.

use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;
use tempfile::TempDir;

mod helpers;
use helpers::{TestRepo, setup_test_repo};

const RECORD: &str = "paw-x-20261018T100000Z";
const SESSION_ID: &str = "0b6c1f0e-8d2a-4c55-9a51-3f0e7d2b9c11";
const TRANSCRIPT: &str = include_str!("fixtures/claude_transcript/session.jsonl");

/// The recorded session: the repository, a private home and the Claude
/// config dir holding `feat/a`'s transcript.
struct Recorded {
    repo: TestRepo,
    home: TempDir,
    claude: TempDir,
}

fn git(dir: &Path, args: &[&str], date: Option<&str>) -> String {
    let mut cmd = Command::new("git");
    cmd.current_dir(dir).args(args);
    if let Some(date) = date {
        cmd.env("GIT_AUTHOR_DATE", date)
            .env("GIT_COMMITTER_DATE", date);
    }
    let out = cmd.output().expect("run git");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// Commits one file on `branch`, authored at `date`.
fn commit(dir: &Path, branch: &str, file: &str, date: &str) {
    git(dir, &["checkout", "-q", branch], None);
    std::fs::write(dir.join(file), file).expect("write file");
    git(dir, &["add", file], None);
    git(
        dir,
        &["commit", "-q", "-m", &format!("add {file}")],
        Some(date),
    );
}

fn status_event(seq: u64, secs: u64, agent: &str, status: &str) -> String {
    format!(
        r#"{{"seq":{seq},"timestamp_unix_secs":{secs},"message":{{"type":"agent.status","agent_id":"{agent}","payload":{{"status":"{status}","modified_files":[]}}}}}}"#
    )
}

/// 2026-10-18T10:00:00Z.
const T0: u64 = 1_792_317_600;

fn recorded() -> Recorded {
    let repo = setup_test_repo();
    let root = repo.path();
    let start = git(root, &["rev-parse", "HEAD"], None);
    git(root, &["branch", "feat/a"], None);
    git(root, &["branch", "feat/b"], None);
    commit(root, "feat/a", "a.txt", "2026-10-18T10:00:07Z");
    commit(root, "feat/b", "b.txt", "2026-10-18T10:00:08Z");
    git(root, &["checkout", "-q", "-"], None);

    let agent = |branch: &str, id: &str, cli: &str, session: Option<&str>| {
        let session = session
            .map(|s| format!(r#","cli_session_id":"{s}""#))
            .unwrap_or_default();
        format!(
            r#"{{"agent_id":"{id}","branch":"{branch}","cli":"{cli}"{session},"worktree_path":"/wt/{id}","start_commit":"{start}","attached_at":"2026-10-18T10:00:01Z"}}"#
        )
    };
    let manifest = format!(
        r#"{{"version":1,"session":"paw-x","repo_path":"{}","started_at":"2026-10-18T10:00:00Z","agents":[{},{}]}}"#,
        root.display(),
        agent("feat/a", "feat-a", "claude", Some(SESSION_ID)),
        agent("feat/b", "feat-b", "codex", Some(SESSION_ID)),
    );
    let events = [
        status_event(1, T0 + 2, "feat-a", "working"),
        status_event(2, T0 + 2, "feat-b", "working"),
        // A repeated heartbeat collapses into the first.
        status_event(3, T0 + 3, "feat-a", "working"),
        status_event(4, T0 + 20, "feat-b", "done"),
    ]
    .join("\n");
    let dir = root.join(".git-paw/logs").join(RECORD);
    std::fs::create_dir_all(&dir).expect("record dir");
    std::fs::write(dir.join("manifest.json"), manifest).expect("manifest");
    std::fs::write(dir.join("events.jsonl"), events).expect("events");

    let claude = TempDir::new().expect("claude dir");
    let project = claude.path().join("projects/-wt-feat-a");
    std::fs::create_dir_all(&project).expect("project dir");
    std::fs::write(project.join(format!("{SESSION_ID}.jsonl")), TRANSCRIPT).expect("transcript");

    Recorded {
        repo,
        home: TempDir::new().expect("home"),
        claude,
    }
}

fn replay(rec: &Recorded, args: &[&str]) -> Output {
    let out = Command::new(assert_cmd::cargo::cargo_bin("git-paw"))
        .arg("replay")
        .args(args)
        .current_dir(rec.repo.path())
        .env("HOME", rec.home.path())
        .env("CLAUDE_CONFIG_DIR", rec.claude.path())
        .env("TZ", "UTC")
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .output()
        .expect("run git paw replay");
    assert!(
        out.status.success(),
        "replay {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    out
}

fn stdout_lines(out: &Output) -> Vec<String> {
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::to_owned)
        .collect()
}

/// The index of the first line holding every one of `parts`.
fn line_with(lines: &[String], parts: &[&str]) -> usize {
    lines
        .iter()
        .position(|l| parts.iter().all(|p| l.contains(p)))
        .unwrap_or_else(|| panic!("no line with {parts:?} in:\n{}", lines.join("\n")))
}

const NOTE: &str = "feat/b: CLI 'codex' has no transcript source";

#[test]
fn whole_session_timeline() {
    let rec = recorded();
    let lines = stdout_lines(&replay(&rec, &[]));
    assert!(lines[0].starts_with(&format!("Session record {RECORD} (session paw-x)")));
    let order = [
        line_with(&lines, &["10:00:00", "session", "started"]),
        line_with(&lines, &["10:00:01", "feat-a", "attached"]),
        line_with(&lines, &["10:00:02", "feat-a", "status", "working (x2)"]),
        line_with(&lines, &["10:00:02", "feat-b", "status", "working"]),
        line_with(
            &lines,
            &["10:00:03", "feat-a", "prompt", "Add a login form"],
        ),
        line_with(
            &lines,
            &["10:00:06", "feat-a", "tool", "Bash: cargo test login"],
        ),
        line_with(&lines, &["10:00:07", "feat-a", "commit", "add a.txt"]),
        line_with(&lines, &["10:00:08", "feat-b", "commit", "add b.txt"]),
        line_with(&lines, &["10:00:20", "feat-b", "status", "done"]),
    ];
    assert!(
        order.windows(2).all(|w| w[0] < w[1]),
        "{order:?}:\n{}",
        lines.join("\n")
    );
    assert!(!lines.iter().any(|l| l.contains("SECRET_TOKEN")));
}

#[test]
fn timeline_filtered_to_one_agent() {
    let rec = recorded();
    let lines = stdout_lines(&replay(&rec, &["feat/b"]));
    for line in &lines[1..] {
        let agent = line.split_whitespace().nth(1).unwrap_or_default();
        assert!(agent == "feat-b" || agent == "session", "{line}");
    }
    line_with(&lines, &["feat-b", "commit", "add b.txt"]);
}

#[test]
fn notes_go_to_stderr() {
    let rec = recorded();
    let out = replay(&rec, &[]);
    assert!(String::from_utf8_lossy(&out.stderr).contains(NOTE));
    assert!(!String::from_utf8_lossy(&out.stdout).contains(NOTE));
}

fn document(out: &Output) -> Value {
    let mut docs = serde_json::Deserializer::from_slice(&out.stdout).into_iter::<Value>();
    let doc = docs.next().expect("a document").expect("valid JSON");
    assert!(docs.next().is_none(), "exactly one document");
    assert_eq!(doc["schema_version"], 1);
    doc
}

#[test]
fn json_document_parses() {
    let rec = recorded();
    let doc = document(&replay(&rec, &["--json"]));
    let text = stdout_lines(&replay(&rec, &[]));
    let entries = doc["entries"].as_array().expect("entries");
    assert_eq!(
        entries.len(),
        text.len() - 1,
        "one JSON entry per text line"
    );
    for (entry, line) in entries.iter().zip(&text[1..]) {
        let agent = entry["agent"].as_str().unwrap_or("session");
        let summary = entry["summary"].as_str().unwrap_or_default();
        let kind = entry["kind"].as_str().unwrap_or_default();
        assert!(
            line.contains(agent) && line.contains(kind) && line.contains(summary),
            "{entry} vs {line}"
        );
    }
    let sources: Vec<&str> = entries
        .iter()
        .filter_map(|e| e["source"].as_str())
        .collect();
    for source in ["session", "broker", "commit", "transcript"] {
        assert!(sources.contains(&source), "no {source} entry");
    }
    assert_eq!(doc["record"], RECORD);
}

#[test]
fn notes_inside_the_document() {
    let rec = recorded();
    let out = replay(&rec, &["--json"]);
    let doc = document(&out);
    let notes: Vec<&str> = doc["notes"]
        .as_array()
        .expect("notes")
        .iter()
        .filter_map(Value::as_str)
        .collect();
    assert!(notes.contains(&NOTE), "{notes:?}");
    assert!(
        out.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}
