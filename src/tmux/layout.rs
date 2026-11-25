//! Supervisor-grid pane geometry and live row rebalancing (design D4, G3).
//!
//! Pure per-pane column-width computation plus the live `resize-pane` pass
//! that makes each agent row equal-width.

use crate::command_runner::{CommandRunner, RealCommandRunner};
use crate::error::PawError;

/// Compute the per-pane column-width resize targets for the equal-width row
/// rebalance (design D4, G3), given the live `window_width` and total
/// `agent_count`, for rows of up to `agents_per_row` panes.
///
/// A launch sizes each in-row `split-window -h` in whole columns of the
/// 480-column launch canvas, `git paw add` halves the row's last pane, and an
/// attached terminal rescales the window — so a row's widths drift from
/// equal (the v0.8.0 G3 failure was a raw 3-agent row at 50/25/25). For each
/// agent row (up to `agents_per_row` panes) this resizes every pane but the
/// last to an equal share of the row's full width (`window_width` less the
/// one-column pane separators), never to a share of the pane a split cut. The division's remainder is spread one
/// column per pane from the left and the last pane takes what is left, so the
/// row is equal-width within a one-column tolerance after any sequence of
/// `add` and `remove`.
/// Returns `(pane_index, columns)` pairs for the panes to resize (the last
/// pane of each row is omitted). `first_agent` is the pane index of the first
/// coding agent, as the session's
/// [`SessionLayout`](crate::surface::SessionLayout) answers it.
///
/// Pure (no IO) so the row arithmetic is unit-testable; the live application
/// is [`rebalance_agent_rows`].
#[must_use]
pub fn agent_row_widths(
    window_width: usize,
    first_agent: usize,
    agent_count: usize,
    agents_per_row: usize,
) -> Vec<(usize, usize)> {
    let mut targets = Vec::new();
    if window_width == 0 || agents_per_row == 0 {
        return targets;
    }
    let mut row_first_agent = 0;
    while row_first_agent < agent_count {
        let panes_in_row = (agent_count - row_first_agent).min(agents_per_row);
        if panes_in_row > 1 {
            let usable = window_width.saturating_sub(panes_in_row - 1);
            let per = usable / panes_in_row;
            // Spread the remainder one column at a time from the left, so
            // no pane is more than one column wider than another.
            let remainder = usable % panes_in_row;
            for j in 0..(panes_in_row - 1) {
                targets.push((
                    first_agent + row_first_agent + j,
                    per + usize::from(j < remainder),
                ));
            }
        }
        row_first_agent += panes_in_row;
    }
    targets
}

/// Query the live window width (columns) of `session_name`'s window 0.
///
/// Returns `Ok(None)` when the session/window is gone so callers degrade to a
/// no-op rather than failing.
fn query_window_width(
    runner: &dyn CommandRunner,
    session_name: &str,
) -> Result<Option<usize>, PawError> {
    let target = format!("{session_name}:0");
    let output = runner
        .run(
            "tmux",
            &["display-message", "-p", "-t", &target, "#{window_width}"],
        )
        .map_err(|e| PawError::TmuxError(format!("failed to run tmux: {e}")))?;
    if !output.success {
        return Ok(None);
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().parse().ok())
}

/// Rebalance every agent row to equal width on the live window (design D4, G3).
///
/// Queries the live window width, then resizes each row's panes (all but the
/// last, which absorbs the remainder) to an equal column share via
/// `tmux resize-pane -x <cols>`, so a row of agents renders equal-width within
/// a one-column tolerance instead of the 50/25/25 raw `-h` splits produce. A
/// no-op for 0 or 1 agents, or when the window is gone. Setting a pane's `-x`
/// width only moves its boundary with the horizontal neighbour in the same
/// row, so this never disturbs the full-width top row nor the per-row
/// vertical heights.
///
/// Must run AFTER the splits (start/add) or the kill + height re-tile (remove)
/// settle so pane indices are contiguous (panes `first_agent..first_agent+N`).
/// No agent row exceeds `agents_per_row` by construction, bounding the
/// smallest equal-width target to `100 / agents_per_row` percent per pane. Best-effort per resize; one pane's tmux failure does not abort
/// the rest.
pub fn rebalance_agent_rows(
    session_name: &str,
    first_agent: usize,
    agent_count: usize,
    agents_per_row: usize,
) -> Result<(), PawError> {
    rebalance_agent_rows_with(
        &RealCommandRunner,
        session_name,
        first_agent,
        agent_count,
        agents_per_row,
    )
}

/// [`rebalance_agent_rows`] against an injected runner, so the width query and
/// the per-pane `resize-pane` argv are assertable without a live window.
///
/// Each resize inherits git-paw's stdio, as the previous inline
/// `Command::new("tmux")…status()` call did — the status is ignored
/// (best-effort per pane) but a tmux diagnostic still reaches the user's stderr.
pub(crate) fn rebalance_agent_rows_with(
    runner: &dyn CommandRunner,
    session_name: &str,
    first_agent: usize,
    agent_count: usize,
    agents_per_row: usize,
) -> Result<(), PawError> {
    let Some(window_width) = query_window_width(runner, session_name)? else {
        return Ok(());
    };
    for (pane_idx, cols) in agent_row_widths(window_width, first_agent, agent_count, agents_per_row)
    {
        let target = format!("{session_name}:0.{pane_idx}");
        let cols_str = cols.to_string();
        let _ =
            runner.run_inheriting_stdio("tmux", &["resize-pane", "-t", &target, "-x", &cols_str]);
    }
    Ok(())
}
