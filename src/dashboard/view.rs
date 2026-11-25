//! The dashboard's **View**: a pure function of the [`Model`](super::Model)
//! producing the rendered frame.
//!
//! Everything here is deterministic and side-effect free — it formats agent
//! status entries into display rows, derives the footer status line, and draws
//! one ratatui frame. No terminal lifecycle, no polling, no process I/O: those
//! belong to the event loop in the parent module. Keeping the View pure is what
//! lets the render be asserted against a `TestBackend` without a live pty.

use std::time::{Duration, Instant};

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout};
use ratatui::style::{Modifier, Style};
use ratatui::widgets::{Paragraph, Row, Table, Wrap};

use crate::broker::{AgentStatusEntry, WaveStatus};

use super::Model;
use super::broker_log::{self, BrokerLog};

/// Placeholder shown in the agent table's CLI column when an agent's CLI
/// cannot be resolved (neither its `agent.status` payload nor the seeded
/// `agent_clis` map names one). A visible `"?"` reads as "unknown" rather
/// than a blank cell that looks like a rendering bug (W15-15).
const UNKNOWN_CLI: &str = "?";

// The `agent_id` of the supervisor's pinned row, imported from
// `crate::surface`, which owns the single definition of the supervisor's
// broker wire identity. The supervisor is the only publisher whose `phase`
// introspection field is surfaced unconditionally in the agent table (see
// `format_agent_rows`). Comparisons against it here identify a *roster row*,
// not the role of a session surface.
use crate::surface::ROOT_AGENT_ID;

/// The one `phase` value the dashboard honours on a *non-supervisor* row.
///
/// `detect-stuck` (the bundled sweep helper) publishes a synthetic
/// `agent.status` with `phase = "stuck-on-prompt"` *targeting the stalled
/// coding agent's row* so the stall is visible there without scraping panes.
/// This is a supervisor-authored alert about the subject agent, not the coding
/// agent's own introspection, so it is the documented exception to the
/// "phase is supervisor-only" rule in the `supervisor-introspection`
/// capability.
const STUCK_ON_PROMPT_PHASE: &str = "stuck-on-prompt";

/// A formatted row for display in the agent status table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentRow {
    /// The agent identifier (slugified branch name).
    pub agent_id: String,
    /// The CLI name (e.g. `"claude"`).
    pub cli: String,
    /// Status symbol and label (e.g. `"🔵 working"`).
    pub status: String,
    /// Relative time since last message (e.g. `"3m ago"`).
    pub age: String,
}

/// Maps an agent status label to a Unicode symbol.
///
/// | Input | Output |
/// |---|---|
/// | `"working"` | `"🔵"` |
/// | `"done"` | `"🟢"` |
/// | `"verified"` | `"🟢"` |
/// | `"committed"` | `"🟣"` |
/// | `"blocked"` | `"🟡"` |
/// | anything else | `"⚪"` |
pub fn status_symbol(status: &str) -> &'static str {
    match status {
        "working" => "🔵",
        "done" | "verified" => "🟢",
        "committed" => "🟣",
        "blocked" => "🟡",
        _ => "⚪",
    }
}

/// Formats an elapsed duration as a human-readable relative time string.
///
/// - Less than 60 seconds: `"Xs ago"` (e.g. `"30s ago"`)
/// - 1 to 59 minutes: `"Xm ago"` (e.g. `"3m ago"`)
/// - 60 minutes or more: `"Xh Ym ago"` (e.g. `"1h 15m ago"`)
pub fn format_age(elapsed: Duration) -> String {
    let secs = elapsed.as_secs();
    if secs < 60 {
        format!("{secs}s ago")
    } else if secs < 3600 {
        let mins = secs / 60;
        format!("{mins}m ago")
    } else {
        let hours = secs / 3600;
        let mins = (secs % 3600) / 60;
        format!("{hours}h {mins}m ago")
    }
}

/// Converts raw agent status entries into formatted display rows.
///
/// The `phase` introspection field is the supervisor's lifecycle surface
/// (`supervisor-introspection` capability): when present on the supervisor
/// row, the status field renders that phase (with the matching status symbol)
/// instead of the message-type-derived label — labels like `"feedback"` (the
/// wire message type) are misleading, and the real lifecycle phase is `"sweep"`,
/// `"audit"`, `"merge"`, etc.
///
/// `phase` is honoured **only** for the supervisor row. A non-supervisor row
/// ignores its `phase` and renders the message-type-derived status label —
/// coding agents do not emit introspection phases in v0.6.0. The single
/// exception is the supervisor-published [`STUCK_ON_PROMPT_PHASE`] alert, which
/// `detect-stuck` targets at the stalled coding agent's row by design.
///
/// Pure function: performs no I/O, holds no locks, and is deterministic
/// given the same inputs.
pub fn format_agent_rows(agents: &[AgentStatusEntry], now: Instant) -> Vec<AgentRow> {
    agents
        .iter()
        .map(|agent| {
            let elapsed = now.saturating_duration_since(agent.last_seen);
            // Surface `phase` for the supervisor row, plus the one
            // supervisor-authored `stuck-on-prompt` alert that targets a
            // coding agent's row. Every other non-supervisor phase is ignored.
            let honour_phase = agent.agent_id == ROOT_AGENT_ID
                || agent.phase.as_deref() == Some(STUCK_ON_PROMPT_PHASE);
            let label = match agent.phase.as_deref() {
                Some(phase) if honour_phase => phase,
                _ => &agent.status,
            };
            let symbol = status_symbol(label);
            let cli = if agent.cli.trim().is_empty() {
                UNKNOWN_CLI.to_string()
            } else {
                agent.cli.clone()
            };
            AgentRow {
                agent_id: agent.agent_id.clone(),
                cli,
                status: format!("{symbol} {label}"),
                age: format_age(elapsed),
            }
        })
        .collect()
}

/// One entry in the dashboard's agent table, either an agent row or a
/// visual divider rendered between the pinned supervisor row and the
/// coding-agent rows beneath it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentTableRow {
    /// A normal agent row.
    Agent(AgentRow),
    /// A divider separating the pinned supervisor row from coding-agent rows.
    Divider,
}

/// Reorders a slice of `AgentRow` so the supervisor row (if present) is
/// pinned to position 0, followed by a [`AgentTableRow::Divider`], with
/// the remaining coding-agent rows in their incoming (alphabetical) order.
///
/// When no row has `agent_id == "supervisor"`, the output preserves the
/// incoming order and contains no divider.
///
/// Pure function: no I/O, no locks, deterministic.
pub fn arrange_with_supervisor_pinned(rows: Vec<AgentRow>) -> Vec<AgentTableRow> {
    let mut supervisor: Option<AgentRow> = None;
    let mut coding: Vec<AgentRow> = Vec::with_capacity(rows.len());
    for row in rows {
        if row.agent_id == ROOT_AGENT_ID {
            supervisor = Some(row);
        } else {
            coding.push(row);
        }
    }

    let mut out: Vec<AgentTableRow> = Vec::with_capacity(coding.len() + 2);
    if let Some(sup) = supervisor {
        out.push(AgentTableRow::Agent(sup));
        out.push(AgentTableRow::Divider);
    }
    out.extend(coding.into_iter().map(AgentTableRow::Agent));
    out
}

/// Produces a summary status line for the dashboard footer.
///
/// Returns a string like `"5 agents: 2 working, 1 done, 1 blocked, 1 committed"`.
pub fn format_status_line(
    total: usize,
    working: usize,
    done: usize,
    blocked: usize,
    committed: usize,
) -> String {
    format!(
        "{total} agents: {working} working, {done} done, {blocked} blocked, {committed} committed"
    )
}

/// [`format_status_line`] with the broker's stalled-wave indicator appended
/// when the wave has stalled.
///
/// The per-agent counts answer "is anyone alive"; a roster of `working`
/// agents can sit for days without the wave moving, so a stalled wave is
/// named outright — with how long it has been idle — rather than left for
/// the reader to infer. A wave that is not stalled (or absent) renders the
/// summary exactly as before, which is what clears the indicator on the
/// first refresh reporting progress.
#[must_use]
pub fn format_status_line_with_wave(
    total: usize,
    working: usize,
    done: usize,
    blocked: usize,
    committed: usize,
    wave: Option<WaveStatus>,
) -> String {
    let summary = format_status_line(total, working, done, blocked, committed);
    match wave {
        Some(w) if w.stalled => {
            format!(
                "{summary}  \u{b7}  \u{26a0} wave stalled {}",
                w.idle_human()
            )
        }
        _ => summary,
    }
}

// ---------------------------------------------------------------------------
// Draw
// ---------------------------------------------------------------------------

/// Renders one frame of the dashboard TUI from the [`Model`].
///
/// This is the View's entry point for the draw loop: it reads the Model and
/// nothing else, so the frame a given Model produces is fully determined by
/// that Model's fields.
pub fn render(frame: &mut Frame, model: &Model) {
    draw_frame(
        frame,
        &model.rows,
        &model.displayed_status_line(),
        &model.broker_log,
        model.panel_height,
        model.colour,
    );
}

/// Renders one frame of the dashboard TUI to the given `Frame`.
///
/// Public wrapper around the internal `draw_frame` so integration tests can
/// drive a real frame with `ratatui::backend::TestBackend` and assert against
/// the resulting buffer. `panel_height` is the visible Broker log panel's row
/// count (from `[dashboard.broker_log] height_lines`).
pub fn render_dashboard(
    frame: &mut Frame,
    rows: &[AgentRow],
    status_line: &str,
    broker_log: &BrokerLog,
    panel_height: u16,
) {
    draw_frame(frame, rows, status_line, broker_log, panel_height, true);
}

/// Minimum number of rows the agent-status table keeps when the Broker log
/// panel is visible (header plus a few agent rows). Expressed as a `Min`
/// constraint so the table still absorbs the terminal's slack on tall
/// terminals, but on a terminal too short to grant both their full heights
/// ratatui shrinks the panel's `Length` before driving the table below this
/// floor — the enlarged panel cannot starve the table.
pub(crate) const MIN_AGENT_TABLE_HEIGHT: u16 = 6;

/// The agent table's column widths. Their floors, with the spacing between
/// columns, set the dashboard's minimum width.
const AGENT_TABLE_WIDTHS: [Constraint; 4] = [
    Constraint::Min(15),
    Constraint::Length(10),
    Constraint::Length(15),
    // Wide enough to render the full "Last Update" header label (11 chars)
    // and relative-time values like "1h 15m ago" without truncation.
    Constraint::Length(12),
];

/// Columns between two agent-table columns.
const AGENT_TABLE_COLUMN_SPACING: u16 = 1;

/// The smallest `(width, height)` the dashboard renders its layout in,
/// derived from the layout constraints: the agent table's minimum column
/// widths and spacing; the title, the table's minimum height and the status
/// line, plus the Broker log panel's minimum when it is visible.
#[must_use]
pub fn minimum_size(show_panel: bool) -> (u16, u16) {
    let floor = |c: &Constraint| match *c {
        Constraint::Min(n) | Constraint::Length(n) | Constraint::Max(n) => n,
        _ => 0,
    };
    let columns = u16::try_from(AGENT_TABLE_WIDTHS.len()).unwrap_or(u16::MAX);
    let width = AGENT_TABLE_WIDTHS.iter().map(floor).sum::<u16>()
        + AGENT_TABLE_COLUMN_SPACING * columns.saturating_sub(1);
    let fixed_lines = 1 + 1; // title + status line
    let panel = if show_panel {
        broker_log::MIN_PANEL_HEIGHT
    } else {
        0
    };
    (width, fixed_lines + MIN_AGENT_TABLE_HEIGHT + panel)
}

/// The notice shown instead of the layout on a `width`×`height` terminal
/// smaller than `min` in either dimension.
#[must_use]
pub fn too_small_notice(width: u16, height: u16, min: (u16, u16)) -> String {
    format!(
        "terminal too small: {width}\u{d7}{height} (need \u{2265} {}\u{d7}{})",
        min.0, min.1
    )
}

/// Returns the vertical layout constraints for the dashboard frame.
///
/// `show_panel = false` (the v0.5.0 layout after the prompt-inbox removal)
/// produces a three-segment layout: title, agent table, status line. This is
/// the byte-equivalent baseline the Broker log panel must reproduce when
/// hidden. `show_panel = true` appends a fourth segment for the Broker log
/// panel, sized to `panel_height` rows (from `[dashboard.broker_log]
/// height_lines`, default `20` — materially larger than the v0.6.0 fixed
/// `12`).
pub(crate) fn build_layout_constraints(show_panel: bool, panel_height: u16) -> Vec<Constraint> {
    if show_panel {
        vec![
            Constraint::Length(1),                   // title
            Constraint::Min(MIN_AGENT_TABLE_HEIGHT), // agent table
            Constraint::Length(1),                   // status line
            Constraint::Length(panel_height),        // broker log panel
        ]
    } else {
        vec![
            Constraint::Length(1), // title
            Constraint::Min(0),    // agent table
            Constraint::Length(1), // status line
        ]
    }
}

/// Renders one frame of the dashboard TUI. `panel_height` sizes the visible
/// Broker log panel's segment (from `[dashboard.broker_log] height_lines`).
/// `colour` off leaves every style without a colour. A terminal smaller than
/// [`minimum_size`] gets [`too_small_notice`] instead of a clipped layout.
fn draw_frame(
    frame: &mut Frame,
    rows: &[AgentRow],
    status_line: &str,
    broker_log: &BrokerLog,
    panel_height: u16,
    colour: bool,
) {
    let area = frame.area();
    let min = minimum_size(broker_log.visible);
    if area.width < min.0 || area.height < min.1 {
        // Up to three rows, so the notice wraps rather than clips in a
        // narrow pane.
        let middle = Layout::vertical([
            Constraint::Fill(1),
            Constraint::Length(3),
            Constraint::Fill(1),
        ])
        .split(area)[1];
        let notice = Paragraph::new(too_small_notice(area.width, area.height, min))
            .alignment(Alignment::Center)
            .wrap(Wrap { trim: true });
        frame.render_widget(notice, middle);
        return;
    }

    // The prompt-inbox panel was removed in v0.5.0 (supervisor-as-pane-
    // followups D3). The supervisor pane is the human's input surface for
    // replying to `agent.question` events; the dashboard is observation-
    // only. v0.6.0 fills the freed region with the Broker log panel when
    // `broker_log.visible`; when hidden the layout is byte-equivalent to
    // the v0.5.0 three-segment shape.
    let layout_constraints = build_layout_constraints(broker_log.visible, panel_height);

    let chunks = Layout::vertical(layout_constraints).split(area);

    let title =
        Paragraph::new("git-paw dashboard").style(Style::default().add_modifier(Modifier::BOLD));
    frame.render_widget(title, chunks[0]);

    if rows.is_empty() {
        let empty = Paragraph::new("No agents connected yet").alignment(Alignment::Center);
        frame.render_widget(empty, chunks[1]);
    } else {
        let header = Row::new(["Agent", "CLI", "Status", "Last Update"])
            .style(Style::default().add_modifier(Modifier::BOLD));
        // Pin the supervisor row to row 0 and insert a divider beneath it
        // before rendering. The arrangement is computed from the same
        // `rows` slice rather than reaching back into the snapshot —
        // tests can verify the ordering against `arrange_with_supervisor_pinned`
        // independently of ratatui internals.
        let arranged = arrange_with_supervisor_pinned(rows.to_vec());
        let divider_segment = "─".repeat(20);
        let table_rows: Vec<Row> = arranged
            .iter()
            .map(|entry| match entry {
                AgentTableRow::Agent(r) => Row::new(vec![
                    r.agent_id.clone(),
                    r.cli.clone(),
                    r.status.clone(),
                    r.age.clone(),
                ]),
                AgentTableRow::Divider => Row::new(vec![
                    divider_segment.clone(),
                    divider_segment.clone(),
                    divider_segment.clone(),
                    divider_segment.clone(),
                ])
                .style(Style::default().add_modifier(Modifier::DIM)),
            })
            .collect();
        let table = Table::new(table_rows, AGENT_TABLE_WIDTHS)
            .header(header)
            .column_spacing(AGENT_TABLE_COLUMN_SPACING);
        frame.render_widget(table, chunks[1]);
    }

    // When the Broker log panel is hidden, its title bar (which documents the
    // `l` toggle) is gone, so append a one-line restore hint to the always-
    // present status line. The agent-table/segment layout stays byte-identical
    // to v0.5.0 — only the status text gains the suffix.
    let status_text = if broker_log.visible {
        status_line.to_string()
    } else {
        format!("{status_line}  ·  broker log hidden — press l to show")
    };
    let status = Paragraph::new(status_text);
    frame.render_widget(status, chunks[2]);

    // Broker log panel: occupies the v0.5.0-freed inbox region when visible.
    // When hidden there is no fourth chunk, so the layout above is identical
    // to v0.5.0's three-segment shape (spec: "Hidden layout matches v0.5.0").
    if broker_log.visible {
        broker_log::render(frame, chunks[3], broker_log, colour);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crossterm::event::KeyCode;

    /// A hidden Broker log panel for `draw_frame` calls that exercise the
    /// agent-table/observation layout. Hidden so the rendered frame is the
    /// v0.5.0 three-segment shape these assertions expect.
    fn hidden_log() -> BrokerLog {
        BrokerLog::new(500, false)
    }

    /// The production default panel height (`[dashboard.broker_log]
    /// height_lines`), for `draw_frame` calls in tests.
    fn default_panel_height() -> u16 {
        crate::config::BrokerLogConfig::default().height_lines
    }

    // -----------------------------------------------------------------------
    // status_symbol
    // -----------------------------------------------------------------------

    #[test]
    fn status_symbol_maps_each_label_to_its_symbol() {
        // One row per status label -> symbol; the final row is the wildcard
        // (any unrecognised label) case.
        for (label, expected) in [
            ("working", "🔵"),
            ("done", "🟢"),
            ("verified", "🟢"),
            ("committed", "🟣"),
            ("blocked", "🟡"),
            ("idle", "⚪"),
            ("something-unexpected", "⚪"),
        ] {
            assert_eq!(status_symbol(label), expected, "label: {label}");
        }
    }

    // -----------------------------------------------------------------------
    // format_age
    // -----------------------------------------------------------------------

    #[test]
    fn format_age_formats_each_duration_bucket() {
        // One row per elapsed-duration bucket: sub-minute (seconds), minutes,
        // and the hours+minutes composite (including the exact-hour edge).
        for (elapsed, expected) in [
            (Duration::from_secs(0), "0s ago"),
            (Duration::from_secs(30), "30s ago"),
            (Duration::from_mins(3), "3m ago"),
            (Duration::from_hours(1), "1h 0m ago"),
            (Duration::from_mins(75), "1h 15m ago"),
        ] {
            assert_eq!(format_age(elapsed), expected, "elapsed: {elapsed:?}");
        }
    }

    // -----------------------------------------------------------------------
    // format_agent_rows
    // -----------------------------------------------------------------------

    #[test]
    fn format_agent_rows_three_agents() {
        let now = Instant::now();
        let agents = vec![
            AgentStatusEntry {
                agent_id: "feat-a".to_string(),
                cli: "claude".to_string(),
                status: "working".to_string(),
                last_seen: now.checked_sub(Duration::from_secs(10)).unwrap(),
                last_seen_seconds: 10,
                phase: None,
                modified_files: Vec::new(),
                ..crate::broker::test_support::agent_status_entry()
            },
            AgentStatusEntry {
                agent_id: "feat-b".to_string(),
                cli: "cursor".to_string(),
                status: "done".to_string(),
                last_seen: now.checked_sub(Duration::from_mins(1)).unwrap(),
                last_seen_seconds: 60,
                phase: None,
                modified_files: Vec::new(),
                ..crate::broker::test_support::agent_status_entry()
            },
            AgentStatusEntry {
                agent_id: "feat-c".to_string(),
                cli: "claude".to_string(),
                status: "blocked".to_string(),
                last_seen: now.checked_sub(Duration::from_mins(5)).unwrap(),
                last_seen_seconds: 300,
                phase: None,
                modified_files: Vec::new(),
                ..crate::broker::test_support::agent_status_entry()
            },
        ];
        let rows = format_agent_rows(&agents, now);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].agent_id, "feat-a");
        assert_eq!(rows[1].agent_id, "feat-b");
        assert_eq!(rows[2].agent_id, "feat-c");
    }

    #[test]
    fn format_agent_rows_single_done_three_minutes() {
        let now = Instant::now();
        let agents = vec![AgentStatusEntry {
            agent_id: "feat-errors".to_string(),
            cli: "claude".to_string(),
            status: "done".to_string(),
            last_seen: now.checked_sub(Duration::from_mins(3)).unwrap(),
            last_seen_seconds: 180,
            phase: None,
            modified_files: Vec::new(),
            ..crate::broker::test_support::agent_status_entry()
        }];
        let rows = format_agent_rows(&agents, now);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].agent_id, "feat-errors");
        assert_eq!(rows[0].age, "3m ago");
        assert!(rows[0].status.contains("done"));
    }

    #[test]
    fn format_agent_rows_with_committed_status() {
        let now = Instant::now();
        let agents = vec![
            AgentStatusEntry {
                agent_id: "feat-committed".to_string(),
                cli: "claude".to_string(),
                status: "committed".to_string(),
                last_seen: now.checked_sub(Duration::from_mins(1)).unwrap(),
                last_seen_seconds: 60,
                phase: None,
                modified_files: Vec::new(),
                ..crate::broker::test_support::agent_status_entry()
            },
            AgentStatusEntry {
                agent_id: "feat-working".to_string(),
                cli: "cursor".to_string(),
                status: "working".to_string(),
                last_seen: now.checked_sub(Duration::from_secs(30)).unwrap(),
                last_seen_seconds: 30,
                phase: None,
                modified_files: Vec::new(),
                ..crate::broker::test_support::agent_status_entry()
            },
        ];
        let rows = format_agent_rows(&agents, now);
        assert_eq!(rows.len(), 2);

        // Find the committed agent and verify it has the correct symbol
        let committed_row = rows
            .iter()
            .find(|r| r.agent_id == "feat-committed")
            .unwrap();
        assert!(committed_row.status.contains("🟣"));
        assert!(committed_row.status.contains("committed"));

        // Find the working agent and verify it has the correct symbol
        let working_row = rows.iter().find(|r| r.agent_id == "feat-working").unwrap();
        assert!(working_row.status.contains("🔵"));
        assert!(working_row.status.contains("working"));
    }

    #[test]
    fn format_agent_rows_empty_input() {
        let rows = format_agent_rows(&[], Instant::now());
        assert!(rows.is_empty());
    }

    #[test]
    fn agent_row_exposes_only_four_fields_no_summary() {
        // Scenario: AgentRow exposes no summary field. The agent-status table
        // no longer renders a Summary column, so the row struct carries exactly
        // `agent_id`, `cli`, `status`, `age` and nothing else. This construction
        // names every field exhaustively — if a `summary` (or any other) field
        // were reintroduced, this would fail to compile.
        let now = Instant::now();
        let agents = vec![AgentStatusEntry {
            agent_id: "feat-errors".to_string(),
            cli: "claude".to_string(),
            status: "done".to_string(),
            last_seen: now.checked_sub(Duration::from_mins(3)).unwrap(),
            last_seen_seconds: 180,
            phase: None,
            modified_files: Vec::new(),
            ..crate::broker::test_support::agent_status_entry()
        }];
        let rows = format_agent_rows(&agents, now);
        assert_eq!(rows.len(), 1);
        let AgentRow {
            agent_id,
            cli,
            status,
            age,
        } = &rows[0];
        assert_eq!(agent_id, "feat-errors");
        assert_eq!(cli, "claude");
        assert!(status.contains("done"));
        assert_eq!(age, "3m ago");
    }

    // -----------------------------------------------------------------------
    // CLI column population (W15-15)
    // -----------------------------------------------------------------------

    #[test]
    fn format_agent_rows_populates_cli_for_every_agent() {
        // W15-15: the CLI column was blank for coding agents (only the
        // supervisor row carried a CLI). Every row must render its CLI.
        let now = Instant::now();
        let agents = vec![
            AgentStatusEntry {
                agent_id: "orchestrator".to_string(),
                cli: "claude-oss".to_string(),
                status: "working".to_string(),
                last_seen: now,
                last_seen_seconds: 0,
                phase: Some("watching".to_string()),
                modified_files: Vec::new(),
                ..crate::broker::test_support::agent_status_entry()
            },
            AgentStatusEntry {
                agent_id: "feat-a".to_string(),
                cli: "claude-oss".to_string(),
                status: "working".to_string(),
                last_seen: now,
                last_seen_seconds: 0,
                phase: None,
                modified_files: Vec::new(),
                ..crate::broker::test_support::agent_status_entry()
            },
            AgentStatusEntry {
                agent_id: "feat-b".to_string(),
                cli: "claude-oss".to_string(),
                status: "working".to_string(),
                last_seen: now,
                last_seen_seconds: 0,
                phase: None,
                modified_files: Vec::new(),
                ..crate::broker::test_support::agent_status_entry()
            },
        ];
        let rows = format_agent_rows(&agents, now);
        assert_eq!(rows.len(), 3);
        for row in &rows {
            assert_eq!(
                row.cli, "claude-oss",
                "every agent row must render its CLI, not just the supervisor: {row:?}",
            );
        }
    }

    #[test]
    fn format_agent_rows_shows_placeholder_for_unresolved_cli() {
        // W15-15: an unresolved CLI shows the documented "?" placeholder
        // rather than a blank cell that reads as a rendering bug.
        let now = Instant::now();
        let agents = vec![AgentStatusEntry {
            agent_id: "feat-mystery".to_string(),
            cli: String::new(),
            status: "working".to_string(),
            last_seen: now,
            last_seen_seconds: 0,
            phase: None,
            modified_files: Vec::new(),
            ..crate::broker::test_support::agent_status_entry()
        }];
        let rows = format_agent_rows(&agents, now);
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].cli, UNKNOWN_CLI,
            "blank CLI must render the documented placeholder, not an empty string",
        );
        assert!(!rows[0].cli.is_empty());
    }

    // -----------------------------------------------------------------------
    // Bug 8: dashboard accepts committed -> working re-entry
    // -----------------------------------------------------------------------

    #[test]
    fn dashboard_row_transitions_committed_to_working_within_ttl() {
        use crate::broker::BrokerState;
        use crate::broker::delivery::{agent_status_snapshot, publish_message};
        use crate::broker::messages::{ArtifactPayload, BrokerMessage, StatusPayload};
        use std::sync::Arc;

        let state = Arc::new(BrokerState::new(None)); // default TTL 60s
        publish_message(
            &state,
            &BrokerMessage::Artifact {
                agent_id: "feat-x".to_string(),
                payload: ArtifactPayload {
                    status: "committed".to_string(),
                    exports: vec![],
                    modified_files: vec![],
                    sha: None,
                },
            },
        );
        // Render shows committed.
        let snap = agent_status_snapshot(&state);
        let rows = format_agent_rows(&snap, Instant::now());
        let row = rows.iter().find(|r| r.agent_id == "feat-x").unwrap();
        assert!(row.status.contains("committed"), "should start committed");

        // Agent keeps working within the TTL window.
        publish_message(
            &state,
            &BrokerMessage::Status {
                agent_id: "feat-x".to_string(),
                payload: StatusPayload {
                    status: "working".to_string(),
                    modified_files: vec!["src/lib.rs".to_string()],
                    message: None,
                    ..Default::default()
                },
            },
        );
        let snap = agent_status_snapshot(&state);
        let rows = format_agent_rows(&snap, Instant::now());
        let row = rows.iter().find(|r| r.agent_id == "feat-x").unwrap();
        assert!(
            row.status.contains("working") && row.status.contains("🔵"),
            "dashboard row must transition committed -> working, got {:?}",
            row.status
        );
    }

    #[test]
    fn dashboard_row_stays_committed_when_ttl_zero() {
        // v0.5.0 byte-equivalence: with TTL=0 the row stays committed.
        use crate::broker::BrokerState;
        use crate::broker::delivery::{agent_status_snapshot, publish_message};
        use crate::broker::messages::{ArtifactPayload, BrokerMessage, StatusPayload};
        use std::sync::Arc;

        let state = Arc::new(BrokerState::new(None));
        state.set_republish_working_ttl(Duration::ZERO);
        publish_message(
            &state,
            &BrokerMessage::Artifact {
                agent_id: "feat-y".to_string(),
                payload: ArtifactPayload {
                    status: "committed".to_string(),
                    exports: vec![],
                    modified_files: vec![],
                    sha: None,
                },
            },
        );
        publish_message(
            &state,
            &BrokerMessage::Status {
                agent_id: "feat-y".to_string(),
                payload: StatusPayload {
                    status: "working".to_string(),
                    modified_files: vec!["src/lib.rs".to_string()],
                    message: None,
                    ..Default::default()
                },
            },
        );
        let snap = agent_status_snapshot(&state);
        let rows = format_agent_rows(&snap, Instant::now());
        let row = rows.iter().find(|r| r.agent_id == "feat-y").unwrap();
        assert!(
            row.status.contains("committed"),
            "with TTL=0 the dashboard row must stay committed, got {:?}",
            row.status
        );
    }

    // -----------------------------------------------------------------------
    // Phase-aware status rendering (tasks 5.4, 5.5)
    // -----------------------------------------------------------------------

    #[test]
    fn format_agent_rows_prefers_phase_over_status_for_supervisor() {
        let now = Instant::now();
        let agents = vec![AgentStatusEntry {
            agent_id: "orchestrator".to_string(),
            cli: "claude".to_string(),
            status: "feedback".to_string(),
            last_seen: now,
            last_seen_seconds: 0,
            phase: Some("merging".to_string()),
            modified_files: Vec::new(),
            ..crate::broker::test_support::agent_status_entry()
        }];
        let rows = format_agent_rows(&agents, now);
        assert_eq!(rows.len(), 1);
        assert!(
            rows[0].status.contains("merging"),
            "expected phase 'merging' in status field; got {:?}",
            rows[0].status,
        );
        assert!(
            !rows[0].status.contains("feedback"),
            "phase must replace status label, not append; got {:?}",
            rows[0].status,
        );
    }

    #[test]
    fn format_agent_rows_falls_back_to_status_when_phase_is_none() {
        let now = Instant::now();
        let agents = vec![AgentStatusEntry {
            agent_id: "feat-broker".to_string(),
            cli: "claude".to_string(),
            status: "working".to_string(),
            last_seen: now,
            last_seen_seconds: 0,
            phase: None,
            modified_files: Vec::new(),
            ..crate::broker::test_support::agent_status_entry()
        }];
        let rows = format_agent_rows(&agents, now);
        assert!(
            rows[0].status.contains("working"),
            "expected 'working' in status field; got {:?}",
            rows[0].status,
        );
    }

    // -----------------------------------------------------------------------
    // supervisor-introspection: phase honoured for supervisor row only
    // (tasks 3.1 - 3.4)
    // -----------------------------------------------------------------------

    /// Builds an entry with an explicit phase for the introspection tests.
    fn entry_with_phase(agent_id: &str, status: &str, phase: Option<&str>) -> AgentStatusEntry {
        AgentStatusEntry {
            agent_id: agent_id.to_string(),
            cli: "claude".to_string(),
            status: status.to_string(),
            last_seen: Instant::now(),
            last_seen_seconds: 0,
            phase: phase.map(str::to_string),
            modified_files: Vec::new(),
            ..crate::broker::test_support::agent_status_entry()
        }
    }

    #[test]
    fn format_agent_rows_supervisor_shows_introspection_phase() {
        // Scenario: supervisor row shows phase when present.
        let now = Instant::now();
        let agents = vec![entry_with_phase("orchestrator", "working", Some("audit"))];
        let rows = format_agent_rows(&agents, now);
        assert!(
            rows[0].status.contains("audit"),
            "supervisor row must surface the introspection phase; got {:?}",
            rows[0].status,
        );
    }

    #[test]
    fn format_agent_rows_supervisor_falls_back_when_phase_absent() {
        // Scenario: supervisor row falls back to the status label when phase
        // absent (v0.5.0 layout preserved).
        let now = Instant::now();
        let agents = vec![entry_with_phase("orchestrator", "working", None)];
        let rows = format_agent_rows(&agents, now);
        assert!(
            rows[0].status.contains("working"),
            "without a phase the supervisor row renders the status label; got {:?}",
            rows[0].status,
        );
    }

    #[test]
    fn format_agent_rows_non_supervisor_ignores_phase() {
        // Scenario: non-supervisor agent rows unchanged — a coding agent that
        // set a phase still renders as v0.5.0 (phase ignored).
        let now = Instant::now();
        let agents = vec![entry_with_phase("feat-auth", "working", Some("audit"))];
        let rows = format_agent_rows(&agents, now);
        assert!(
            rows[0].status.contains("working"),
            "a coding agent's phase must be ignored; got {:?}",
            rows[0].status,
        );
        assert!(
            !rows[0].status.contains("audit"),
            "the introspection phase must not leak onto a coding-agent row; got {:?}",
            rows[0].status,
        );
    }

    #[test]
    fn format_agent_rows_non_supervisor_still_shows_stuck_on_prompt() {
        // The one documented exception: the supervisor-published
        // `stuck-on-prompt` alert targets the coding agent's row by design and
        // must remain visible there.
        let now = Instant::now();
        let agents = vec![entry_with_phase(
            "feat-auth",
            "working",
            Some(STUCK_ON_PROMPT_PHASE),
        )];
        let rows = format_agent_rows(&agents, now);
        assert!(
            rows[0].status.contains(STUCK_ON_PROMPT_PHASE),
            "the supervisor-authored stuck-on-prompt alert must surface on the \
             coding-agent row; got {:?}",
            rows[0].status,
        );
    }

    #[test]
    fn format_agent_rows_supervisor_phase_snapshot_layout() {
        // Snapshot: supervisor row with `phase` present renders the exact
        // `{symbol} {phase}` status field; without `phase` it matches the
        // v0.5.0 `{symbol} {status}` layout.
        let now = Instant::now();
        let with_phase = format_agent_rows(
            &[entry_with_phase("orchestrator", "feedback", Some("merge"))],
            now,
        );
        assert_eq!(with_phase[0].status, "⚪ merge");

        let without_phase =
            format_agent_rows(&[entry_with_phase("orchestrator", "working", None)], now);
        assert_eq!(without_phase[0].status, "🔵 working");
    }

    // -----------------------------------------------------------------------
    // arrange_with_supervisor_pinned (tasks 4.4 - 4.6)
    // -----------------------------------------------------------------------

    fn agent_row(id: &str) -> AgentRow {
        AgentRow {
            agent_id: id.to_string(),
            cli: "claude".to_string(),
            status: "🔵 working".to_string(),
            age: "0s ago".to_string(),
        }
    }

    #[test]
    fn arrange_with_supervisor_pinned_yields_supervisor_then_divider_then_coding() {
        let rows = vec![
            agent_row("feat-broker"),
            agent_row("feat-dashboard"),
            agent_row("orchestrator"),
        ];
        let arranged = arrange_with_supervisor_pinned(rows);
        assert_eq!(arranged.len(), 4, "supervisor + divider + 2 coding agents");
        assert!(
            matches!(&arranged[0], AgentTableRow::Agent(r) if r.agent_id == "orchestrator"),
            "supervisor must be at row 0; got {:?}",
            arranged[0]
        );
        assert_eq!(
            arranged[1],
            AgentTableRow::Divider,
            "divider must immediately follow supervisor"
        );
        assert!(matches!(&arranged[2], AgentTableRow::Agent(r) if r.agent_id == "feat-broker"),);
        assert!(matches!(&arranged[3], AgentTableRow::Agent(r) if r.agent_id == "feat-dashboard"),);
    }

    #[test]
    fn arrange_with_supervisor_pinned_emits_no_divider_when_supervisor_absent() {
        let rows = vec![agent_row("feat-broker"), agent_row("feat-dashboard")];
        let arranged = arrange_with_supervisor_pinned(rows);
        assert_eq!(arranged.len(), 2);
        for row in &arranged {
            assert!(
                !matches!(row, AgentTableRow::Divider),
                "no divider when supervisor is absent; got {row:?}"
            );
        }
        assert!(matches!(&arranged[0], AgentTableRow::Agent(r) if r.agent_id == "feat-broker"));
        assert!(matches!(&arranged[1], AgentTableRow::Agent(r) if r.agent_id == "feat-dashboard"));
    }

    #[test]
    fn arrange_with_supervisor_pinned_empty_input_yields_empty_output() {
        let arranged = arrange_with_supervisor_pinned(Vec::new());
        assert!(arranged.is_empty());
    }

    #[test]
    fn supervisor_row_appears_above_coding_rows_in_rendered_frame() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        // Construct three formatted rows with snapshot already in
        // alphabetical order (this matches what agent_status_snapshot
        // emits before pinning). The pinning happens inside draw_frame.
        let rows = vec![
            agent_row("feat-broker"),
            agent_row("feat-dashboard"),
            agent_row("orchestrator"),
        ];

        let backend = TestBackend::new(140, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|f| {
                draw_frame(
                    f,
                    &rows,
                    "3 agents",
                    &hidden_log(),
                    default_panel_height(),
                    true,
                );
            })
            .unwrap();

        // Flatten the buffer to a single string so we can check row order
        // by substring positions across the rendered output.
        let buffer = terminal.backend().buffer().clone();
        let mut rendered = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                rendered.push_str(buffer[(x, y)].symbol());
            }
            rendered.push('\n');
        }

        let pos_supervisor = rendered
            .find("orchestrator")
            .expect("supervisor row should be in rendered frame");
        let pos_broker = rendered
            .find("feat-broker")
            .expect("feat-broker row should be in rendered frame");
        let pos_dashboard = rendered
            .find("feat-dashboard")
            .expect("feat-dashboard row should be in rendered frame");
        assert!(
            pos_supervisor < pos_broker && pos_supervisor < pos_dashboard,
            "supervisor row must render above coding-agent rows; supervisor@{pos_supervisor}, broker@{pos_broker}, dashboard@{pos_dashboard}",
        );

        // A divider row containing horizontal-line characters appears
        // between the supervisor row and the first coding-agent row.
        let pos_divider = rendered[pos_supervisor..]
            .find('─')
            .map(|p| pos_supervisor + p)
            .expect("divider row should contain horizontal-line characters");
        assert!(
            pos_divider > pos_supervisor && pos_divider < pos_broker,
            "divider must render between supervisor and first coding row; divider@{pos_divider}, supervisor@{pos_supervisor}, broker@{pos_broker}",
        );
    }

    #[test]
    fn header_row_has_four_columns_and_no_summary() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        // Scenario: Table has a header row. With at least one agent rendered,
        // the header must label exactly Agent, CLI, Status, Last Update and
        // must NOT contain a Summary column (the dead column was removed).
        let rows = vec![agent_row("feat-broker")];

        let backend = TestBackend::new(140, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|f| {
                draw_frame(
                    f,
                    &rows,
                    "1 agent",
                    &hidden_log(),
                    default_panel_height(),
                    true,
                );
            })
            .unwrap();

        let buffer = terminal.backend().buffer().clone();
        let mut rendered = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                rendered.push_str(buffer[(x, y)].symbol());
            }
            rendered.push('\n');
        }

        for label in ["Agent", "CLI", "Status", "Last Update"] {
            assert!(
                rendered.contains(label),
                "header must contain the {label:?} column label; got:\n{rendered}",
            );
        }
        assert!(
            !rendered.contains("Summary"),
            "header must NOT contain a 'Summary' column label; got:\n{rendered}",
        );
    }

    // -----------------------------------------------------------------------
    // format_status_line
    // -----------------------------------------------------------------------

    #[test]
    fn format_status_line_formats_each_count_mix() {
        // One row per count mix: mixed, all-done, zero-agents, and with a
        // non-zero committed tally.
        for (total, working, done, blocked, committed, expected) in [
            (
                4,
                2,
                1,
                1,
                0,
                "4 agents: 2 working, 1 done, 1 blocked, 0 committed",
            ),
            (
                3,
                0,
                3,
                0,
                0,
                "3 agents: 0 working, 3 done, 0 blocked, 0 committed",
            ),
            (
                0,
                0,
                0,
                0,
                0,
                "0 agents: 0 working, 0 done, 0 blocked, 0 committed",
            ),
            (
                5,
                2,
                1,
                1,
                1,
                "5 agents: 2 working, 1 done, 1 blocked, 1 committed",
            ),
        ] {
            assert_eq!(
                format_status_line(total, working, done, blocked, committed),
                expected,
                "input: total={total} working={working} done={done} blocked={blocked} committed={committed}"
            );
        }
    }

    // -----------------------------------------------------------------------
    // Prompt-inbox removal (tasks 6.8, 6.9)
    // -----------------------------------------------------------------------

    #[test]
    fn rendered_frame_contains_no_questions_or_reply_input() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let backend = TestBackend::new(140, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|f| {
                draw_frame(
                    f,
                    &[],
                    "0 agents",
                    &hidden_log(),
                    default_panel_height(),
                    true,
                );
            })
            .unwrap();

        let buffer = terminal.backend().buffer().clone();
        let mut rendered = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                rendered.push_str(buffer[(x, y)].symbol());
            }
            rendered.push('\n');
        }

        assert!(
            !rendered.contains("Questions ("),
            "dashboard MUST NOT render a 'Questions (' prompt-inbox header; got:\n{rendered}",
        );
        assert!(
            !rendered.contains("Reply to"),
            "dashboard MUST NOT render a 'Reply to' input prompt; got:\n{rendered}",
        );
    }

    #[test]
    fn layout_collapses_without_message_log() {
        // With show_message_log = false the layout is three segments
        // (title, agent table, status line). The pre-inbox-removal shape
        // had 5 or 6 segments — a regression to that would imply the
        // prompt-inbox panel is back.
        let constraints = build_layout_constraints(false, default_panel_height());
        assert_eq!(
            constraints.len(),
            3,
            "layout without message log must be exactly 3 segments (title, table, status), got {} constraints",
            constraints.len(),
        );

        // With show_message_log = true the layout adds the messages
        // panel as a 4th segment. Asserting both shapes catches the case
        // where the helper accidentally drops the messages panel or
        // grows a spurious 5th segment.
        let with_log = build_layout_constraints(true, default_panel_height());
        assert_eq!(
            with_log.len(),
            4,
            "layout with message log must be exactly 4 segments, got {} constraints",
            with_log.len(),
        );

        // The panel segment is the new configurable height, no longer the
        // v0.6.0 fixed `Length(12)`.
        assert_eq!(
            with_log[3],
            Constraint::Length(default_panel_height()),
            "the broker-log panel segment must be the configured height, not the old fixed 12",
        );
    }

    #[test]
    fn visible_panel_default_height_exceeds_twelve() {
        // Task 3.1 / spec "Visible panel gets more than twelve rows by
        // default": with the default height the panel segment is a fixed
        // `Length` strictly greater than the v0.6.0 fixed 12. We assert the
        // computed constraint, not pixels (the TUI draw loop is
        // coverage-exempt).
        let constraints = build_layout_constraints(true, default_panel_height());
        let panel = constraints[3];
        match panel {
            Constraint::Length(n) => assert!(
                n > 12,
                "default panel height must be strictly greater than 12, got {n}",
            ),
            other => panic!("panel segment must be a Length constraint, got {other:?}"),
        }
    }

    #[test]
    fn configured_height_sets_panel_segment_length() {
        // Task 3.2 / spec "Configured height_lines sets the panel height":
        // an explicit height is reflected exactly in the panel segment.
        let constraints = build_layout_constraints(true, 24);
        assert_eq!(
            constraints[3],
            Constraint::Length(24),
            "configured height_lines must size the panel segment exactly",
        );
    }

    #[test]
    fn agent_table_keeps_positive_minimum() {
        // Task 3.3 / spec "Agent table keeps a positive minimum height": the
        // table segment is a `Min` with a positive lower bound, so the
        // enlarged panel cannot starve it (ratatui honours `Min` before the
        // panel's `Length`).
        let constraints = build_layout_constraints(true, default_panel_height());
        match constraints[1] {
            Constraint::Min(m) => assert!(
                m > 0,
                "agent-table segment must keep a positive minimum height, got Min({m})",
            ),
            other => panic!("agent-table segment must be a Min constraint, got {other:?}"),
        }
    }

    // -----------------------------------------------------------------------
    // Broker log layout integration (tasks 5.1-5.3)
    // -----------------------------------------------------------------------

    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Buffer;

    fn draw_to_buffer(rows: &[AgentRow], status: &str, log: &broker_log::BrokerLog) -> Buffer {
        let backend = TestBackend::new(120, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|f| draw_frame(f, rows, status, log, default_panel_height(), true))
            .unwrap();
        terminal.backend().buffer().clone()
    }

    fn sample_log_entry(seq: u64) -> broker_log::LogEntry {
        (
            seq,
            std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(seq),
            crate::broker::messages::BrokerMessage::Status {
                agent_id: "feat-auth".to_string(),
                payload: crate::broker::messages::StatusPayload {
                    status: "working".to_string(),
                    modified_files: vec![],
                    message: Some("rebasing onto main".to_string()),
                    ..Default::default()
                },
            },
        )
    }

    fn log_entry_with_message(seq: u64, msg: &str) -> broker_log::LogEntry {
        (
            seq,
            std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(seq),
            crate::broker::messages::BrokerMessage::Status {
                agent_id: "feat-auth".to_string(),
                payload: crate::broker::messages::StatusPayload {
                    status: "working".to_string(),
                    modified_files: vec![],
                    message: Some(msg.to_string()),
                    ..Default::default()
                },
            },
        )
    }

    fn buffer_text(buffer: &Buffer) -> String {
        let mut rendered = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                rendered.push_str(buffer[(x, y)].symbol());
            }
            rendered.push('\n');
        }
        rendered
    }

    #[test]
    fn scrolling_reaches_messages_beyond_the_first_screen() {
        // Bug: a plain List with no offset only ever showed the first
        // screenful. With stateful-list scrolling, moving the selection to the
        // bottom must scroll the viewport so the oldest message becomes visible.
        let rows = vec![agent_row("feat-auth")];
        let mut log = BrokerLog::new(500, true);
        // 40 distinct messages; push_front means msg-00 ends up at the bottom.
        for i in 0..40 {
            log.push(log_entry_with_message(i, &format!("scroll-msg-{i:02}")));
        }
        // At offset 0 the oldest (scroll-msg-00) is off-screen.
        let at_top = buffer_text(&draw_to_buffer(&rows, "1 agents", &log));
        assert!(
            !at_top.contains("scroll-msg-00"),
            "precondition: the oldest message should be off-screen before scrolling; got:\n{at_top}"
        );
        // Move the selection to the bottom row.
        for _ in 0..39 {
            log.select_down();
        }
        let scrolled = buffer_text(&draw_to_buffer(&rows, "1 agents", &log));
        assert!(
            scrolled.contains("scroll-msg-00"),
            "scrolling to the bottom must reveal the oldest message; got:\n{scrolled}"
        );
    }

    #[test]
    fn hidden_panel_status_line_shows_restore_hint() {
        let rows = vec![agent_row("feat-auth")];
        let log = BrokerLog::new(500, false); // hidden
        let rendered = buffer_text(&draw_to_buffer(&rows, "1 agents", &log));
        assert!(
            rendered.contains("press l to show"),
            "hidden panel must hint the `l` toggle in the status line; got:\n{rendered}"
        );
        assert!(
            !rendered.contains("Broker log ("),
            "hidden panel must not render the panel title region; got:\n{rendered}"
        );
    }

    #[test]
    fn hidden_panel_layout_is_byte_equivalent_regardless_of_buffer_contents() {
        // Task 5.3: with the panel hidden, the rendered frame must match the
        // v0.5.0 post-inbox-removal layout — i.e. the Broker log must have
        // zero effect on the rendered bytes. We prove this by rendering a
        // hidden panel with an empty buffer and a hidden panel holding many
        // messages: the buffers must be byte-identical.
        let rows = vec![agent_row("feat-auth"), agent_row("feat-db")];

        let empty = BrokerLog::new(500, false);
        let mut full = BrokerLog::new(500, false);
        for i in 1..=50 {
            full.push(sample_log_entry(i));
        }

        let buf_empty = draw_to_buffer(&rows, "2 agents", &empty);
        let buf_full = draw_to_buffer(&rows, "2 agents", &full);
        assert_eq!(
            buf_empty, buf_full,
            "a hidden Broker log must not alter the rendered frame regardless of buffered messages",
        );
    }

    #[test]
    fn visible_panel_renders_broker_log_region() {
        // Tasks 5.1/5.2: when visible the panel occupies the fourth segment
        // and renders its titled region with the buffered row.
        let rows = vec![agent_row("feat-auth")];
        let mut log = BrokerLog::new(500, true);
        log.push(sample_log_entry(1));

        let buffer = draw_to_buffer(&rows, "1 agents", &log);
        let mut rendered = String::new();
        for y in 0..buffer.area.height {
            for x in 0..buffer.area.width {
                rendered.push_str(buffer[(x, y)].symbol());
            }
            rendered.push('\n');
        }
        assert!(
            rendered.contains("Broker log"),
            "visible panel must render its titled region; got:\n{rendered}",
        );
        assert!(
            rendered.contains("rebasing onto main"),
            "visible panel must render the buffered message summary; got:\n{rendered}",
        );
    }

    #[test]
    fn toggling_visibility_returns_to_hidden_layout() {
        // Toggling the panel off via the `l` key must restore the exact
        // hidden-layout bytes (round-trip safety for the toggle hotkey).
        let rows = vec![agent_row("feat-auth")];
        let mut log = BrokerLog::new(500, false);
        log.push(sample_log_entry(1));
        let hidden_before = draw_to_buffer(&rows, "1 agents", &log);

        broker_log::handle_key(&mut log, KeyCode::Char('l')); // show
        assert!(log.visible);
        broker_log::handle_key(&mut log, KeyCode::Char('l')); // hide again
        assert!(!log.visible);
        let hidden_after = draw_to_buffer(&rows, "1 agents", &log);

        assert_eq!(
            hidden_before, hidden_after,
            "hiding the panel again must reproduce the hidden layout exactly",
        );
    }

    // -----------------------------------------------------------------------
    // The View renders purely from the Model
    // -----------------------------------------------------------------------

    #[test]
    fn render_from_model_matches_the_equivalent_direct_render() {
        // Scenario: "The View renders purely from the Model". Rendering a
        // `Model` must produce the same frame as calling the pre-refactor
        // `render_dashboard` with that Model's fields spread out — the Model
        // carries the render inputs and nothing more.
        let mut model = Model::new(500, true, default_panel_height());
        model.rows = vec![agent_row("orchestrator"), agent_row("feat-auth")];
        model.status_line = "2 agents: 2 working, 0 done, 0 blocked, 0 committed".to_string();
        model.broker_log.push(sample_log_entry(1));

        let mut from_model = Terminal::new(TestBackend::new(120, 30)).unwrap();
        from_model.draw(|f| render(f, &model)).unwrap();

        let mut direct = Terminal::new(TestBackend::new(120, 30)).unwrap();
        direct
            .draw(|f| {
                render_dashboard(
                    f,
                    &model.rows,
                    &model.status_line,
                    &model.broker_log,
                    model.panel_height,
                );
            })
            .unwrap();

        assert_eq!(
            from_model.backend().buffer(),
            direct.backend().buffer(),
            "rendering the Model must reproduce the pre-refactor frame exactly",
        );
    }

    #[test]
    fn render_is_deterministic_for_a_given_model() {
        // The View reads only the Model: rendering the same Model twice must
        // produce byte-identical frames (no hidden clock, no I/O, no state
        // mutation between draws).
        let mut model = Model::new(500, false, default_panel_height());
        model.rows = vec![agent_row("feat-auth")];
        model.status_line = "1 agents: 1 working, 0 done, 0 blocked, 0 committed".to_string();

        let mut first = Terminal::new(TestBackend::new(120, 30)).unwrap();
        first.draw(|f| render(f, &model)).unwrap();
        let mut second = Terminal::new(TestBackend::new(120, 30)).unwrap();
        second.draw(|f| render(f, &model)).unwrap();

        assert_eq!(
            first.backend().buffer(),
            second.backend().buffer(),
            "the View must be a pure function of the Model",
        );
    }

    // -----------------------------------------------------------------------
    // Colourless rendering, minimum size and the chip row
    // -----------------------------------------------------------------------

    /// A Model with the panel visible, two agents and three log rows.
    fn populated_model(colour: bool) -> Model {
        let mut model = Model::new(500, true, default_panel_height());
        model.colour = colour;
        model.rows = vec![agent_row("orchestrator"), agent_row("feat-auth")];
        model.status_line = "2 agents: 2 working, 0 done, 0 blocked, 0 committed".to_string();
        for seq in 1..=3 {
            model
                .broker_log
                .push(log_entry_with_message(seq, &format!("message {seq}")));
        }
        model
    }

    fn render_model(model: &Model, width: u16, height: u16) -> Buffer {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| render(f, model)).unwrap();
        terminal.backend().buffer().clone()
    }

    /// The `(x, y)` of the first cell of `needle` in `buffer`.
    fn find(buffer: &Buffer, needle: &str) -> Option<(u16, u16)> {
        let text = buffer_text(buffer);
        text.lines().enumerate().find_map(|(y, line)| {
            let byte = line.find(needle)?;
            let x = line[..byte].chars().count();
            Some((u16::try_from(x).ok()?, u16::try_from(y).ok()?))
        })
    }

    fn assert_no_colour(buffer: &Buffer) {
        use ratatui::style::Color;
        for cell in buffer.content() {
            assert_eq!(
                (cell.fg, cell.bg),
                (Color::Reset, Color::Reset),
                "colours off must set no colour; cell {:?}",
                cell.symbol()
            );
        }
    }

    // broker-dashboard "Selection visible under NO_COLOR".
    #[test]
    fn selection_is_reverse_video_without_colour() {
        let mut model = populated_model(false);
        broker_log::handle_key(&mut model.broker_log, KeyCode::Down);
        let buffer = render_model(&model, 120, 30);

        let selected = find(&buffer, "message 2").expect("selected row rendered");
        let other = find(&buffer, "message 3").expect("other row rendered");
        assert!(
            buffer[selected].modifier.contains(Modifier::REVERSED),
            "selected row must be reverse video"
        );
        assert!(
            !buffer[other].modifier.contains(Modifier::REVERSED),
            "an unselected row must not be reverse video"
        );
        assert_no_colour(&buffer);
    }

    // broker-dashboard "Active chip visible under NO_COLOR".
    #[test]
    fn active_chip_is_reverse_bold_without_colour() {
        let mut model = populated_model(false);
        broker_log::handle_key(&mut model.broker_log, KeyCode::Char('1'));
        let buffer = render_model(&model, 120, 30);

        let active = find(&buffer, "1:status").expect("status chip rendered");
        assert!(
            buffer[active]
                .modifier
                .contains(Modifier::REVERSED | Modifier::BOLD),
            "the active chip must be reverse bold"
        );
        for inactive in ["2:artifact", " All "] {
            let at = find(&buffer, inactive).expect("inactive chip rendered");
            let at = if inactive == " All " {
                (at.0 + 1, at.1)
            } else {
                at
            };
            assert!(
                !buffer[at].modifier.contains(Modifier::REVERSED),
                "inactive chip {inactive:?} must not be reverse video"
            );
        }
        assert_no_colour(&buffer);
    }

    // broker-dashboard "Tiny terminal shows the notice".
    #[test]
    fn a_tiny_terminal_shows_the_too_small_notice() {
        let model = populated_model(true);
        let buffer = render_model(&model, 30, 8);
        let raw = buffer_text(&buffer);
        let text = raw.split_whitespace().collect::<Vec<_>>().join(" ");
        let (w, h) = minimum_size(true);
        assert!(text.contains("terminal too small"), "got:\n{raw}");
        assert!(text.contains("30\u{d7}8"), "got:\n{raw}");
        assert!(text.contains(&format!("{w}\u{d7}{h}")), "got:\n{text}");
        assert!(!text.contains("Agent"), "no agent table; got:\n{text}");
    }

    // broker-dashboard "Growing the terminal restores the layout".
    #[test]
    fn growing_the_terminal_restores_the_layout() {
        let model = populated_model(true);
        let mut terminal = Terminal::new(TestBackend::new(30, 8)).unwrap();
        terminal.draw(|f| render(f, &model)).unwrap();
        assert!(buffer_text(terminal.backend().buffer()).contains("too small"));

        let (w, h) = minimum_size(true);
        terminal.backend_mut().resize(w, h);
        terminal
            .resize(ratatui::layout::Rect::new(0, 0, w, h))
            .unwrap();
        terminal.draw(|f| render(f, &model)).unwrap();
        let text = buffer_text(terminal.backend().buffer());
        assert!(!text.contains("too small"), "got:\n{text}");
        assert!(text.contains("Agent"), "agent table back; got:\n{text}");
        assert!(text.contains("2 agents"), "status line back; got:\n{text}");
    }

    // broker-dashboard "Quit still works when too small".
    #[test]
    fn q_quits_while_the_notice_is_shown() {
        let mut model = populated_model(true);
        assert!(buffer_text(&render_model(&model, 30, 8)).contains("too small"));
        crate::dashboard::update(&mut model, crate::dashboard::Msg::Key(KeyCode::Char('q')));
        assert!(model.quit);
    }

    #[test]
    fn the_minimum_size_follows_the_layout_constraints() {
        // Four columns at their floors (15+10+15+12) plus three gaps; the
        // title, table floor and status line, plus the panel's floor.
        assert_eq!(minimum_size(false), (55, 1 + MIN_AGENT_TABLE_HEIGHT + 1));
        assert_eq!(
            minimum_size(true),
            (
                55,
                1 + MIN_AGENT_TABLE_HEIGHT + 1 + broker_log::MIN_PANEL_HEIGHT
            )
        );
    }

    // broker-dashboard "Narrow panel abbreviates chips".
    #[test]
    fn a_sixty_column_panel_shows_every_chip_uncut() {
        let model = populated_model(true);
        let buffer = render_model(&model, 60, 30);
        let text = buffer_text(&buffer);
        let chip_row = text
            .lines()
            .find(|l| l.contains("All"))
            .expect("chip row rendered");
        for (i, label) in broker_log::chip_labels(58).iter().enumerate() {
            let digit = if i == 9 { 0 } else { i + 1 };
            assert!(label.starts_with(&digit.to_string()));
            assert!(
                chip_row.contains(&format!(" {label}")),
                "chip {label:?} cut or missing in {chip_row:?}"
            );
        }
        assert!(
            !chip_row.contains("status"),
            "a 60-column panel abbreviates; got {chip_row:?}"
        );
    }
}
