//! The dashboard's **View**: a pure function of the [`Model`](super::Model)
//! producing the rendered frame.
//!
//! [`view_model`] computes everything a frame shows — the usage panel's
//! rows, cap lines and notes, the status line, and the focus and selection
//! markers — and [`render`] only lays that value out. No terminal lifecycle,
//! no polling, no clock: those belong to the event loop in the parent
//! module. Keeping the View pure is what lets the render be asserted against
//! a `TestBackend` without a live pty.

use std::fmt::Write as _;
use std::time::Duration;

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::widgets::{Paragraph, Row, Table, TableState, Wrap};

use super::broker_log::{self, BrokerLog};
use super::usage_panel::{self, UsagePanel, UsageRow, UsageRowKind};
use super::{Focus, Model};

/// Formats an elapsed duration as a human-readable relative time string.
///
/// - Less than 60 seconds: `"Xs ago"` (e.g. `"30s ago"`)
/// - 1 to 59 minutes: `"Xm ago"` (e.g. `"3m ago"`)
/// - 60 minutes or more: `"Xh Ym ago"` (e.g. `"1h 15m ago"`)
#[must_use]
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

// ---------------------------------------------------------------------------
// View model
// ---------------------------------------------------------------------------

/// Everything one dashboard frame shows, computed from the [`Model`] by
/// [`view_model`].
///
/// [`render`] only lays this value out, so every rendered state can be
/// asserted on the value itself, without a terminal.
#[derive(Debug, Clone)]
pub struct DashboardView<'a> {
    /// The usage panel's rows and cap lines; `None` until the first read.
    pub usage: Option<UsagePanel>,
    /// The note on whose usage is counted, and how old the figures are.
    pub usage_note: String,
    /// The selected worker row, shown only while the usage panel has focus.
    pub selected: Option<usize>,
    /// Which panel has focus.
    pub focus: Focus,
    /// The status line as rendered.
    pub status_text: String,
    /// The Broker log panel, drawn when it is visible.
    pub broker_log: &'a BrokerLog,
    /// The log rows the panel shows: filtered, then collapsed per agent.
    pub log_rows: Vec<broker_log::CollapsedRow<'a>>,
    /// Row count of the visible Broker log panel.
    pub panel_height: u16,
    /// Whether styles may carry colour.
    pub colour: bool,
}

/// Computes the [`DashboardView`] a [`Model`] shows.
///
/// Pure: it reads only the Model, never a clock or a terminal; the current
/// time is the Model's last tick.
#[must_use]
pub fn view_model(model: &Model) -> DashboardView<'_> {
    let usage = model
        .usage
        .as_ref()
        .map(|snapshot| usage_panel::panel(snapshot, model.caps));
    let read_ago = model
        .usage_read_at
        .zip(model.now)
        .map(|(read, now)| now.saturating_duration_since(read));
    let read_ago = match (model.usage_read_at, read_ago) {
        (Some(_), None) => Some(Duration::ZERO),
        (_, ago) => ago,
    };
    let selected = (model.focus == Focus::Usage)
        .then_some(model.usage_selected)
        .filter(|_| usage.as_ref().is_some_and(|u| !u.workers.is_empty()));
    DashboardView {
        usage,
        usage_note: format!(
            "{}  \u{b7}  {}",
            usage_panel::EXCLUDES_OWN_SESSION,
            model.usage_failed.as_ref().map_or_else(
                || usage_panel::age_line(read_ago),
                |reason| format!("usage read failed: {reason}")
            )
        ),
        selected,
        focus: model.focus,
        status_text: status_line(model),
        broker_log: &model.broker_log,
        log_rows: model.broker_log.visible_rows(),
        panel_height: model.panel_height,
        colour: model.colour,
    }
}

/// The status line: the focus, the stalled-wave indicator (marked stale with
/// its age while the broker is unreachable), the broker indicator, and the
/// restore hint when the log is hidden.
fn status_line(model: &Model) -> String {
    let mut parts = vec![match model.focus {
        Focus::Usage => "focus: usage (Tab: log)".to_string(),
        Focus::Log => "focus: log (Tab: usage)".to_string(),
    }];
    if let Some(wave) = model.wave.as_ref().filter(|w| w.stalled) {
        let mut text = format!("\u{26a0} wave stalled {}", wave.idle_human());
        if model.broker_unreachable {
            let age = model
                .now
                .zip(model.wave_confirmed_at)
                .map(|(now, at)| now.saturating_duration_since(at))
                .unwrap_or_default();
            let _ = write!(text, " (stale, confirmed {})", format_age(age));
        }
        parts.push(text);
    }
    if model.broker_disabled {
        parts.push("broker disabled".to_string());
    } else if model.broker_unreachable {
        parts.push("\u{26a0} broker unreachable".to_string());
    }
    if !model.broker_log.visible {
        parts.push("broker log hidden \u{2014} press l to show".to_string());
    }
    parts.join("  \u{b7}  ")
}

// ---------------------------------------------------------------------------
// Draw
// ---------------------------------------------------------------------------

/// Renders one frame of the dashboard TUI from the [`Model`].
///
/// This is the View's entry point for the draw loop: it lays out
/// [`view_model`]'s value and reads nothing else.
pub fn render(frame: &mut Frame, model: &Model) {
    render_view(frame, &view_model(model));
}

/// Minimum number of rows the usage panel keeps: the header, one worker row,
/// the total row and the note line. Expressed as a `Min` constraint so the
/// panel absorbs the terminal's slack, while ratatui shrinks the log panel's
/// `Length` before driving the usage panel below this floor.
pub(crate) const MIN_USAGE_PANEL_HEIGHT: u16 = 4;

/// The usage table's column widths. Their floors, with the spacing between
/// columns, set the dashboard's minimum width.
const USAGE_WIDTHS: [Constraint; 9] = [
    Constraint::Min(10),   // agent
    Constraint::Length(6), // family
    Constraint::Length(7), // tier
    Constraint::Length(7), // fresh input (or "unknown")
    Constraint::Length(5), // cache read
    Constraint::Length(5), // cache write
    Constraint::Length(5), // output
    Constraint::Length(5), // cost
    Constraint::Min(0),    // note
];

/// Columns between two usage-table columns.
const USAGE_COLUMN_SPACING: u16 = 1;

/// The smallest `(width, height)` the dashboard renders its layout in,
/// derived from the layout constraints: the usage table's minimum column
/// widths and spacing; the title, the usage panel's minimum height and the
/// status line, plus the Broker log panel's minimum when it is visible.
#[must_use]
pub fn minimum_size(show_panel: bool) -> (u16, u16) {
    let floor = |c: &Constraint| match *c {
        Constraint::Min(n) | Constraint::Length(n) | Constraint::Max(n) => n,
        _ => 0,
    };
    let columns = u16::try_from(USAGE_WIDTHS.len()).unwrap_or(u16::MAX);
    let width = USAGE_WIDTHS.iter().map(floor).sum::<u16>()
        + USAGE_COLUMN_SPACING * columns.saturating_sub(1);
    let fixed_lines = 1 + 1; // title + status line
    let panel = if show_panel {
        broker_log::MIN_PANEL_HEIGHT
    } else {
        0
    };
    (width, fixed_lines + MIN_USAGE_PANEL_HEIGHT + panel)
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

/// Returns the vertical layout constraints for the dashboard frame: title,
/// usage panel and status line, plus the Broker log panel sized to
/// `panel_height` rows when `show_panel`. The usage panel keeps a positive
/// minimum and absorbs the spare rows.
pub(crate) fn build_layout_constraints(show_panel: bool, panel_height: u16) -> Vec<Constraint> {
    if show_panel {
        vec![
            Constraint::Length(1),                   // title
            Constraint::Min(MIN_USAGE_PANEL_HEIGHT), // usage panel
            Constraint::Length(1),                   // status line
            Constraint::Length(panel_height),        // broker log panel
        ]
    } else {
        vec![
            Constraint::Length(1), // title
            Constraint::Min(0),    // usage panel
            Constraint::Length(1), // status line
        ]
    }
}

/// Lays out one [`DashboardView`]. A terminal smaller than [`minimum_size`]
/// gets [`too_small_notice`] instead of a clipped layout.
fn render_view(frame: &mut Frame, view: &DashboardView<'_>) {
    let broker_log = view.broker_log;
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

    // The dashboard has no prompt-inbox panel: it is observation-only, and
    // agent questions are answered outside it.
    let chunks = Layout::vertical(build_layout_constraints(
        broker_log.visible,
        view.panel_height,
    ))
    .split(area);

    let title =
        Paragraph::new("git-paw dashboard").style(Style::default().add_modifier(Modifier::BOLD));
    frame.render_widget(title, chunks[0]);

    render_usage(frame, chunks[1], view);

    frame.render_widget(Paragraph::new(view.status_text.as_str()), chunks[2]);

    if broker_log.visible {
        broker_log::render(frame, chunks[3], broker_log, view.colour);
    }
}

fn usage_cells(row: &UsageRow, marker: &str) -> Row<'static> {
    let [fresh, cache_read, cache_write, output] = row.figures.clone();
    Row::new(vec![
        format!("{marker}{}", row.label),
        row.family.clone(),
        row.tier.clone(),
        fresh,
        cache_read,
        cache_write,
        output,
        row.cost.clone(),
        row.note.clone(),
    ])
}

/// Draws the usage panel: the worker rows (scrolling, the selection marked
/// while the panel has focus), the subtotal, orchestrator and total rows
/// pinned below them, one line per cap, and the note line.
fn render_usage(frame: &mut Frame, area: Rect, view: &DashboardView<'_>) {
    let Some(panel) = &view.usage else {
        let lines = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(area);
        frame.render_widget(
            Paragraph::new("usage loading\u{2026}").alignment(Alignment::Center),
            lines[0],
        );
        frame.render_widget(Paragraph::new(view.usage_note.as_str()), lines[1]);
        return;
    };
    let pinned = u16::try_from(panel.pinned.len()).unwrap_or(u16::MAX);
    let caps = u16::try_from(panel.caps.len()).unwrap_or(u16::MAX);
    let parts = Layout::vertical([
        Constraint::Min(2),
        Constraint::Length(pinned),
        Constraint::Length(caps),
        Constraint::Length(1),
    ])
    .split(area);

    let header = Row::new([
        "Agent", "CLI", "Tier", "In", "Cache", "Write", "Out", "Cost", "",
    ])
    .style(Style::default().add_modifier(Modifier::BOLD));
    let rows: Vec<Row> = panel
        .workers
        .iter()
        .enumerate()
        .map(|(i, row)| {
            let selected = view.selected == Some(i);
            usage_cells(row, if selected { "\u{25b6} " } else { "" })
        })
        .collect();
    let table = Table::new(rows, USAGE_WIDTHS)
        .header(header)
        .column_spacing(USAGE_COLUMN_SPACING)
        .row_highlight_style(Style::default().add_modifier(Modifier::REVERSED));
    let mut state = TableState::default().with_selected(view.selected);
    frame.render_stateful_widget(table, parts[0], &mut state);

    let pinned_rows: Vec<Row> = panel
        .pinned
        .iter()
        .map(|row| {
            let style = if row.kind == UsageRowKind::Total {
                Style::default().add_modifier(Modifier::BOLD)
            } else {
                Style::default().add_modifier(Modifier::DIM)
            };
            usage_cells(row, "").style(style)
        })
        .collect();
    frame.render_widget(
        Table::new(pinned_rows, USAGE_WIDTHS).column_spacing(USAGE_COLUMN_SPACING),
        parts[1],
    );

    let cap_lines: Vec<ratatui::text::Line> = panel
        .caps
        .iter()
        .map(|cap| {
            let style = if cap.exceeded {
                let bold = Style::default().add_modifier(Modifier::BOLD);
                if view.colour {
                    bold.fg(Color::Red)
                } else {
                    bold
                }
            } else {
                Style::default()
            };
            ratatui::text::Line::styled(cap.text.clone(), style)
        })
        .collect();
    frame.render_widget(Paragraph::new(cap_lines), parts[2]);
    frame.render_widget(
        Paragraph::new(view.usage_note.as_str())
            .style(Style::default().add_modifier(Modifier::DIM)),
        parts[3],
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::time::Instant;

    use crossterm::event::KeyCode;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::buffer::Buffer;

    use crate::agent_cli::{UsageReport, UsageTotals};
    use crate::dashboard::usage_panel::{UsageSnapshot, UsageWorker};
    use crate::dashboard::{Msg, update};

    fn default_panel_height() -> u16 {
        crate::config::BrokerLogConfig::default().height_lines
    }

    #[test]
    fn format_age_formats_each_duration_bucket() {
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

    fn worker(agent_id: &str, input: u64, output: u64) -> UsageWorker {
        UsageWorker {
            agent_id: agent_id.to_string(),
            family: "claude".to_string(),
            tier: "sonnet".to_string(),
            report: UsageReport::Known(UsageTotals {
                input,
                output,
                ..UsageTotals::default()
            }),
        }
    }

    fn snapshot(workers: Vec<UsageWorker>) -> UsageSnapshot {
        UsageSnapshot {
            workers,
            invocations: Vec::new(),
        }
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

    /// A Model with usage read, the log visible and three log rows.
    fn populated_model(colour: bool) -> Model {
        let mut model = Model::new(500, true, default_panel_height());
        model.colour = colour;
        let now = Instant::now();
        update(&mut model, Msg::Tick { now });
        update(
            &mut model,
            Msg::Usage {
                snapshot: snapshot(vec![
                    worker("feat-auth", 100, 20),
                    worker("feat-db", 50, 10),
                ]),
                read_at: now,
            },
        );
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
        for cell in buffer.content() {
            assert_eq!(
                (cell.fg, cell.bg),
                (Color::Reset, Color::Reset),
                "colours off must set no colour; cell {:?}",
                cell.symbol()
            );
        }
    }

    // -- Dashboard title, roster gone, no prompt inbox -------------------

    /// Scenarios "Dashboard title", "The roster is gone" and "Dashboard
    /// layout has no Questions panel".
    #[test]
    fn the_frame_has_the_title_and_usage_but_no_roster_or_inbox() {
        let text = buffer_text(&render_model(&populated_model(true), 120, 40));
        assert!(text.contains("git-paw dashboard"), "{text}");
        assert!(text.contains("feat-auth"), "{text}");
        for absent in [
            "Status",
            "Last Update",
            "Questions (",
            "Reply to",
            "\u{1f535}",
        ] {
            assert!(!text.contains(absent), "{absent:?} rendered:\n{text}");
        }
    }

    /// Scenario "Usage loads after the first read".
    #[test]
    fn usage_shows_loading_until_the_first_read() {
        let model = Model::new(500, true, default_panel_height());
        let text = buffer_text(&render_model(&model, 120, 40));
        assert!(text.contains("usage loading"), "{text}");
    }

    /// Scenarios "The operator's own session is excluded" and "Figures show
    /// their age".
    #[test]
    fn the_note_line_names_the_exclusion_and_the_age() {
        let mut model = populated_model(true);
        let read = model.usage_read_at.unwrap();
        update(
            &mut model,
            Msg::Tick {
                now: read + Duration::from_secs(4),
            },
        );
        let view = view_model(&model);
        assert!(
            view.usage_note.contains("exclude your own session"),
            "{}",
            view.usage_note
        );
        assert!(view.usage_note.contains("4s ago"), "{}", view.usage_note);
    }

    // -- Layout ------------------------------------------------------------

    #[test]
    fn layout_has_title_usage_status_and_the_log_when_visible() {
        let hidden = build_layout_constraints(false, default_panel_height());
        assert_eq!(hidden.len(), 3);
        let shown = build_layout_constraints(true, default_panel_height());
        assert_eq!(shown.len(), 4);
        assert_eq!(shown[3], Constraint::Length(default_panel_height()));
        assert_eq!(
            build_layout_constraints(true, 24)[3],
            Constraint::Length(24)
        );
        match shown[1] {
            Constraint::Min(m) => assert!(m > 0, "usage panel keeps a positive minimum"),
            other => panic!("usage panel must be a Min constraint, got {other:?}"),
        }
        match shown[3] {
            Constraint::Length(n) => assert!(n > 12),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn the_minimum_size_follows_the_layout_constraints() {
        // Nine columns at their floors plus eight gaps; the title, usage
        // floor and status line, plus the panel's floor.
        assert_eq!(minimum_size(false), (58, 1 + MIN_USAGE_PANEL_HEIGHT + 1));
        assert_eq!(
            minimum_size(true),
            (
                58,
                1 + MIN_USAGE_PANEL_HEIGHT + 1 + broker_log::MIN_PANEL_HEIGHT
            )
        );
    }

    // -- Broker log panel --------------------------------------------------

    #[test]
    fn scrolling_reaches_messages_beyond_the_first_screen() {
        let mut model = populated_model(true);
        for i in 4..44 {
            model
                .broker_log
                .push(log_entry_with_message(i, &format!("scroll-msg-{i:02}")));
        }
        let at_top = buffer_text(&render_model(&model, 120, 30));
        assert!(!at_top.contains("message 1"), "precondition:\n{at_top}");
        for _ in 0..50 {
            update(&mut model, Msg::Key(KeyCode::Down));
        }
        let scrolled = buffer_text(&render_model(&model, 120, 30));
        assert!(scrolled.contains("message 1"), "{scrolled}");
    }

    /// Scenarios "Panel toggle hotkey" and "Hidden panel status line shows
    /// the restore hint".
    #[test]
    fn l_toggles_the_log_and_the_hidden_log_is_hinted() {
        let mut model = populated_model(true);
        assert!(buffer_text(&render_model(&model, 120, 40)).contains("Broker log"));
        update(&mut model, Msg::Key(KeyCode::Char('l')));
        let hidden = buffer_text(&render_model(&model, 120, 40));
        assert!(!hidden.contains("Broker log ("), "{hidden}");
        assert!(hidden.contains("press l to show"), "{hidden}");
        assert_eq!(model.focus, Focus::Usage, "hiding the log focuses usage");
        update(&mut model, Msg::Key(KeyCode::Char('l')));
        assert!(model.broker_log.visible);
    }

    #[test]
    fn a_hidden_log_does_not_change_the_frame_whatever_it_holds() {
        let mut empty = populated_model(true);
        update(&mut empty, Msg::Key(KeyCode::Char('l')));
        let mut full = populated_model(true);
        full.now = empty.now;
        full.usage_read_at = empty.usage_read_at;
        update(&mut full, Msg::Key(KeyCode::Char('l')));
        for i in 10..60 {
            full.broker_log.push(log_entry_with_message(i, "more"));
        }
        assert_eq!(render_model(&empty, 120, 30), render_model(&full, 120, 30));
    }

    // -- Purity --------------------------------------------------------------

    /// Scenario "Equal models give equal view states".
    #[test]
    fn render_is_deterministic_for_a_given_model() {
        let model = populated_model(true);
        assert_eq!(render_model(&model, 120, 30), render_model(&model, 120, 30));
        let a = view_model(&model);
        let b = view_model(&model);
        assert_eq!(a.usage, b.usage);
        assert_eq!(a.status_text, b.status_text);
        assert_eq!(a.usage_note, b.usage_note);
    }

    /// A read that failed says so instead of loading forever, and the next
    /// successful read clears it.
    #[test]
    fn a_failed_usage_read_is_shown_until_a_read_succeeds() {
        let mut model = Model::new(500, true, default_panel_height());
        update(
            &mut model,
            Msg::UsageFailed {
                reason: "boom".to_string(),
            },
        );
        assert!(
            view_model(&model)
                .usage_note
                .contains("usage read failed: boom")
        );
        update(
            &mut model,
            Msg::Usage {
                snapshot: snapshot(vec![worker("feat-a", 1, 1)]),
                read_at: Instant::now(),
            },
        );
        assert!(!view_model(&model).usage_note.contains("failed"));
    }

    /// Scenarios "The view state covers everything drawn", "The model holds
    /// every input to the view" and "The view state is computed without a
    /// terminal": `view_model` alone yields the usage rows and caps, the
    /// collapsed log rows, the status line, the note and the selection.
    #[test]
    fn the_view_state_is_computed_from_the_model_alone() {
        let mut model = populated_model(true);
        model.caps = crate::usage::Caps {
            max_tokens: Some(1_000),
            ..Default::default()
        };
        update(&mut model, Msg::Key(KeyCode::Tab));
        update(&mut model, Msg::Key(KeyCode::Down));
        let view = view_model(&model);

        let usage = view.usage.as_ref().expect("usage rows");
        let labels: Vec<&str> = usage.workers.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(labels, ["feat-auth", "feat-db"]);
        assert!(
            usage
                .pinned
                .iter()
                .any(|r| r.label == "total (known usage)")
        );
        assert_eq!(usage.caps.len(), 1, "one cap line");
        assert_eq!(view.log_rows.len(), 3, "the three log rows, none collapsed");
        assert_eq!(view.selected, Some(1));
        assert_eq!(view.focus, Focus::Usage);
        assert!(
            view.status_text.contains("focus: usage"),
            "{}",
            view.status_text
        );
        assert!(view.usage_note.contains("0s ago"), "{}", view.usage_note);
    }

    // -- Focus and selection ------------------------------------------------

    /// Scenarios "Tab moves focus between the panels" and "Selection is
    /// visible without colour".
    #[test]
    fn the_usage_selection_is_marked_and_reverse_video_without_colour() {
        let mut model = populated_model(false);
        update(&mut model, Msg::Key(KeyCode::Tab));
        assert_eq!(model.focus, Focus::Usage);
        update(&mut model, Msg::Key(KeyCode::Down));
        let buffer = render_model(&model, 120, 40);
        let selected = find(&buffer, "\u{25b6} feat-db").expect("selection marker");
        assert!(buffer[selected].modifier.contains(Modifier::REVERSED));
        let other = find(&buffer, "feat-auth").expect("other row");
        assert!(!buffer[other].modifier.contains(Modifier::REVERSED));
        assert_no_colour(&buffer);
    }

    // broker-dashboard "Selection visible under NO_COLOR" (the log).
    #[test]
    fn log_selection_is_reverse_video_without_colour() {
        let mut model = populated_model(false);
        update(&mut model, Msg::Key(KeyCode::Down));
        let buffer = render_model(&model, 120, 40);
        let selected = find(&buffer, "message 2").expect("selected row rendered");
        let other = find(&buffer, "message 3").expect("other row rendered");
        assert!(buffer[selected].modifier.contains(Modifier::REVERSED));
        assert!(!buffer[other].modifier.contains(Modifier::REVERSED));
        assert_no_colour(&buffer);
    }

    // broker-dashboard "Active chip visible under NO_COLOR".
    #[test]
    fn active_chip_is_reverse_bold_without_colour() {
        let mut model = populated_model(false);
        update(&mut model, Msg::Key(KeyCode::Char('1')));
        let buffer = render_model(&model, 120, 40);
        let active = find(&buffer, "1:status").expect("status chip rendered");
        assert!(
            buffer[active]
                .modifier
                .contains(Modifier::REVERSED | Modifier::BOLD)
        );
        assert_no_colour(&buffer);
    }

    /// Scenario "The exceeded mark is visible without colour".
    #[test]
    fn an_exceeded_cap_is_marked_and_bold_without_colour() {
        let mut model = populated_model(false);
        model.caps = crate::usage::Caps {
            max_tokens: Some(180),
            ..Default::default()
        };
        let buffer = render_model(&model, 120, 40);
        let at = find(&buffer, "budget_max_tokens").expect("cap line");
        assert!(buffer[at].modifier.contains(Modifier::BOLD));
        assert!(buffer_text(&buffer).contains(usage_panel::EXCEEDED_MARKER));
        assert_no_colour(&buffer);
    }

    // -- Too small -----------------------------------------------------------

    // broker-dashboard "Tiny terminal shows the notice".
    #[test]
    fn a_tiny_terminal_shows_the_too_small_notice() {
        let model = populated_model(true);
        let raw = buffer_text(&render_model(&model, 30, 8));
        let text = raw.split_whitespace().collect::<Vec<_>>().join(" ");
        let (w, h) = minimum_size(true);
        assert!(text.contains("terminal too small"), "got:\n{raw}");
        assert!(text.contains("30\u{d7}8"), "got:\n{raw}");
        assert!(text.contains(&format!("{w}\u{d7}{h}")), "got:\n{text}");
        assert!(!text.contains("feat-auth"), "no usage panel; got:\n{text}");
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
        assert!(text.contains("feat-auth"), "usage panel back; got:\n{text}");
        assert!(
            text.contains("focus: log"),
            "status line back; got:\n{text}"
        );
    }

    // broker-dashboard "Quit still works when too small".
    #[test]
    fn q_quits_while_the_notice_is_shown() {
        let mut model = populated_model(true);
        assert!(buffer_text(&render_model(&model, 30, 8)).contains("too small"));
        update(&mut model, Msg::Key(KeyCode::Char('q')));
        assert!(model.quit);
    }

    // broker-dashboard "Narrow panel abbreviates chips".
    #[test]
    fn a_sixty_column_panel_shows_every_chip_uncut() {
        let model = populated_model(true);
        let text = buffer_text(&render_model(&model, 60, 40));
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
    }

    // -- Broker reachability and the stalled wave ----------------------------

    fn stalled() -> crate::broker::WaveStatus {
        crate::broker::WaveStatus {
            idle_seconds: 1_800,
            stall_threshold_seconds: 600,
            stalled: true,
            ..crate::broker::test_support::wave_status()
        }
    }

    /// Scenarios "Paused broker shows the indicator", "A stalled warning
    /// stays, marked stale, while the broker is unreachable" and "Recovered
    /// broker clears the indicator".
    #[test]
    fn an_unreachable_broker_keeps_a_stale_stalled_warning() {
        let mut model = populated_model(true);
        let t0 = model.now.unwrap();
        update(
            &mut model,
            Msg::Status {
                wave: Some(stalled()),
                uptime_seconds: Some(100),
            },
        );
        let fresh = view_model(&model).status_text;
        assert!(fresh.contains("wave stalled 30m"), "{fresh}");
        assert!(!fresh.contains("stale"), "{fresh}");

        update(
            &mut model,
            Msg::Tick {
                now: t0 + Duration::from_secs(30),
            },
        );
        update(&mut model, Msg::BrokerUnreachable);
        let down = view_model(&model).status_text;
        assert!(down.contains("broker unreachable"), "{down}");
        assert!(
            down.contains("wave stalled 30m (stale, confirmed 30s ago)"),
            "{down}"
        );
        let text = buffer_text(&render_model(&model, 120, 40));
        assert!(
            text.contains("message 1"),
            "the log keeps its history:\n{text}"
        );
        assert!(text.contains("feat-auth"), "usage still renders:\n{text}");

        update(
            &mut model,
            Msg::Status {
                wave: None,
                uptime_seconds: Some(130),
            },
        );
        let up = view_model(&model).status_text;
        assert!(!up.contains("unreachable"), "{up}");
        assert!(
            !up.contains("wave stalled"),
            "a wave no longer stalled clears: {up}"
        );
    }

    /// Scenario "The first successful poll refreshes a stale stalled
    /// warning".
    #[test]
    fn a_successful_poll_refreshes_a_stale_warning() {
        let mut model = populated_model(true);
        update(
            &mut model,
            Msg::Status {
                wave: Some(stalled()),
                uptime_seconds: None,
            },
        );
        update(&mut model, Msg::BrokerUnreachable);
        update(
            &mut model,
            Msg::Status {
                wave: Some(stalled()),
                uptime_seconds: None,
            },
        );
        let text = view_model(&model).status_text;
        assert!(text.contains("wave stalled"), "{text}");
        assert!(!text.contains("stale"), "{text}");
    }
}
