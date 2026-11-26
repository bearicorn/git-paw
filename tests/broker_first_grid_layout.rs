//! A coordinated launch with the broker opens its session with only the
//! dashboard, starts the broker, and fills the agent grid once every agent is
//! attached. These real-tmux tests show the filled grid is laid out exactly
//! like one opened at once — for the default column count and a configured
//! `[layout] agents_per_row` — on a private tmux socket.

use std::path::Path;
use std::process::Command;

use git_paw::domain::SessionName;
use git_paw::session::SessionMode;
use git_paw::surface::GridSettings;
use git_paw::terminal::tmux::TmuxBackend;
use git_paw::terminal::{GridGeometry, SessionPlan, SurfaceSpec, TerminalBackend};
use serial_test::serial;

mod helpers;
use helpers::TmuxTestEnv;

fn surface(label: &str, dir: &Path) -> SurfaceSpec {
    SurfaceSpec {
        label: label.to_string(),
        owner: dir.to_path_buf(),
        launch_command: ":".to_string(),
        ..Default::default()
    }
}

fn plan(name: &str, dir: &Path, agents: usize, grid: GridSettings) -> SessionPlan {
    SessionPlan {
        name: SessionName::from_recorded(name.to_string()),
        mode: SessionMode::Coordinated,
        dashboard: Some(surface("dashboard", dir)),
        surfaces: (0..agents)
            .map(|i| surface(&format!("agent-{i}"), dir))
            .collect(),
        show_labels: true,
        grid,
        ..git_paw::terminal::test_support::session_plan()
    }
}

/// The even-column pass every launch ends with.
fn rebalance(backend: &dyn TerminalBackend, plan: &SessionPlan) {
    backend
        .layout(
            &plan.name,
            &GridGeometry {
                first_agent: 1,
                agent_count: plan.surfaces.len(),
                has_top_row: true,
                agents_per_row: plan.grid.agents_per_row,
                ..Default::default()
            },
        )
        .expect("rebalance");
}

/// Window 0's pane geometry, one `index left top width height` line per pane.
fn geometry(session: &str) -> String {
    let out = Command::new("tmux")
        .args([
            "list-panes",
            "-t",
            &format!("{session}:0"),
            "-F",
            "#{pane_index} #{pane_left} #{pane_top} #{pane_width} #{pane_height}",
        ])
        .output()
        .expect("list panes");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn assert_filled_grid_matches(grid: GridSettings, agents: usize) {
    let env = TmuxTestEnv::new();
    let _guard = env.apply_to_process();
    let dir = tempfile::tempdir().unwrap();
    let backend = TmuxBackend::new();

    let at_once = plan("paw-grid-at-once", dir.path(), agents, grid);
    backend.open_session(&at_once).expect("open full session");
    rebalance(&backend, &at_once);

    let filled = plan("paw-grid-filled", dir.path(), agents, grid);
    let dashboard_only = SessionPlan {
        surfaces: Vec::new(),
        ..filled.clone()
    };
    backend
        .open_session(&dashboard_only)
        .expect("open dashboard-only session");
    backend.fill_grid(&filled).expect("fill grid");
    rebalance(&backend, &filled);

    let expected = geometry("paw-grid-at-once");
    assert_eq!(expected.lines().count(), agents + 1, "{expected}");
    assert_eq!(geometry("paw-grid-filled"), expected);
}

#[test]
#[serial]
fn filled_grid_matches_the_default_layout() {
    assert_filled_grid_matches(GridSettings::default(), 7);
}

#[test]
#[serial]
fn filled_grid_matches_a_configured_column_count() {
    assert_filled_grid_matches(
        GridSettings {
            agents_per_row: 3,
            ..GridSettings::default()
        },
        7,
    );
}
