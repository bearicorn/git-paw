//! Golden byte fixtures for every serialized contract edge.
//!
//! The fixtures under `tests/fixtures/wire/` were captured from the encoders
//! as they stood before the wire types were split from the domain model. Each
//! test encodes the equivalent model value and compares the bytes, then
//! decodes the fixture back and compares the value, so a mapper that drops,
//! renames or reorders a field fails here.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::{TimeZone, Utc};
use git_paw::broker::messages::{
    AdvancedMainPayload, AnswerPayload, ArtifactPayload, BlockedPayload, BrokerMessage,
    FeedbackPayload, FileIntent, IntentPayload, LearningPayload, QuestionPayload, Region,
    StatusPayload, VerifiedPayload,
};
use git_paw::session::{
    PaneLayout, RepoAgentEntry, RepoOrchestratorEntry, RepoSessionFile, Session, SessionMode,
    SessionStatus, WorktreeEntry,
};
use git_paw::supervisor::manual_approvals::{self, AggregatedApproval, ManualApproval};

fn fixture_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/wire")
        .join(name)
}

fn fixture(name: &str) -> String {
    std::fs::read_to_string(fixture_path(name))
        .unwrap_or_else(|e| panic!("read fixture {name}: {e}"))
}

/// Removes the leading `"schema_version": 1` line a pretty-printed document
/// gained, asserting it is the first key.
fn strip_version_line(written: &str) -> String {
    let rest = written
        .strip_prefix("{\n  \"schema_version\": 1,\n")
        .unwrap_or_else(|| panic!("schema_version is not the first key:\n{written}"));
    format!("{{\n{rest}")
}

// ---------------------------------------------------------------------------
// Broker messages
// ---------------------------------------------------------------------------

fn merged_at() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 11, 17, 9, 30, 0).unwrap()
}

/// One message per variant, keyed by its fixture file name.
#[allow(clippy::too_many_lines)]
fn broker_messages() -> Vec<(&'static str, BrokerMessage)> {
    vec![
        (
            "agent.status.null-message.json",
            BrokerMessage::Status {
                agent_id: "feat-x".into(),
                payload: StatusPayload {
                    status: "working".into(),
                    modified_files: vec![],
                    message: None,
                    ..StatusPayload::default()
                },
            },
        ),
        (
            "agent.status.full.json",
            BrokerMessage::Status {
                agent_id: "orchestrator".into(),
                payload: StatusPayload {
                    status: "working".into(),
                    modified_files: vec!["src/main.rs".into(), "README.md".into()],
                    message: Some("auditing feat/x".into()),
                    cli: Some("claude".into()),
                    phase: Some("audit".into()),
                    detail: Some(serde_json::json!({"branch": "feat/x", "audit_step": "tests"})),
                    activity: Some("running cargo test".into()),
                },
            },
        ),
        (
            "agent.artifact.json",
            BrokerMessage::Artifact {
                agent_id: "feat-errors".into(),
                payload: ArtifactPayload {
                    status: "committed".into(),
                    exports: vec!["PawError".into()],
                    modified_files: vec!["src/error.rs".into()],
                    sha: None,
                },
            },
        ),
        (
            "agent.blocked.json",
            BrokerMessage::Blocked {
                agent_id: "feat-config".into(),
                payload: BlockedPayload {
                    needs: "PawError type".into(),
                    from: "feat-errors".into(),
                },
            },
        ),
        (
            "agent.verified.json",
            BrokerMessage::Verified {
                agent_id: "feat-x".into(),
                payload: VerifiedPayload {
                    verified_by: "orchestrator".into(),
                    message: Some("tests pass".into()),
                    sha: None,
                },
            },
        ),
        (
            "agent.feedback.json",
            BrokerMessage::Feedback {
                agent_id: "feat-x".into(),
                payload: FeedbackPayload {
                    from: "orchestrator".into(),
                    errors: vec!["clippy: unused import".into()],
                },
            },
        ),
        (
            "agent.answer.json",
            BrokerMessage::Answer {
                agent_id: "feat-x".into(),
                payload: AnswerPayload {
                    from: "orchestrator".into(),
                    answer: "use the shared type".into(),
                    re: Some("which type?".into()),
                },
            },
        ),
        (
            "agent.question.json",
            BrokerMessage::Question {
                agent_id: "feat-x".into(),
                payload: QuestionPayload {
                    question: "which type?".into(),
                },
            },
        ),
        (
            "agent.intent.json",
            BrokerMessage::Intent {
                agent_id: "feat-x".into(),
                payload: IntentPayload {
                    files: vec![
                        FileIntent::Path("src/main.rs".into()),
                        FileIntent::Detailed {
                            path: "src/lib.rs".into(),
                            regions: vec![
                                Region::Function { name: "run".into() },
                                Region::Class {
                                    name: "Config".into(),
                                },
                                Region::Block {
                                    anchor: "## Usage".into(),
                                },
                                Region::Range {
                                    start_line: 10,
                                    end_line: 20,
                                },
                            ],
                        },
                        FileIntent::Detailed {
                            path: "docs/a.md".into(),
                            regions: vec![],
                        },
                    ],
                    summary: "wire the parser".into(),
                    valid_for_seconds: 600,
                },
            },
        ),
        (
            "agent.advanced-main.with-summary.json",
            BrokerMessage::AdvancedMain {
                payload: AdvancedMainPayload {
                    from: "orchestrator".into(),
                    merged_branch: "feat/x".into(),
                    new_main_sha: "0123456789ab".into(),
                    base: "main".into(),
                    merged_at: merged_at(),
                    summary: Some("merged feat/x".into()),
                    merged_sha: None,
                },
            },
        ),
        (
            "agent.advanced-main.no-summary.json",
            BrokerMessage::AdvancedMain {
                payload: AdvancedMainPayload {
                    from: "orchestrator".into(),
                    merged_branch: "feat/x".into(),
                    new_main_sha: "0123456789ab".into(),
                    base: "main".into(),
                    merged_at: merged_at(),
                    summary: None,
                    merged_sha: None,
                },
            },
        ),
        (
            "agent.learning.json",
            BrokerMessage::Learning {
                payload: LearningPayload {
                    id: "00112233aabbccdd".into(),
                    agent_id: "orchestrator".into(),
                    branch_id: Some("feat-x".into()),
                    category: "stuck_duration".into(),
                    title: "feat-x stuck 12m".into(),
                    body: serde_json::json!({"minutes": 12}),
                    timestamp: "2026-11-17T09:30:00Z".into(),
                },
            },
        ),
        (
            "orchestrator.verify-now.json",
            BrokerMessage::VerifyNow {
                branch_id: "feat-x".into(),
                sha: None,
                trigger: None,
            },
        ),
        (
            "orchestrator.verify-now.with-trigger.json",
            BrokerMessage::VerifyNow {
                branch_id: "feat-x".into(),
                trigger: Some("complete".into()),
                sha: Some("def456".into()),
            },
        ),
        (
            "agent.verified.with-sha.json",
            BrokerMessage::Verified {
                agent_id: "feat-x".into(),
                payload: VerifiedPayload {
                    verified_by: "orchestrator".into(),
                    message: Some("tests pass".into()),
                    sha: Some("aaa111".into()),
                },
            },
        ),
        (
            "agent.advanced-main.with-merged-sha.json",
            BrokerMessage::AdvancedMain {
                payload: AdvancedMainPayload {
                    from: "orchestrator".into(),
                    merged_branch: "feat/x".into(),
                    new_main_sha: "0123456789ab".into(),
                    base: "main".into(),
                    merged_at: merged_at(),
                    summary: Some("merged feat/x".into()),
                    merged_sha: Some("bbb222".into()),
                },
            },
        ),
        (
            "orchestrator.freeze.json",
            BrokerMessage::Freeze {
                agent_id: "feat-x".into(),
                sha: "abc123".into(),
            },
        ),
    ]
}

fn encode_message(msg: &BrokerMessage) -> String {
    git_paw::broker::wire::encode(msg).expect("encode broker message")
}

fn decode_message(json: &str) -> BrokerMessage {
    BrokerMessage::from_json(json).expect("decode broker message")
}

#[test]
fn every_broker_message_variant_matches_its_fixture_both_ways() {
    for (name, msg) in broker_messages() {
        let golden = fixture(&format!("broker/{name}"));
        assert_eq!(encode_message(&msg), golden, "encode {name}");
        assert_eq!(decode_message(&golden), msg, "decode {name}");
    }
}

#[test]
fn the_emitted_type_values_are_exactly_the_twelve() {
    let emitted: std::collections::BTreeSet<String> = broker_messages()
        .iter()
        .map(|(_, msg)| {
            git_paw::broker::wire::to_value(msg).unwrap()["type"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect();
    let expected: std::collections::BTreeSet<String> = [
        "agent.status",
        "agent.artifact",
        "agent.blocked",
        "agent.verified",
        "agent.feedback",
        "agent.answer",
        "agent.question",
        "agent.intent",
        "agent.advanced-main",
        "agent.learning",
        "orchestrator.verify-now",
        "orchestrator.freeze",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    assert_eq!(emitted, expected);
}

#[test]
fn each_variant_keeps_its_top_level_layout() {
    for (name, msg) in broker_messages() {
        let value = git_paw::broker::wire::to_value(&msg).unwrap();
        let mut keys: Vec<&str> = value
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        let expected: &[&str] = match value["type"].as_str().unwrap() {
            "agent.advanced-main" if value.get("merged_sha").is_some() => &[
                "base",
                "from",
                "merged_at",
                "merged_branch",
                "merged_sha",
                "new_main_sha",
                "summary",
                "type",
            ],
            "agent.advanced-main" if value.get("summary").is_some() => &[
                "base",
                "from",
                "merged_at",
                "merged_branch",
                "new_main_sha",
                "summary",
                "type",
            ],
            "agent.advanced-main" => &[
                "base",
                "from",
                "merged_at",
                "merged_branch",
                "new_main_sha",
                "type",
            ],
            "agent.learning" => &["payload", "type"],
            "orchestrator.verify-now" if value.get("trigger").is_some() => {
                &["branch_id", "sha", "trigger", "type"]
            }
            "orchestrator.verify-now" => &["branch_id", "type"],
            "orchestrator.freeze" => &["agent_id", "sha", "type"],
            _ => &["agent_id", "payload", "type"],
        };
        assert_eq!(keys, expected, "{name}");
        if value["type"] == "agent.learning" {
            assert!(value["payload"]["agent_id"].is_string(), "{name}");
        }
    }
}

#[test]
fn an_unknown_message_type_is_rejected() {
    let json = r#"{"type":"agent.unknown","agent_id":"feat-x","payload":{}}"#;
    assert!(git_paw::broker::wire::decode(json).is_err());
    assert!(BrokerMessage::from_json(json).is_err());
}

// ---------------------------------------------------------------------------
// Global session file
// ---------------------------------------------------------------------------

fn created_at() -> SystemTime {
    UNIX_EPOCH + Duration::from_mins(29_389_530)
}

fn worktree(branch: &str) -> WorktreeEntry {
    WorktreeEntry {
        branch: branch.into(),
        worktree_path: git_paw::domain::WorktreePath::new(PathBuf::from(format!(
            "/repo/.git-paw/worktrees/{}",
            branch.replace('/', "-")
        ))),
        cli: "claude".into(),
        branch_created: true,
        base_branch: None,
        pending_boot_prompt: None,
        pending_entry_point: None,
        runtime_slot: None,
        profile: None,
        cli_session_id: None,
        conversation_started: None,
        spec_id: None,
        ..git_paw::session::test_support::worktree_entry()
    }
}

fn minimal_session() -> Session {
    Session {
        session_name: git_paw::domain::SessionName::from_recorded("paw-repo".into()),
        repo_path: PathBuf::from("/repo"),
        project_name: "repo".into(),
        created_at: created_at(),
        status: SessionStatus::Active,
        worktrees: vec![worktree("feat/a")],
        broker_port: None,
        broker_bind: None,
        broker_log_path: None,
        mode: SessionMode::Bare,
        dashboard_pane: None,
        layout: None,
        broker_authority: None,
        grid: None,
        orchestrator_invocations: Vec::new(),
        ..git_paw::session::test_support::session()
    }
}

/// One session per era of the file, keyed by its fixture file name. Each era
/// adds the fields the file gained in it.
fn sessions() -> Vec<(&'static str, Session)> {
    let minimal = minimal_session();

    let mut broker = minimal.clone();
    broker.broker_port = Some(9120);
    broker.broker_bind = Some("127.0.0.1".into());
    broker.broker_log_path = Some(PathBuf::from("/data/git-paw/sessions/paw-repo.broker.log"));

    let mut dashboard = broker.clone();
    dashboard.mode = SessionMode::Coordinated;
    dashboard.dashboard_pane = Some(1);
    dashboard.status = SessionStatus::Paused;

    let mut full = dashboard.clone();
    full.layout = Some(PaneLayout::Grid);
    full.broker_authority = Some("deadbeef".into());
    full.status = SessionStatus::Stopped;
    full.worktrees = vec![
        WorktreeEntry {
            base_branch: Some("main".into()),
            pending_boot_prompt: Some("boot".into()),
            pending_entry_point: Some("/opsx:apply x".into()),
            runtime_slot: Some(3),
            profile: Some("reviewer".into()),
            cli_session_id: Some("0f6c1d2e-session".into()),
            spec_id: Some("wire-format-dtos".into()),
            ..worktree("feat/a")
        },
        WorktreeEntry {
            branch_created: false,
            ..worktree("feat/b")
        },
    ];

    let mut started = full.clone();
    started.worktrees[0].conversation_started = Some(true);

    let mut grid = full.clone();
    grid.grid = Some(git_paw::surface::GridSettings {
        max_agents: 12,
        agents_per_row: 3,
        ..Default::default()
    });

    vec![
        ("v0.2.0-minimal.json", minimal),
        ("broker-fields.json", broker),
        ("dashboard-pane.json", dashboard),
        ("cli-session-id.json", full),
        ("conversation-started.json", started),
        ("grid-settings.json", grid),
    ]
}

#[test]
fn every_session_era_matches_its_fixture_both_ways() {
    for (name, session) in sessions() {
        let golden = fixture(&format!("session/{name}"));
        let dir = tempfile::tempdir().unwrap();
        git_paw::session::save_session_in(&session, dir.path()).unwrap();
        let written = std::fs::read_to_string(dir.path().join("paw-repo.json")).unwrap();
        assert_eq!(strip_version_line(&written), golden, "encode {name}");

        let load_dir = tempfile::tempdir().unwrap();
        std::fs::write(load_dir.path().join("paw-repo.json"), &golden).unwrap();
        let loaded = git_paw::session::load_session_from(
            &git_paw::domain::SessionName::from_recorded("paw-repo".to_string()),
            load_dir.path(),
        )
        .unwrap()
        .expect("fixture loads");
        assert_eq!(loaded, session, "decode {name}");
    }
}

#[test]
fn a_fully_populated_session_round_trips_through_save_and_load() {
    let (_, full) = sessions().pop().unwrap();
    let dir = tempfile::tempdir().unwrap();
    git_paw::session::save_session_in(&full, dir.path()).unwrap();
    let loaded = git_paw::session::load_session_from(
        &git_paw::domain::SessionName::from_recorded("paw-repo".to_string()),
        dir.path(),
    )
    .unwrap()
    .unwrap();
    assert_eq!(loaded, full);
}

// ---------------------------------------------------------------------------
// Per-repo discovery file
// ---------------------------------------------------------------------------

fn discovery_files() -> Vec<(&'static str, RepoSessionFile)> {
    let agents = vec![
        RepoAgentEntry {
            branch_id: "feat-a".into(),
            worktree_path: PathBuf::from("/repo/.git-paw/worktrees/feat-a"),
            cli: "claude".into(),
            pane_index: 2,
            ..git_paw::session::test_support::repo_agent_entry()
        },
        RepoAgentEntry {
            branch_id: "feat-b".into(),
            worktree_path: PathBuf::from("/repo/.git-paw/worktrees/feat-b"),
            cli: "codex".into(),
            pane_index: 3,
            ..git_paw::session::test_support::repo_agent_entry()
        },
    ];
    vec![
        (
            "bare.json",
            RepoSessionFile {
                schema_version: git_paw::session::REPO_SESSION_SCHEMA_VERSION,
                session_name: git_paw::domain::SessionName::from_recorded("paw-repo".into())
                    .into_string(),
                agents: agents.clone(),
                orchestrator: None,
                ..git_paw::session::test_support::repo_session_file()
            },
        ),
        (
            "with-orchestrator.json",
            RepoSessionFile {
                schema_version: git_paw::session::REPO_SESSION_SCHEMA_VERSION,
                session_name: git_paw::domain::SessionName::from_recorded("paw-repo".into())
                    .into_string(),
                agents,
                orchestrator: Some(RepoOrchestratorEntry {
                    cli: "claude".into(),
                    pane_index: 0,
                }),
                ..git_paw::session::test_support::repo_session_file()
            },
        ),
    ]
}

#[test]
fn every_discovery_file_matches_its_fixture_both_ways() {
    for (name, file) in discovery_files() {
        let golden = fixture(&format!("discovery/{name}"));
        let repo = tempfile::tempdir().unwrap();
        git_paw::session::write_repo_session_file(repo.path(), &file).unwrap();
        let written = std::fs::read_to_string(git_paw::session::repo_session_path(
            repo.path(),
            &git_paw::domain::SessionName::from_recorded("paw-repo".to_string()),
        ))
        .unwrap();
        assert_eq!(strip_version_line(&written), golden, "encode {name}");

        let load_repo = tempfile::tempdir().unwrap();
        let path = git_paw::session::repo_session_path(
            load_repo.path(),
            &git_paw::domain::SessionName::from_recorded("paw-repo".to_string()),
        );
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &golden).unwrap();
        let loaded = git_paw::session::read_repo_session_file(
            load_repo.path(),
            &git_paw::domain::SessionName::from_recorded("paw-repo".to_string()),
        )
        .unwrap()
        .expect("fixture loads");
        assert_eq!(loaded, file, "decode {name}");
    }
}

// ---------------------------------------------------------------------------
// Manual-approvals log
// ---------------------------------------------------------------------------

fn approvals() -> Vec<ManualApproval> {
    vec![
        ManualApproval {
            timestamp: "2026-11-17T09:00:00Z".into(),
            agent_id: "feat-a".into(),
            pattern: "cargo test".into(),
            first_seen: true,
            ..git_paw::supervisor::manual_approvals::test_support::manual_approval()
        },
        ManualApproval {
            timestamp: "2026-11-17T09:05:00Z".into(),
            agent_id: "feat-b".into(),
            pattern: "./scripts/deploy.sh".into(),
            first_seen: true,
            ..git_paw::supervisor::manual_approvals::test_support::manual_approval()
        },
        ManualApproval {
            timestamp: "2026-11-17T09:10:00Z".into(),
            agent_id: "feat-a".into(),
            pattern: "cargo test".into(),
            first_seen: false,
            ..git_paw::supervisor::manual_approvals::test_support::manual_approval()
        },
    ]
}

#[test]
fn manual_approvals_log_matches_its_fixture() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("paw-repo.manual-approvals.jsonl");
    for approval in approvals() {
        manual_approvals::append_line(&approval, &log).unwrap();
    }
    let written = std::fs::read_to_string(&log).unwrap();
    for line in written.lines() {
        assert!(line.starts_with(r#"{"schema_version":1,"#), "{line}");
    }
    assert_eq!(
        written.replace(r#""schema_version":1,"#, ""),
        fixture("approvals/manual-approvals.jsonl"),
        "apart from the version field the bytes are unchanged"
    );
}

#[test]
fn manual_approvals_fixture_aggregates_to_the_expected_rows() {
    let rows =
        manual_approvals::aggregate(&fixture_path("approvals/manual-approvals.jsonl")).unwrap();
    assert_eq!(
        rows,
        vec![
            AggregatedApproval {
                pattern: "cargo test".into(),
                count: 2,
                first_seen: "2026-11-17T09:00:00Z".into(),
                last_seen: "2026-11-17T09:10:00Z".into(),
            },
            AggregatedApproval {
                pattern: "./scripts/deploy.sh".into(),
                count: 1,
                first_seen: "2026-11-17T09:05:00Z".into(),
                last_seen: "2026-11-17T09:05:00Z".into(),
            },
        ]
    );
}
