//! Argv fixtures for [`TmuxBackend`] (`code-architecture`, "Launch argv is
//! unchanged").
//!
//! Each `fixtures/<plan>.json` was captured from the orchestration path BEFORE
//! any call site moved behind the port — the builders run through a recording
//! runner, the direct `Command::new("tmux")` sites transcribed from source —
//! and lists every tmux invocation in order with its stdio disposition. Each
//! test drives the same fixed plan through the backend and requires the
//! identical sequence.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::Deserialize;

use super::TmuxBackend;
use crate::command_runner::{CommandOutput, CommandRunner, CommandStatus};
use crate::session::SessionMode;
use crate::terminal::{
    GridGeometry, Key, SessionLiveness, SessionPlan, SurfacePlacement, SurfaceSpec, TerminalBackend,
};

/// One recorded invocation, in the fixture files' shape.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
struct Call {
    argv: Vec<String>,
    stdio: String,
}

/// A runner that records each call with its stdio disposition and answers
/// the reads the fixtures were captured against.
#[derive(Default)]
struct Recorder {
    calls: RefCell<Vec<Call>>,
    /// A captured call whose argv contains this text fails, as tmux does.
    fail_on: Option<&'static str>,
}

impl Recorder {
    fn answer(args: &[&str]) -> &'static str {
        let joined = args.join(" ");
        if joined.contains("#{window_width}") {
            "480"
        } else if joined.contains("#{pane_id} #{pane_current_path}") {
            "%0 /repo\n%1 /repo/.git-paw/worktrees/feat-a\n%2 /repo/.git-paw/worktrees/feat-b\n"
        } else if joined.contains("#{pane_index} #{pane_current_path}") {
            "0 /repo\n1 /repo/.git-paw/worktrees/feat-a\n2 /repo/.git-paw/worktrees/feat-b\n"
        } else if joined.contains("#{pane_index}|") {
            "0|git-paw|dashboard\n1|claude|feat/a\n"
        } else if joined.contains("#{pane_current_command}") {
            "claude\n"
        } else {
            ""
        }
    }

    fn push(&self, args: &[&str], stdio: &str) {
        let mut recorded = vec!["tmux".to_string()];
        recorded.extend(args.iter().map(|s| (*s).to_string()));
        self.calls.borrow_mut().push(Call {
            argv: recorded,
            stdio: stdio.to_string(),
        });
    }
}

impl CommandRunner for &Recorder {
    fn run(&self, program: &str, args: &[&str]) -> std::io::Result<CommandOutput> {
        assert_eq!(program, "tmux");
        self.push(args, "captured");
        if let Some(needle) = self.fail_on
            && args.join(" ").contains(needle)
        {
            return Ok(CommandOutput {
                success: false,
                code: Some(1),
                stdout: Vec::new(),
                stderr: b"scripted failure".to_vec(),
                ..Default::default()
            });
        }
        Ok(CommandOutput {
            success: true,
            code: Some(0),
            stdout: Recorder::answer(args).as_bytes().to_vec(),
            stderr: Vec::new(),
            ..Default::default()
        })
    }

    fn run_inheriting_stdio(&self, program: &str, args: &[&str]) -> std::io::Result<CommandStatus> {
        assert_eq!(program, "tmux");
        self.push(args, "inherited");
        Ok(CommandStatus {
            success: true,
            code: Some(0),
            ..Default::default()
        })
    }
}

fn fixture(name: &str) -> Vec<Call> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src/terminal/fixtures")
        .join(format!("{name}.json"));
    serde_json::from_str(&std::fs::read_to_string(&path).unwrap())
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// Runs `drive` against a recording backend and requires `name`'s fixture.
fn assert_matches_fixture(name: &str, drive: impl FnOnce(&TmuxBackend<&Recorder>)) {
    let recorder = Recorder::default();
    drive(&TmuxBackend::with_runner(&recorder));
    let got = recorder.calls.into_inner();
    let want = fixture(name);
    for (i, (g, w)) in got.iter().zip(&want).enumerate() {
        assert_eq!(g, w, "{name}: invocation {i} differs");
    }
    assert_eq!(got.len(), want.len(), "{name}: invocation count differs");
}

const SESSION: &str = "paw-proj";
const DASHBOARD_COMMAND: &str = "'/opt/bin/git-paw' __dashboard";
const BROKER_URL: &str = "http://127.0.0.1:9119";

fn worktree(x: &str) -> PathBuf {
    PathBuf::from(format!("/repo/.git-paw/worktrees/feat-{x}"))
}

fn agent(x: &str, cli: &str) -> SurfaceSpec {
    SurfaceSpec {
        label: format!("feat/{x}"),
        owner: worktree(x),
        launch_command: cli.to_string(),
    }
}

fn dashboard() -> SurfaceSpec {
    SurfaceSpec {
        label: "dashboard".to_string(),
        owner: PathBuf::from("/repo"),
        launch_command: DASHBOARD_COMMAND.to_string(),
    }
}

fn six_agents() -> Vec<SurfaceSpec> {
    vec![
        agent("a", "claude"),
        agent("b", "codex"),
        agent("c", "claude"),
        agent("d", "claude"),
        agent("e", "claude"),
        agent("f", "claude"),
    ]
}

fn grid(first_agent: usize, agent_count: usize) -> GridGeometry {
    GridGeometry {
        first_agent,
        agent_count,
        has_top_row: first_agent > 0,
        agents_per_row: crate::surface::DEFAULT_AGENTS_PER_ROW,
    }
}

fn plan(mode: SessionMode, surfaces: Vec<SurfaceSpec>, broker: bool, styled: bool) -> SessionPlan {
    SessionPlan {
        name: crate::domain::SessionName::from_recorded(SESSION.to_string()),
        mode,
        dashboard: broker.then(dashboard),
        surfaces,
        root: PathBuf::from("/repo"),
        env: if broker {
            vec![("GIT_PAW_BROKER_URL".to_string(), BROKER_URL.to_string())]
        } else {
            Vec::new()
        },
        mouse: styled,
        show_labels: styled,
        grid: crate::surface::GridSettings::default(),
    }
}

#[test]
fn launch_argv_is_unchanged_for_a_bare_broker_session_with_logging() {
    assert_matches_fixture("launch_bare_broker", |b| {
        let plan = plan(
            SessionMode::Bare,
            vec![agent("a", "claude"), agent("b", "codex")],
            true,
            true,
        );
        b.open_session(&plan).unwrap();
        for (i, x) in ["a", "b"].iter().enumerate() {
            let log = PathBuf::from(format!("/repo/.git-paw/logs/paw-proj/feat-{x}.cast"));
            b.stream_to(
                &b.surface_at(
                    &crate::domain::SessionName::from_recorded(SESSION.to_string()),
                    1 + i,
                ),
                &log,
            )
            .unwrap();
        }
        b.layout(
            &crate::domain::SessionName::from_recorded(SESSION.to_string()),
            &grid(1, 2),
        )
        .unwrap();
    });
}

#[test]
fn launch_argv_is_unchanged_for_a_bare_session_with_a_second_grid_row() {
    assert_matches_fixture("launch_bare_no_broker_six", |b| {
        b.open_session(&plan(SessionMode::Bare, six_agents(), false, false))
            .unwrap();
        b.layout(
            &crate::domain::SessionName::from_recorded(SESSION.to_string()),
            &grid(0, 6),
        )
        .unwrap();
    });
}

#[test]
fn launch_argv_is_unchanged_for_a_supervised_session_with_a_second_grid_row() {
    assert_matches_fixture("launch_supervised_six", |b| {
        b.open_session(&plan(SessionMode::Coordinated, six_agents(), true, true))
            .unwrap();
        b.layout(
            &crate::domain::SessionName::from_recorded(SESSION.to_string()),
            &grid(1, 6),
        )
        .unwrap();
    });
}

#[test]
fn recovery_argv_is_unchanged_for_a_supervised_session() {
    assert_matches_fixture("recover_supervised_two", |b| {
        let agents = vec![agent("a", "claude"), agent("b", "codex")];
        b.open_session(&plan(SessionMode::Coordinated, agents, true, true))
            .unwrap();
        b.layout(
            &crate::domain::SessionName::from_recorded(SESSION.to_string()),
            &grid(1, 2),
        )
        .unwrap();
    });
}

#[test]
fn add_argv_is_unchanged_within_a_row() {
    assert_matches_fixture("add_same_row", |b| {
        let placement = SurfacePlacement::AppendToGrid {
            grid: grid(1, 2),
            show_labels: true,
        };
        let added = b
            .spawn_surface(
                &crate::domain::SessionName::from_recorded(SESSION.to_string()),
                &agent("c", "claude"),
                &placement,
            )
            .unwrap();
        assert_eq!(
            added,
            b.surface_at(
                &crate::domain::SessionName::from_recorded(SESSION.to_string()),
                3
            )
        );
        b.layout(
            &crate::domain::SessionName::from_recorded(SESSION.to_string()),
            &grid(1, 3),
        )
        .unwrap();
    });
}

#[test]
fn add_argv_is_unchanged_when_the_new_surface_starts_a_full_width_row() {
    assert_matches_fixture("add_new_row", |b| {
        let placement = SurfacePlacement::AppendToGrid {
            grid: grid(1, 5),
            show_labels: true,
        };
        b.spawn_surface(
            &crate::domain::SessionName::from_recorded(SESSION.to_string()),
            &agent("f", "claude"),
            &placement,
        )
        .unwrap();
        b.layout(
            &crate::domain::SessionName::from_recorded(SESSION.to_string()),
            &grid(1, 6),
        )
        .unwrap();
    });
}

#[test]
fn remove_argv_is_unchanged() {
    assert_matches_fixture("remove", |b| {
        let surface = b
            .surface_owned_by(
                &crate::domain::SessionName::from_recorded(SESSION.to_string()),
                &worktree("b"),
            )
            .unwrap()
            .expect("feat-b's surface is listed");
        b.kill(&surface).unwrap();
        b.reflow_rows(
            &crate::domain::SessionName::from_recorded(SESSION.to_string()),
            &grid(1, 1),
        )
        .unwrap();
        b.layout(
            &crate::domain::SessionName::from_recorded(SESSION.to_string()),
            &grid(1, 1),
        )
        .unwrap();
    });
}

#[test]
fn prompt_submit_argv_is_unchanged() {
    assert_matches_fixture("submit_prompt", |b| {
        let surface = b.surface_at(
            &crate::domain::SessionName::from_recorded(SESSION.to_string()),
            2,
        );
        b.send_text(&surface, "do the thing").unwrap();
        b.send_key(&surface, Key::Enter).unwrap();
    });
}

#[test]
fn entry_point_submit_argv_is_unchanged() {
    assert_matches_fixture("entry_point_submit", |b| {
        let surface = b.surface_at(
            &crate::domain::SessionName::from_recorded(SESSION.to_string()),
            1,
        );
        for _ in 0..3 {
            assert!(b.capture_tail(&surface).is_some());
        }
        assert_eq!(b.foreground_process(&surface).as_deref(), Some("claude"));
        b.send_text(&surface, "/opsx:apply feat-a").unwrap();
        assert!(b.capture_tail(&surface).is_some());
        b.send_key(&surface, Key::Enter).unwrap();
    });
}

#[test]
fn boot_prefill_argv_is_unchanged() {
    assert_matches_fixture("boot_prefill", |b| {
        b.prefill_text(
            &b.surface_at(
                &crate::domain::SessionName::from_recorded(SESSION.to_string()),
                1,
            ),
            "BOOT",
        )
        .unwrap();
    });
}

#[test]
fn restart_from_pause_dashboard_argv_is_unchanged() {
    assert_matches_fixture("restart_dashboard", |b| {
        let anchor = b.surface_at(
            &crate::domain::SessionName::from_recorded(SESSION.to_string()),
            0,
        );
        let spawned = b
            .spawn_surface(
                &crate::domain::SessionName::from_recorded(SESSION.to_string()),
                &dashboard(),
                &SurfacePlacement::Before(anchor.clone()),
            )
            .unwrap();
        assert_eq!(spawned, anchor);
    });
}

#[test]
fn capture_argv_is_unchanged() {
    assert_matches_fixture("capture", |b| {
        b.capture_tail(&b.surface_at(
            &crate::domain::SessionName::from_recorded(SESSION.to_string()),
            3,
        ));
    });
}

/// Spec scenario "The styled read's argv is pinned".
#[test]
fn styled_capture_argv_is_pinned() {
    assert_matches_fixture("capture_styled", |b| {
        b.capture_styled(&b.surface_at(
            &crate::domain::SessionName::from_recorded(SESSION.to_string()),
            3,
        ));
    });
}

#[test]
fn drive_loop_listing_argv_is_unchanged_and_reports_owners_by_position() {
    assert_matches_fixture("drive_list", |b| {
        let listed = b
            .list_surfaces(&crate::domain::SessionName::from_recorded(
                SESSION.to_string(),
            ))
            .unwrap();
        let owners: Vec<(usize, Option<PathBuf>)> =
            listed.into_iter().map(|s| (s.position, s.owner)).collect();
        assert_eq!(
            owners,
            vec![
                (0, Some(PathBuf::from("/repo"))),
                (1, Some(worktree("a"))),
                (2, Some(worktree("b"))),
            ]
        );
    });
}

#[test]
fn held_prompt_resolution_argv_is_unchanged() {
    assert_matches_fixture("held_prompt_resolution", |b| {
        b.list_surfaces(&crate::domain::SessionName::from_recorded(
            SESSION.to_string(),
        ))
        .unwrap();
    });
}

#[test]
fn key_dispatch_argv_is_unchanged() {
    assert_matches_fixture("keys", |b| {
        let surface = b.surface_at(
            &crate::domain::SessionName::from_recorded(SESSION.to_string()),
            2,
        );
        b.send_key(&surface, Key::ClearLine).unwrap();
        b.send_text(&surface, "hello").unwrap();
        b.send_key(&surface, Key::Enter).unwrap();
    });
}

#[test]
fn inventory_argv_is_unchanged() {
    assert_matches_fixture("inventory", |b| {
        b.list_surfaces(&crate::domain::SessionName::from_recorded(
            SESSION.to_string(),
        ))
        .unwrap();
        let surface = b.surface_at(
            &crate::domain::SessionName::from_recorded(SESSION.to_string()),
            1,
        );
        b.label_of(&surface);
        b.capture_tail(&surface);
    });
}

#[test]
fn liveness_argv_is_unchanged() {
    assert_matches_fixture("liveness", |b| {
        let an_hour_ago = SystemTime::now() - Duration::from_secs(3600);
        assert_eq!(
            b.liveness(
                &crate::domain::SessionName::from_recorded(SESSION.to_string()),
                an_hour_ago,
                1
            ),
            SessionLiveness::Alive
        );
    });
}

#[test]
fn session_lifecycle_argv_is_unchanged() {
    assert_matches_fixture("session_alive_and_close", |b| {
        assert!(
            b.session_alive(&crate::domain::SessionName::from_recorded(
                SESSION.to_string()
            ))
            .unwrap()
        );
        b.close_session(&crate::domain::SessionName::from_recorded(
            SESSION.to_string(),
        ))
        .unwrap();
        b.attach(&crate::domain::SessionName::from_recorded(
            SESSION.to_string(),
        ))
        .unwrap();
        b.detach_clients(&crate::domain::SessionName::from_recorded(
            SESSION.to_string(),
        ))
        .unwrap();
    });
}

#[test]
fn a_failed_screen_read_is_no_screen_not_an_empty_one() {
    struct Failing;
    impl CommandRunner for Failing {
        fn run(&self, _: &str, _: &[&str]) -> std::io::Result<CommandOutput> {
            Ok(CommandOutput {
                success: false,
                code: Some(1),
                stdout: Vec::new(),
                stderr: b"can't find pane".to_vec(),
                ..Default::default()
            })
        }
        fn run_inheriting_stdio(&self, _: &str, _: &[&str]) -> std::io::Result<CommandStatus> {
            Ok(CommandStatus {
                success: false,
                code: Some(1),
                ..Default::default()
            })
        }
    }
    let b = TmuxBackend::with_runner(Failing);
    let surface = b.surface_at(
        &crate::domain::SessionName::from_recorded(SESSION.to_string()),
        1,
    );
    assert_eq!(b.capture_tail(&surface), None);
    assert_eq!(b.foreground_process(&surface), None);
    assert!(b.send_text(&surface, "x").is_err());
    assert!(b.send_key(&surface, Key::Enter).is_err());
}

#[test]
fn readiness_relaunch_and_dialog_answer_argv_is_unchanged() {
    assert_matches_fixture("readiness", |b| {
        let surface = b.surface_at(
            &crate::domain::SessionName::from_recorded(SESSION.to_string()),
            2,
        );
        b.relaunch_surface(&surface, "claude --dangerously-skip-permissions")
            .unwrap();
        b.answer_dialog(&surface, 1).unwrap();
    });
}

/// The one intended behaviour difference (design.md, D8): a screen that is
/// not valid UTF-8 is a failed read, not a lossily-decoded screen. The
/// pre-port entry-point wait decoded lossily; through the port such a surface
/// never reads as idle, so its entry point is reported, never typed.
#[test]
fn a_screen_that_is_not_valid_utf8_is_a_failed_read() {
    struct InvalidUtf8;
    impl CommandRunner for InvalidUtf8 {
        fn run(&self, _: &str, _: &[&str]) -> std::io::Result<CommandOutput> {
            Ok(CommandOutput {
                success: true,
                code: Some(0),
                stdout: vec![b'?', 0xff, 0xfe, b'\n'],
                stderr: Vec::new(),
                ..Default::default()
            })
        }
        fn run_inheriting_stdio(&self, _: &str, _: &[&str]) -> std::io::Result<CommandStatus> {
            Ok(CommandStatus {
                success: true,
                code: Some(0),
                ..Default::default()
            })
        }
    }
    let b = TmuxBackend::with_runner(InvalidUtf8);
    assert_eq!(
        b.capture_tail(&b.surface_at(
            &crate::domain::SessionName::from_recorded(SESSION.to_string()),
            1
        )),
        None
    );
}

/// The service operations are new with `broker-host-separation`, so their
/// fixtures pin the argv they were introduced with: a detached window named
/// after the service at the session's next free index (window 0 untouched),
/// killed and listed by that name.
#[test]
fn service_spawn_argv_is_a_detached_named_window() {
    assert_matches_fixture("service_spawn", |b| {
        let handle = b
            .spawn_service(
                &crate::domain::SessionName::from_recorded(SESSION.to_string()),
                "broker",
                "'/opt/bin/git-paw' __broker --session paw-proj",
                Path::new("/repo"),
            )
            .unwrap();
        assert_eq!(
            handle,
            b.service(
                &crate::domain::SessionName::from_recorded(SESSION.to_string()),
                "broker"
            )
        );
    });
}

#[test]
fn service_stop_argv_kills_the_named_window() {
    assert_matches_fixture("service_stop", |b| {
        b.stop_service(&b.service(
            &crate::domain::SessionName::from_recorded(SESSION.to_string()),
            "broker",
        ))
        .unwrap();
    });
}

#[test]
fn service_alive_argv_lists_window_names() {
    assert_matches_fixture("service_alive", |b| {
        assert!(
            !b.service_alive(&b.service(
                &crate::domain::SessionName::from_recorded(SESSION.to_string()),
                "broker"
            ))
            .unwrap()
        );
    });
}

/// A runner whose `kill-window` fails and whose `list-windows` answers
/// `windows` (or fails, for a dead session, when `None`).
struct ServiceRunner {
    windows: Option<&'static str>,
}

impl CommandRunner for ServiceRunner {
    fn run(&self, _: &str, args: &[&str]) -> std::io::Result<CommandOutput> {
        let listing = args.first() == Some(&"list-windows");
        let (success, stdout) = match (listing, self.windows) {
            (true, Some(w)) => (true, w.as_bytes().to_vec()),
            _ => (false, Vec::new()),
        };
        Ok(CommandOutput {
            success,
            code: Some(i32::from(!success)),
            stdout,
            stderr: Vec::new(),
            ..Default::default()
        })
    }
    fn run_inheriting_stdio(&self, _: &str, _: &[&str]) -> std::io::Result<CommandStatus> {
        Ok(CommandStatus {
            success: true,
            code: Some(0),
            ..Default::default()
        })
    }
}

#[test]
fn service_alive_matches_the_window_name_exactly() {
    let b = TmuxBackend::with_runner(ServiceRunner {
        windows: Some("paw\nbroker-old\nbroker\n"),
    });
    assert!(
        b.service_alive(&b.service(
            &crate::domain::SessionName::from_recorded(SESSION.to_string()),
            "broker"
        ))
        .unwrap()
    );
    let b = TmuxBackend::with_runner(ServiceRunner {
        windows: Some("paw\nbroker-old\n"),
    });
    assert!(
        !b.service_alive(&b.service(
            &crate::domain::SessionName::from_recorded(SESSION.to_string()),
            "broker"
        ))
        .unwrap()
    );
}

#[test]
fn a_dead_session_has_no_running_service() {
    let b = TmuxBackend::with_runner(ServiceRunner { windows: None });
    assert!(
        !b.service_alive(&b.service(
            &crate::domain::SessionName::from_recorded(SESSION.to_string()),
            "broker"
        ))
        .unwrap()
    );
}

#[test]
fn stopping_a_service_that_is_already_gone_is_not_an_error() {
    let b = TmuxBackend::with_runner(ServiceRunner {
        windows: Some("paw\n"),
    });
    assert!(
        b.stop_service(&b.service(
            &crate::domain::SessionName::from_recorded(SESSION.to_string()),
            "broker"
        ))
        .is_ok()
    );
    let b = TmuxBackend::with_runner(ServiceRunner { windows: None });
    assert!(
        b.stop_service(&b.service(
            &crate::domain::SessionName::from_recorded(SESSION.to_string()),
            "broker"
        ))
        .is_ok()
    );
}

#[test]
fn a_service_that_survives_its_kill_is_an_error() {
    let b = TmuxBackend::with_runner(ServiceRunner {
        windows: Some("broker\n"),
    });
    assert!(
        b.stop_service(&b.service(
            &crate::domain::SessionName::from_recorded(SESSION.to_string()),
            "broker"
        ))
        .is_err()
    );
}

/// `open_session` owns what it creates: a split that fails after
/// `new-session` succeeded kills the half-built session, and a failing
/// `new-session` (the name is held by another launch) kills nothing.
#[test]
fn a_failed_open_kills_only_a_session_it_created() {
    let surfaces = vec![agent("a", "claude"), agent("b", "claude")];
    for (fail_on, kills) in [("split-window", true), ("new-session", false)] {
        let recorder = Recorder {
            fail_on: Some(fail_on),
            ..Recorder::default()
        };
        let backend = TmuxBackend::with_runner(&recorder);
        let result = backend.open_session(&plan(SessionMode::Bare, surfaces.clone(), true, true));
        assert!(result.is_err(), "failing {fail_on} fails the open");
        let killed = recorder
            .calls
            .borrow()
            .iter()
            .any(|c| c.argv.join(" ") == format!("tmux kill-session -t {SESSION}"));
        assert_eq!(
            killed, kills,
            "failing {fail_on}: kill-session issued = {killed}"
        );
    }
}

/// A broker-first coordinated session without a dashboard opens with a
/// placeholder pane 0 — a no-op at the repository root, no shell — and filling
/// its grid replaces that pane with the first agent, so the agents run from
/// pane 0 with no dashboard row.
#[test]
fn a_dashboard_less_broker_first_session_fills_its_grid_from_pane_0() {
    let recorder = Recorder::default();
    let backend = TmuxBackend::with_runner(&recorder);
    let mut plan = plan(SessionMode::Coordinated, Vec::new(), true, true);
    plan.dashboard = None;
    backend.open_session(&plan).unwrap();
    plan.surfaces = vec![agent("a", "claude"), agent("b", "codex")];
    backend.fill_grid(&plan).unwrap();

    let calls: Vec<String> = recorder
        .calls
        .into_inner()
        .into_iter()
        .map(|c| c.argv.join(" "))
        .collect();
    let new_session = calls
        .iter()
        .find(|c| c.starts_with("tmux new-session"))
        .expect("new-session");
    assert!(!new_session.contains(DASHBOARD_COMMAND), "{calls:#?}");
    assert!(
        new_session.ends_with(" -c /repo sleep 2147483647"),
        "pane 0 is a no-op at the repository root: {new_session}"
    );
    assert!(
        calls.iter().all(|c| !c.contains(DASHBOARD_COMMAND)),
        "no dashboard runs: {calls:#?}"
    );
    let split = calls
        .iter()
        .position(|c| {
            c == &format!(
                "tmux split-window -t {SESSION}:0.0 -c {}",
                worktree("a").display()
            )
        })
        .expect("the first agent's shell starts in its worktree");
    assert_eq!(
        calls.get(split + 1).map(String::as_str),
        Some(format!("tmux kill-pane -t {SESSION}:0.0").as_str()),
        "the placeholder goes, so the first agent becomes pane 0: {calls:#?}"
    );
    let env = calls
        .iter()
        .position(|c| c.contains("set-environment") && c.contains(BROKER_URL))
        .expect("broker env set");
    assert!(env < split, "the first agent starts after the env is set");
    assert!(
        calls.iter().any(|c| c.starts_with(&format!(
            "tmux send-keys -t {SESSION}:0.0 {}",
            agent("a", "claude").launch_command
        ))),
        "{calls:#?}"
    );
    assert!(
        calls.iter().any(|c| c.starts_with(&format!(
            "tmux send-keys -t {SESSION}:0.1 {}",
            agent("b", "codex").launch_command
        ))),
        "{calls:#?}"
    );
    assert!(
        calls.iter().all(|c| !c.contains(&format!("{SESSION}:0.2"))),
        "two agents use panes 0 and 1 only: {calls:#?}"
    );
}
