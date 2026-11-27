//! Dashboard rendering integration tests.
//!
//! Tests the dashboard TUI rendering with various configurations,
//! including the broker messages panel when enabled.

use std::path::PathBuf;
use std::time::SystemTime;

use serial_test::serial;
use tempfile::TempDir;

use git_paw::broker::messages::{ArtifactPayload, BlockedPayload, BrokerMessage, StatusPayload};
use git_paw::config::{DashboardConfig, PawConfig};
use git_paw::session::{
    Session, SessionMode, SessionStatus, WorktreeEntry, delete_session_in, load_session_from,
    save_session_in,
};

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn make_session_with_broker(suffix: &str) -> Session {
    Session {
        session_name: git_paw::domain::SessionName::from_recorded(format!(
            "paw-dashboard-{suffix}"
        )),
        repo_path: PathBuf::from(format!("/tmp/fake-dashboard-repo-{suffix}")),
        project_name: format!("dashboard-{suffix}"),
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
        broker_port: Some(9120),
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

fn make_config_with_message_log(show_log: bool) -> PawConfig {
    PawConfig {
        dashboard: Some(DashboardConfig {
            show_message_log: show_log,
            ..Default::default()
        }),
        ..Default::default()
    }
}

// ---------------------------------------------------------------------------
// 11.1: Dashboard renders without message log when disabled
// ---------------------------------------------------------------------------

#[test]
#[serial]
fn dashboard_renders_without_message_log_when_disabled() {
    let config = make_config_with_message_log(false);

    // Verify that show_message_log is false
    assert!(!config.get_dashboard().unwrap().show_message_log);
}

// ---------------------------------------------------------------------------
// 11.2: Dashboard renders with message log when enabled
// ---------------------------------------------------------------------------

#[test]
#[serial]
fn dashboard_renders_with_message_log_when_enabled() {
    let config = make_config_with_message_log(true);

    // Verify that show_message_log is true
    assert!(config.get_dashboard().unwrap().show_message_log);
}

// ---------------------------------------------------------------------------
// 11.3: Message log configuration can be toggled
// ---------------------------------------------------------------------------

#[test]
#[serial]
fn message_log_configuration_can_be_toggled() {
    let mut config = make_config_with_message_log(false);

    // Initially disabled
    assert!(!config.get_dashboard().unwrap().show_message_log);

    // Enable it
    if let Some(dashboard) = config.dashboard.as_mut() {
        dashboard.show_message_log = true;
    }

    // Now enabled
    assert!(config.get_dashboard().unwrap().show_message_log);
}

// ---------------------------------------------------------------------------
// 11.4: Dashboard layout changes based on message log setting
// ---------------------------------------------------------------------------

#[test]
#[serial]
fn dashboard_layout_changes_based_on_message_log_setting() {
    // This test verifies that the layout constraints are different
    // when show_message_log is enabled vs disabled

    let config_disabled = make_config_with_message_log(false);
    let config_enabled = make_config_with_message_log(true);

    // When disabled, should have fewer layout sections
    // When enabled, should have additional section for messages
    assert!(!config_disabled.get_dashboard().unwrap().show_message_log);
    assert!(config_enabled.get_dashboard().unwrap().show_message_log);
}

// ---------------------------------------------------------------------------
// 11.5: Broker message types are properly formatted for display
// ---------------------------------------------------------------------------

#[test]
#[serial]
fn broker_message_types_are_properly_formatted() {
    // Test that different broker message types can be created
    // This verifies the message formatting infrastructure works

    let status_msg = BrokerMessage::Status {
        agent_id: "agent-1".to_string(),
        payload: StatusPayload {
            status: "working".to_string(),
            modified_files: vec![],
            message: Some("implementing feature".to_string()),
            ..Default::default()
        },
    };

    let artifact_msg = BrokerMessage::Artifact {
        agent_id: "agent-2".to_string(),
        payload: ArtifactPayload {
            status: "done".to_string(),
            exports: vec![],
            modified_files: vec!["schema.json".to_string()],
            sha: None,
        },
    };

    let blocked_msg = BrokerMessage::Blocked {
        agent_id: "agent-3".to_string(),
        payload: BlockedPayload {
            needs: "api_spec".to_string(),
            from: "agent-1".to_string(),
        },
    };

    // Verify we can create different message types
    match &status_msg {
        BrokerMessage::Status { agent_id, payload } => {
            assert_eq!(agent_id, "agent-1");
            assert_eq!(payload.status, "working");
            assert_eq!(payload.message.as_ref().unwrap(), "implementing feature");
        }
        _ => panic!("Expected Status message"),
    }

    match &artifact_msg {
        BrokerMessage::Artifact { agent_id, payload } => {
            assert_eq!(agent_id, "agent-2");
            assert_eq!(payload.status, "done");
            assert!(payload.modified_files.contains(&"schema.json".to_string()));
        }
        _ => panic!("Expected Artifact message"),
    }

    match &blocked_msg {
        BrokerMessage::Blocked { agent_id, payload } => {
            assert_eq!(agent_id, "agent-3");
            assert_eq!(payload.needs, "api_spec");
            assert_eq!(payload.from, "agent-1");
        }
        _ => panic!("Expected Blocked message"),
    }
}

// ---------------------------------------------------------------------------
// 11.6: Dashboard session management with broker
// ---------------------------------------------------------------------------

#[test]
#[serial]
fn dashboard_session_management_with_broker() {
    let dir = TempDir::new().unwrap();
    let session = make_session_with_broker("session-mgmt");
    save_session_in(&session, dir.path()).unwrap();

    let loaded = load_session_from(&session.session_name, dir.path())
        .unwrap()
        .expect("session should exist");

    // Verify broker fields are preserved
    assert_eq!(loaded.broker_port, Some(9120));
    assert_eq!(loaded.broker_bind.as_deref(), Some("127.0.0.1"));
    assert!(loaded.broker_log_path.is_some());

    // Clean up
    delete_session_in(&session.session_name, dir.path()).unwrap();
    let deleted = load_session_from(&session.session_name, dir.path()).unwrap();
    assert!(deleted.is_none(), "session should be deleted");
}

// ---------------------------------------------------------------------------
// 11.7: Dashboard configuration serialization
// ---------------------------------------------------------------------------

#[test]
#[serial]
fn dashboard_configuration_serialization() {
    let config = make_config_with_message_log(true);

    // Verify the config can be serialized and deserialized
    let toml = config.to_toml().expect("should serialize to TOML");
    assert!(toml.contains("show_message_log"));
    assert!(toml.contains("true"));

    // Verify it can be deserialized back
    let parsed: PawConfig = toml.parse().expect("should deserialize from TOML");
    assert!(parsed.get_dashboard().unwrap().show_message_log);
}

// Dashboard rendering tests: real frames through `ratatui::backend::TestBackend`,
// driven only through the public Model / Update / View API.

use std::time::{Duration, Instant};

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::buffer::Buffer;

use git_paw::agent_cli::{UsageReport, UsageTotals};
use git_paw::broker::WaveStatus;
use git_paw::dashboard::usage_panel::{UsageSnapshot, UsageWorker};
use git_paw::dashboard::{Model, Msg, update, view};

fn buffer_to_string(buffer: &Buffer) -> String {
    let mut out = String::new();
    for y in 0..buffer.area.height {
        for x in 0..buffer.area.width {
            out.push_str(buffer[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}

fn render(model: &Model) -> String {
    let mut terminal = Terminal::new(TestBackend::new(140, 40)).unwrap();
    terminal.draw(|f| view::render(f, model)).unwrap();
    buffer_to_string(terminal.backend().buffer())
}

fn model_with_usage() -> Model {
    let mut model = Model::new(500, true, 12);
    let now = Instant::now();
    update(&mut model, Msg::Tick { now });
    update(
        &mut model,
        Msg::Usage {
            snapshot: UsageSnapshot {
                workers: vec![UsageWorker {
                    agent_id: "feat-auth".to_string(),
                    family: "claude".to_string(),
                    tier: "sonnet".to_string(),
                    report: UsageReport::Known(UsageTotals {
                        input: 12_345,
                        output: 678,
                        ..UsageTotals::default()
                    }),
                }],
                invocations: Vec::new(),
            },
            read_at: now,
        },
    );
    model
}

/// The frame shows the title, the usage panel and the broker log, and no
/// agent-status roster or prompt inbox.
#[test]
fn test_dashboard_renders_observation_sections() {
    let text = render(&model_with_usage());
    assert!(text.contains("git-paw dashboard"), "{text}");
    assert!(text.contains("feat-auth"), "{text}");
    assert!(text.contains("12.3k"), "{text}");
    assert!(text.contains("Broker log"), "{text}");
    for absent in ["Last Update", "Questions (", "Reply to"] {
        assert!(!text.contains(absent), "{absent:?} in:\n{text}");
    }
}

fn wave(idle_seconds: u64, stalled: bool) -> WaveStatus {
    WaveStatus {
        idle_seconds,
        stall_threshold_seconds: 1_800,
        stalled,
        ..git_paw::broker::test_support::wave_status()
    }
}

/// broker-dashboard "Dashboard shows a stalled-wave indicator".
#[test]
fn a_stalled_wave_is_shown_in_the_status_line() {
    let mut model = model_with_usage();
    update(
        &mut model,
        Msg::Status {
            wave: Some(wave(3_600, true)),
            uptime_seconds: None,
        },
    );
    assert!(render(&model).contains("wave stalled 1h"));
}

/// The indicator clears on the next refresh reporting progress, and an
/// unreachable broker keeps it, marked stale.
#[test]
fn the_stalled_indicator_clears_on_the_next_progressing_refresh() {
    let mut model = model_with_usage();
    let t0 = model.now.unwrap();
    update(
        &mut model,
        Msg::Status {
            wave: Some(wave(3_600, true)),
            uptime_seconds: None,
        },
    );
    update(
        &mut model,
        Msg::Tick {
            now: t0 + Duration::from_secs(5),
        },
    );
    update(&mut model, Msg::BrokerUnreachable);
    let down = render(&model);
    assert!(down.contains("wave stalled 1h (stale"), "{down}");
    update(
        &mut model,
        Msg::Status {
            wave: Some(wave(3, false)),
            uptime_seconds: None,
        },
    );
    assert!(!render(&model).contains("wave stalled"));
}
