//! The dashboard's usage panel: the attributed usage snapshot it is fed, the
//! reader that produces one off the draw loop, and the pure formatting of the
//! rows, cap lines and notes it shows.
//!
//! The aggregation itself (tier subtotals, totals, cap progress) is
//! [`crate::usage`], shared with `git paw status --json` and the drive loop's
//! exit summary, so the three never disagree.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::time::Duration;

use crate::agent_cli::{CliProfile, UsageCache, UsageReport, UsageTotals};
use crate::usage::{self, CapProgress, Caps, GroupTotals, WorkerReport};

/// One worker's report as the panel shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct UsageWorker {
    /// The worker's agent id.
    pub agent_id: String,
    /// Its CLI's provider family.
    pub family: String,
    /// The CLI id it was launched with: its tier.
    pub tier: String,
    /// What its CLI reported.
    pub report: UsageReport,
}

/// One read of the session's attributed usage.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct UsageSnapshot {
    /// Every worker, in session order.
    pub workers: Vec<UsageWorker>,
    /// Each recorded headless orchestrator invocation's report.
    pub invocations: Vec<UsageReport>,
}

/// Reads the session's attributed usage. Runs on its own thread, so a slow
/// read never blocks the draw loop.
pub trait UsageSource: Send {
    /// The current snapshot.
    fn read(&mut self) -> UsageSnapshot;
}

/// How often the usage reader reads.
pub const USAGE_INTERVAL: Duration = Duration::from_secs(10);

/// The production source: the session receipt's workers and invocations,
/// each read through its CLI's usage facet.
#[derive(Debug)]
pub struct SessionUsageSource {
    repo_root: PathBuf,
    cache: UsageCache,
}

impl SessionUsageSource {
    /// A source for the session of the repository at `repo_root`.
    #[must_use]
    pub fn new(repo_root: PathBuf) -> Self {
        Self {
            repo_root,
            cache: UsageCache::new(),
        }
    }
}

impl UsageSource for SessionUsageSource {
    fn read(&mut self) -> UsageSnapshot {
        let Some(session) = crate::session::find_session_for_repo(&self.repo_root)
            .ok()
            .flatten()
        else {
            return UsageSnapshot::default();
        };
        let clis = crate::config::load_config(&self.repo_root, None)
            .map(|l| l.discard_warnings().clis)
            .unwrap_or_default();
        let workers = session
            .worktrees
            .iter()
            .map(|e| {
                let profile = CliProfile::resolve(&e.cli, &clis);
                UsageWorker {
                    agent_id: crate::domain::BranchName::new(&e.branch)
                        .agent_id()
                        .into_string(),
                    family: profile.family().as_str().to_string(),
                    tier: e.cli.clone(),
                    report: profile.usage_cached(
                        e.cli_session_id.as_deref(),
                        e.worktree_path.as_path(),
                        Some(&self.cache),
                    ),
                }
            })
            .collect();
        let invocations = session
            .orchestrator_invocations
            .iter()
            .map(|inv| {
                CliProfile::resolve(&inv.cli, &clis).usage_cached(
                    inv.cli_session_id.as_deref(),
                    &session.repo_path,
                    Some(&self.cache),
                )
            })
            .collect();
        UsageSnapshot {
            workers,
            invocations,
        }
    }
}

/// What a row of the usage table stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageRowKind {
    /// One worker.
    Worker,
    /// One tier's subtotal.
    Tier,
    /// The orchestrator's headless invocations.
    Orchestrator,
    /// The known-usage total.
    Total,
}

/// One row of the usage table, formatted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageRow {
    /// What the row stands for.
    pub kind: UsageRowKind,
    /// Agent id, `tier <id>`, `orchestrator (N)` or the total label.
    pub label: String,
    /// Provider family; empty off worker rows.
    pub family: String,
    /// Tier; empty on the orchestrator and total rows.
    pub tier: String,
    /// Fresh input, cache read, cache write, output.
    pub figures: [String; 4],
    /// Cost, or `—`.
    pub cost: String,
    /// Why the usage is unknown, or the total's unknown and cache-read
    /// summary. Empty when there is nothing to say.
    pub note: String,
}

/// One budget cap's progress line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapLine {
    /// The line's text, the exceeded marker included.
    pub text: String,
    /// Whether the cap is reached.
    pub exceeded: bool,
}

/// The text marker an exceeded cap carries.
pub const EXCEEDED_MARKER: &str = "!! EXCEEDED";

/// The note on whose usage the panel counts.
pub const EXCLUDES_OWN_SESSION: &str = "figures exclude your own session";

/// The panel as computed from a snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsagePanel {
    /// Worker rows, sorted by agent id.
    pub workers: Vec<UsageRow>,
    /// Tier subtotals, the orchestrator row and the total, pinned below the
    /// worker rows.
    pub pinned: Vec<UsageRow>,
    /// One line per configured cap.
    pub caps: Vec<CapLine>,
}

/// `n` in a compact form: `950`, `2.0k`, `12.3k`, `990k`, `1.2M`.
#[must_use]
pub fn compact(n: u64) -> String {
    // Display only: the precision lost in the cast is below what is shown.
    #[allow(clippy::cast_precision_loss)]
    let f = n as f64;
    match n {
        0..1_000 => n.to_string(),
        1_000..100_000 => format!("{:.1}k", f / 1_000.0),
        100_000..1_000_000 => format!("{}k", n / 1_000),
        1_000_000..100_000_000 => format!("{:.1}M", f / 1_000_000.0),
        _ => format!("{}M", n / 1_000_000),
    }
}

fn cost_text(cost: Option<f64>) -> String {
    cost.map_or_else(|| "\u{2014}".to_string(), |c| format!("{c:.2}"))
}

fn figures(t: &UsageTotals) -> [String; 4] {
    [
        compact(t.input),
        compact(t.cache_read),
        compact(t.cache_write),
        compact(t.output),
    ]
}

/// A subtotal's or total's cost: the sum of the reported costs, marked
/// `+` as partial when a known source reports none.
fn group_cost_text(g: &GroupTotals) -> String {
    let text = cost_text(g.reported_cost);
    if g.reported_cost.is_some() && g.unpriced > 0 {
        format!("{text}+")
    } else {
        text
    }
}

fn group_row(kind: UsageRowKind, label: String, tier: String, g: &GroupTotals) -> UsageRow {
    let (figures, cost) = if g.known_sessions > 0 {
        (figures(&g.known), group_cost_text(g))
    } else {
        (
            std::array::from_fn(|_| "\u{2014}".to_string()),
            "\u{2014}".to_string(),
        )
    };
    UsageRow {
        kind,
        label,
        family: String::new(),
        tier,
        figures,
        cost,
        note: String::new(),
    }
}

/// Computes the panel's rows and cap lines from `snapshot` under `caps`.
#[must_use]
pub fn panel(snapshot: &UsageSnapshot, caps: Caps) -> UsagePanel {
    let reports: Vec<WorkerReport> = snapshot
        .workers
        .iter()
        .map(|w| WorkerReport {
            agent_id: w.agent_id.clone(),
            tier: w.tier.clone(),
            report: w.report.clone(),
        })
        .collect();
    let agg = usage::aggregate(&reports, &snapshot.invocations);

    let mut sorted: Vec<&UsageWorker> = snapshot.workers.iter().collect();
    sorted.sort_by(|a, b| a.agent_id.cmp(&b.agent_id));
    let workers = sorted
        .into_iter()
        .map(|w| match &w.report {
            UsageReport::Known(t) => UsageRow {
                kind: UsageRowKind::Worker,
                label: w.agent_id.clone(),
                family: w.family.clone(),
                tier: w.tier.clone(),
                figures: figures(t),
                cost: cost_text(t.cost),
                note: String::new(),
            },
            UsageReport::Unknown(reason) => UsageRow {
                kind: UsageRowKind::Worker,
                label: w.agent_id.clone(),
                family: w.family.clone(),
                tier: w.tier.clone(),
                figures: [
                    "unknown".to_string(),
                    String::new(),
                    String::new(),
                    String::new(),
                ],
                cost: String::new(),
                note: reason.clone(),
            },
        })
        .collect();

    let mut pinned: Vec<UsageRow> = agg
        .tiers
        .iter()
        .map(|(tier, g)| group_row(UsageRowKind::Tier, format!("tier {tier}"), tier.clone(), g))
        .collect();
    if agg.orchestrator.sessions > 0 {
        let mut row = group_row(
            UsageRowKind::Orchestrator,
            format!("orchestrator ({})", agg.orchestrator.sessions),
            String::new(),
            &agg.orchestrator,
        );
        if agg.orchestrator.unknown > 0 {
            row.note = format!("{} unknown", agg.orchestrator.unknown);
        }
        pinned.push(row);
    }
    let mut total = group_row(
        UsageRowKind::Total,
        "total (known usage)".to_string(),
        String::new(),
        &agg.total,
    );
    total.note = total_note(&agg);
    pinned.push(total);

    UsagePanel {
        workers,
        pinned,
        caps: usage::cap_progress(&agg.total, caps)
            .iter()
            .map(cap_line)
            .collect(),
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

fn total_note(agg: &usage::Aggregate) -> String {
    let mut parts = Vec::new();
    if agg.workers.unknown > 0 {
        parts.push(plural(agg.workers.unknown, "worker", "workers"));
    }
    if agg.orchestrator.unknown > 0 {
        parts.push(plural(
            agg.orchestrator.unknown,
            "invocation",
            "invocations",
        ));
    }
    let mut note = if parts.is_empty() {
        String::new()
    } else {
        format!("{} with unknown usage", parts.join(", "))
    };
    if let Some(share) = agg.total.cache_read_percent() {
        if !note.is_empty() {
            note.push_str("; ");
        }
        let _ = write!(note, "cache read {share}%");
    }
    note
}

/// A ten-cell text bar for `percent`, full at or above 100.
fn bar(percent: u64) -> String {
    let filled = usize::try_from(percent.min(100) / 10).unwrap_or(10);
    format!("[{}{}]", "#".repeat(filled), "-".repeat(10 - filled))
}

/// Formats one cap's progress.
#[must_use]
pub fn cap_line(progress: &CapProgress) -> CapLine {
    match *progress {
        CapProgress::Tokens {
            used,
            cap,
            percent,
            exceeded,
        } => CapLine {
            text: format!(
                "budget_max_tokens {} / {} tokens {} {percent}%{}",
                compact(used),
                compact(cap),
                bar(percent),
                if exceeded {
                    format!(" {EXCEEDED_MARKER}")
                } else {
                    String::new()
                }
            ),
            exceeded,
        },
        CapProgress::Cost {
            used,
            cap,
            percent,
            exceeded,
        } => CapLine {
            text: format!(
                "budget_max_cost {used:.2} / {cap:.2} {} {percent}%{}",
                bar(percent),
                if exceeded {
                    format!(" {EXCEEDED_MARKER}")
                } else {
                    String::new()
                }
            ),
            exceeded,
        },
        CapProgress::CostNotEvaluable { cap, unpriced } => CapLine {
            text: if unpriced == 0 {
                format!("budget_max_cost {cap:.2}: not evaluable, no source reports cost")
            } else {
                format!(
                    "budget_max_cost {cap:.2}: not evaluable ({unpriced} {} without cost)",
                    if unpriced == 1 { "source" } else { "sources" }
                )
            },
            exceeded: false,
        },
    }
}

/// How old the figures are, or that they are still loading.
#[must_use]
pub fn age_line(read_ago: Option<Duration>) -> String {
    match read_ago {
        None => "usage loading\u{2026}".to_string(),
        Some(age) => format!("usage read {}", super::view::format_age(age)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worker(agent_id: &str, tier: &str, report: UsageReport) -> UsageWorker {
        UsageWorker {
            agent_id: agent_id.to_string(),
            family: "claude".to_string(),
            tier: tier.to_string(),
            report,
        }
    }

    fn known(input: u64, output: u64) -> UsageReport {
        UsageReport::Known(UsageTotals {
            input,
            output,
            ..UsageTotals::default()
        })
    }

    fn row<'a>(panel: &'a UsagePanel, label: &str) -> &'a UsageRow {
        panel
            .workers
            .iter()
            .chain(&panel.pinned)
            .find(|r| r.label == label)
            .unwrap_or_else(|| panic!("no row {label}: {panel:#?}"))
    }

    /// Scenario "Large counts are compact", plus the boundaries.
    #[test]
    fn counts_are_compact() {
        for (n, text) in [
            (950, "950"),
            (2_000, "2.0k"),
            (12_345, "12.3k"),
            (990_000, "990k"),
            (1_234_567, "1.2M"),
        ] {
            assert_eq!(compact(n), text, "{n}");
        }
    }

    /// PK-15, scenario "Cache reads are shown apart from fresh tokens".
    #[test]
    fn cache_reads_are_shown_apart_from_fresh_tokens() {
        let snapshot = UsageSnapshot {
            workers: vec![worker(
                "feat-a",
                "sonnet",
                UsageReport::Known(UsageTotals {
                    input: 2_000,
                    output: 2_000,
                    cache_read: 990_000,
                    cache_write: 6_000,
                    ..UsageTotals::default()
                }),
            )],
            invocations: Vec::new(),
        };
        let p = panel(&snapshot, Caps::default());
        assert_eq!(row(&p, "feat-a").figures, ["2.0k", "990k", "6.0k", "2.0k"]);
        assert!(
            row(&p, "total (known usage)")
                .note
                .contains("cache read 99%"),
            "{p:#?}"
        );
    }

    /// PK-15, scenario "Progress against the token cap": the cap counts the
    /// cache tokens.
    #[test]
    fn the_token_cap_line_counts_cache_tokens() {
        let snapshot = UsageSnapshot {
            workers: vec![worker(
                "feat-a",
                "sonnet",
                UsageReport::Known(UsageTotals {
                    input: 100,
                    output: 50,
                    cache_read: 400,
                    cache_write: 50,
                    ..UsageTotals::default()
                }),
            )],
            invocations: Vec::new(),
        };
        let caps = Caps {
            max_tokens: Some(1000),
            ..Caps::default()
        };
        let line = &panel(&snapshot, caps).caps[0];
        assert_eq!(
            line.text,
            "budget_max_tokens 600 / 1.0k tokens [######----] 60%"
        );
        assert!(!line.exceeded);
    }

    /// Scenarios "The exceeded mark is visible without colour" and "A cost
    /// cap without a cost source is not evaluable".
    #[test]
    fn exceeded_and_not_evaluable_cap_lines() {
        let snapshot = UsageSnapshot {
            workers: vec![worker("feat-a", "sonnet", known(1000, 0))],
            invocations: Vec::new(),
        };
        let caps = Caps {
            max_tokens: Some(1000),
            max_cost: Some(25.0),
            ..Caps::default()
        };
        let lines = panel(&snapshot, caps).caps;
        assert!(lines[0].exceeded);
        assert!(
            lines[0].text.ends_with(EXCEEDED_MARKER),
            "{}",
            lines[0].text
        );
        assert!(lines[1].text.contains("not evaluable"), "{}", lines[1].text);
        assert!(!lines[1].text.contains('%'), "not shown as 0%");
        assert!(panel(&snapshot, Caps::default()).caps.is_empty());
    }

    /// Scenario "A cost cap with a source that reports no cost is not
    /// evaluable": the line names how many sources lack cost.
    #[test]
    fn a_cost_cap_names_the_sources_without_cost() {
        for (unpriced, text) in [
            (
                0,
                "budget_max_cost 10.00: not evaluable, no source reports cost",
            ),
            (
                1,
                "budget_max_cost 10.00: not evaluable (1 source without cost)",
            ),
            (
                2,
                "budget_max_cost 10.00: not evaluable (2 sources without cost)",
            ),
        ] {
            let line = cap_line(&CapProgress::CostNotEvaluable {
                cap: 10.0,
                unpriced,
            });
            assert_eq!(line.text, text);
            assert!(!line.exceeded);
        }
    }

    /// Scenario "Cost appears only when the CLI reports it".
    #[test]
    fn cost_appears_only_when_reported() {
        let snapshot = UsageSnapshot {
            workers: vec![
                worker(
                    "feat-a",
                    "sonnet",
                    UsageReport::Known(UsageTotals {
                        input: 10,
                        output: 1,
                        cost: Some(1.20),
                        ..UsageTotals::default()
                    }),
                ),
                worker("feat-b", "sonnet", known(10, 1)),
            ],
            invocations: Vec::new(),
        };
        let p = panel(&snapshot, Caps::default());
        assert_eq!(row(&p, "feat-a").cost, "1.20");
        assert_eq!(row(&p, "feat-b").cost, "\u{2014}");
        assert_eq!(
            row(&p, "total (known usage)").cost,
            "1.20+",
            "partial: feat-b reports no cost"
        );
    }

    /// Scenarios "Workers, tiers and totals", "Orchestrator invocations have
    /// their own row", "Unknown usage is not counted as zero" and "Unknown
    /// invocations are counted in the total row".
    #[test]
    fn tiers_orchestrator_and_unknown_rows() {
        let snapshot = UsageSnapshot {
            workers: vec![
                worker("feat-c", "opus", known(200, 40)),
                worker("feat-a", "sonnet", known(100, 20)),
                worker("feat-b", "sonnet", known(50, 10)),
                worker(
                    "feat-g",
                    "my-agent",
                    UsageReport::Unknown("my-agent reports no usage git-paw can read".into()),
                ),
            ],
            invocations: vec![
                known(30, 5),
                known(10, 5),
                UsageReport::Unknown("claude session has no git-paw-assigned id".into()),
            ],
        };
        let p = panel(&snapshot, Caps::default());
        let labels: Vec<&str> = p.workers.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(labels, ["feat-a", "feat-b", "feat-c", "feat-g"], "sorted");
        let g = row(&p, "feat-g");
        assert_eq!(g.figures[0], "unknown");
        assert!(g.note.contains("my-agent"), "{g:?}");
        assert_eq!(row(&p, "tier sonnet").figures[0], "150");
        assert_eq!(row(&p, "tier sonnet").figures[3], "30");
        assert_eq!(row(&p, "tier opus").figures[0], "200");
        let orchestrator = row(&p, "orchestrator (3)");
        assert_eq!(
            (&orchestrator.figures[0], &orchestrator.figures[3]),
            (&"40".to_string(), &"10".to_string())
        );
        let total = row(&p, "total (known usage)");
        assert_eq!(
            (&total.figures[0][..], &total.figures[3][..]),
            ("390", "80")
        );
        assert!(
            total
                .note
                .contains("1 worker, 1 invocation with unknown usage"),
            "{total:?}"
        );
    }

    /// Scenarios "Figures show their age" and "Usage loads after the first
    /// read".
    #[test]
    fn age_line_shows_loading_then_age() {
        assert_eq!(age_line(None), "usage loading\u{2026}");
        assert_eq!(age_line(Some(Duration::from_secs(4))), "usage read 4s ago");
    }
}
