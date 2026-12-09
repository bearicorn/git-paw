//! Tmux session and pane orchestration.
//!
//! Checks tmux availability, creates sessions, splits panes, sends commands,
//! applies layouts, and manages attach/reattach. Uses a builder pattern for
//! testability and dry-run support.

mod command;
mod layout;
mod readiness;
mod session;

#[cfg(test)]
mod tests;

pub use command::{
    PaneSpec, TmuxCommand, TmuxSession, TmuxSessionBuilder, build_add_agent_commands,
    build_agent_grid_commands, build_agent_grid_from_pane0_commands, build_agentless_session,
    build_boot_inject_args, build_remove_retile_commands, build_supervisor_session,
    build_supervisor_submit_argv_pair,
};
pub use layout::{agent_row_widths, rebalance_agent_rows};
pub use readiness::{
    PaneReadiness, ReadinessBudget, ReadinessOutcome, blocking_line, classify_pane_readiness,
    classify_pane_startup, gate_pane_for_injection, gate_pane_reporting_relaunch,
    looks_like_bare_shell,
};
pub use session::{
    SessionLiveness, agents_without_live_pane, attach, detach_client, ensure_tmux_installed,
    is_live_agent_process, is_session_alive, is_shell_command, kill_pane, kill_pane_by_id,
    kill_session, list_panes_with_indices, list_panes_with_paths, reconcile_agents_to_panes,
    resolve_pane_id_for_worktree, resolve_session_name, session_liveness, session_liveness_for,
};

// Runner-injected variants the terminal backend (`crate::terminal::tmux`)
// drives, so its argv is assertable without a live tmux server.
pub(crate) use layout::rebalance_agent_rows_with;
pub(crate) use readiness::{answer_dialog_in_pane, relaunch_cli_into_pane};
pub(crate) use session::{
    attach_with, detach_client_with, is_session_alive_with, kill_pane_by_id_with,
    kill_session_with, list_panes_with_indices_with, resolve_pane_id_for_worktree_with,
    session_liveness_for_with,
};

// Private helpers exercised only by the in-crate test module (widened from
// module-private to `pub(crate)` so `tests.rs` can reach them via `super::*`).
#[cfg(test)]
pub(crate) use readiness::{PaneCli, gate_pane_generic, gate_pane_with};
#[cfg(test)]
pub(crate) use session::{
    classify_liveness, has_live_agent_pane_with, kill_pane_with, list_panes_with_paths_with,
    reconcile_agents_to_panes_with, resolve_session_name_with, session_liveness_with,
};
