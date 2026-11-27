//! Attributed usage, aggregated: the per-tier subtotals, the orchestrator's
//! headless invocations, the known total with its unknown counts, and the
//! progress against the budget caps.
//!
//! Pure: it takes usage reports already read and returns figures, so
//! `git paw status --json`, the dashboard's usage panel and the drive loop's
//! exit summary add the same numbers the same way. Unknown usage is never
//! counted as zero.

use std::collections::BTreeMap;

use crate::agent_cli::{UsageReport, UsageTotals};

/// One worker's report: its agent id, the CLI id it was launched with (its
/// tier) and what that CLI reported.
#[derive(Debug, Clone, PartialEq)]
pub struct WorkerReport {
    /// The worker's agent id.
    pub agent_id: String,
    /// The `[clis.*]` id the worker runs: its tier.
    pub tier: String,
    /// What its CLI reported.
    pub report: UsageReport,
}

/// The known figures of one group of sessions and how many are unknown.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GroupTotals {
    /// How many sessions the group holds.
    pub sessions: usize,
    /// The sum of the known figures. Its `cost` is set only when every known
    /// session reported one.
    pub known: UsageTotals,
    /// The sum of the costs the known sessions reported, when any did. A
    /// display figure only: with any known session not reporting cost it is
    /// partial, so no cap is judged on it.
    pub reported_cost: Option<f64>,
    /// How many sessions' usage is known.
    pub known_sessions: usize,
    /// How many of the known sessions reported no cost.
    pub unpriced: usize,
    /// How many sessions' usage is unknown.
    pub unknown: usize,
}

impl GroupTotals {
    fn of<'a>(reports: impl IntoIterator<Item = &'a UsageReport>) -> Self {
        let mut known = Vec::new();
        let mut out = Self::default();
        for report in reports {
            out.sessions += 1;
            match report.known() {
                Some(t) => known.push(*t),
                None => out.unknown += 1,
            }
        }
        out.known_sessions = known.len();
        out.unpriced = known.iter().filter(|t| t.cost.is_none()).count();
        out.known = UsageTotals::sum(&known);
        out.reported_cost = known
            .iter()
            .filter_map(|t| t.cost)
            .fold(None, |acc, c| Some(acc.unwrap_or(0.0) + c));
        out
    }

    fn plus(&self, other: &Self) -> Self {
        // A group with nothing known has no cost to contribute, so it must
        // not turn the complete cost into "not every source reported one".
        let known = UsageTotals::sum(
            [self, other]
                .into_iter()
                .filter(|g| g.known_sessions > 0)
                .map(|g| &g.known),
        );
        Self {
            sessions: self.sessions + other.sessions,
            known,
            reported_cost: match (self.reported_cost, other.reported_cost) {
                (Some(a), Some(b)) => Some(a + b),
                (a, b) => a.or(b),
            },
            known_sessions: self.known_sessions + other.known_sessions,
            unpriced: self.unpriced + other.unpriced,
            unknown: self.unknown + other.unknown,
        }
    }

    /// The cache-read share of the known token total, in whole percent;
    /// `None` when no token is known.
    #[must_use]
    pub fn cache_read_percent(&self) -> Option<u64> {
        let tokens = self.known.tokens();
        (tokens > 0).then(|| {
            u64::try_from(u128::from(self.known.cache_read) * 100 / u128::from(tokens))
                .unwrap_or(100)
        })
    }
}

/// The session's usage, aggregated.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Aggregate {
    /// Known figures per tier, keyed by tier.
    pub tiers: BTreeMap<String, GroupTotals>,
    /// Every worker.
    pub workers: GroupTotals,
    /// The orchestrator's recorded headless invocations.
    pub orchestrator: GroupTotals,
    /// Workers and invocations together.
    pub total: GroupTotals,
}

/// Aggregates the workers' reports and the orchestrator invocations' reports.
#[must_use]
pub fn aggregate(workers: &[WorkerReport], invocations: &[UsageReport]) -> Aggregate {
    let mut by_tier: BTreeMap<String, Vec<&UsageReport>> = BTreeMap::new();
    for w in workers {
        by_tier.entry(w.tier.clone()).or_default().push(&w.report);
    }
    let tiers = by_tier
        .into_iter()
        .map(|(tier, reports)| (tier, GroupTotals::of(reports)))
        .collect();
    let worker_totals = GroupTotals::of(workers.iter().map(|w| &w.report));
    let orchestrator = GroupTotals::of(invocations);
    let total = worker_totals.plus(&orchestrator);
    Aggregate {
        tiers,
        workers: worker_totals,
        orchestrator,
        total,
    }
}

/// The configured budget caps.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Caps {
    /// `budget_max_tokens`.
    pub max_tokens: Option<u64>,
    /// `budget_max_cost`.
    pub max_cost: Option<f64>,
}

/// Progress against one budget cap.
#[derive(Debug, Clone, PartialEq)]
pub enum CapProgress {
    /// `budget_max_tokens`: input, output, cache-read and cache-write
    /// tokens, as the cap counts them.
    Tokens {
        /// Known tokens.
        used: u64,
        /// The cap.
        cap: u64,
        /// `used / cap`, in whole percent.
        percent: u64,
        /// At or above 100%.
        exceeded: bool,
    },
    /// `budget_max_cost` with every known source reporting cost.
    Cost {
        /// The reported cost.
        used: f64,
        /// The cap.
        cap: f64,
        /// `used / cap`, in whole percent.
        percent: u64,
        /// At or above 100%.
        exceeded: bool,
    },
    /// `budget_max_cost` when some known source reports no cost, or none is
    /// known: a partial sum is never compared with the cap, as the drive
    /// loop never compares one.
    CostNotEvaluable {
        /// The cap.
        cap: f64,
        /// How many known sources report no cost.
        unpriced: usize,
    },
}

/// Progress against each configured cap, tokens first; empty with no cap.
#[must_use]
pub fn cap_progress(total: &GroupTotals, caps: Caps) -> Vec<CapProgress> {
    let mut out = Vec::new();
    if let Some(cap) = caps.max_tokens {
        let used = total.known.tokens();
        let percent = if cap == 0 {
            100
        } else {
            u64::try_from(u128::from(used) * 100 / u128::from(cap)).unwrap_or(u64::MAX)
        };
        out.push(CapProgress::Tokens {
            used,
            cap,
            percent,
            exceeded: used >= cap,
        });
    }
    if let Some(cap) = caps.max_cost {
        let complete = (total.known_sessions > 0 && total.unpriced == 0)
            .then_some(total.known.cost)
            .flatten();
        out.push(match complete {
            Some(used) => {
                let ratio = if cap > 0.0 { used / cap * 100.0 } else { 100.0 };
                // Truncation is intended: a whole percent, floored.
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let percent = ratio.max(0.0).floor() as u64;
                CapProgress::Cost {
                    used,
                    cap,
                    percent,
                    exceeded: used >= cap,
                }
            }
            None => CapProgress::CostNotEvaluable {
                cap,
                unpriced: total.unpriced,
            },
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known(input: u64, output: u64) -> UsageReport {
        UsageReport::Known(UsageTotals {
            input,
            output,
            ..UsageTotals::default()
        })
    }

    fn with_cost(input: u64, output: u64, cost: f64) -> UsageReport {
        UsageReport::Known(UsageTotals {
            input,
            output,
            cost: Some(cost),
            ..UsageTotals::default()
        })
    }

    fn unknown() -> UsageReport {
        UsageReport::Unknown("generic reports no usage git-paw can read".to_string())
    }

    fn worker(agent_id: &str, tier: &str, report: UsageReport) -> WorkerReport {
        WorkerReport {
            agent_id: agent_id.to_string(),
            tier: tier.to_string(),
            report,
        }
    }

    /// Scenario "Workers, tiers and totals".
    #[test]
    fn tiers_subtotal_their_workers_and_the_total_adds_them() {
        let agg = aggregate(
            &[
                worker("feat-a", "sonnet", known(100, 20)),
                worker("feat-b", "sonnet", known(50, 10)),
                worker("feat-c", "opus", known(200, 40)),
            ],
            &[],
        );
        let tier = |t: &str| {
            let k = agg.tiers[t].known;
            (k.input, k.output)
        };
        assert_eq!(tier("sonnet"), (150, 30));
        assert_eq!(tier("opus"), (200, 40));
        assert_eq!((agg.total.known.input, agg.total.known.output), (350, 70));
        assert_eq!(agg.orchestrator, GroupTotals::default());
    }

    /// Scenarios "Orchestrator invocations have their own row" and "Recorded
    /// invocations are summed": counted apart from the workers, added to the
    /// total.
    #[test]
    fn invocations_are_summed_apart_from_the_workers() {
        let agg = aggregate(
            &[worker("feat-a", "sonnet", known(100, 20))],
            &[known(30, 5), known(10, 5)],
        );
        assert_eq!(agg.orchestrator.sessions, 2);
        assert_eq!(
            (agg.orchestrator.known.input, agg.orchestrator.known.output),
            (40, 10)
        );
        assert_eq!(
            (agg.workers.known.input, agg.workers.known.output),
            (100, 20)
        );
        assert_eq!((agg.total.known.input, agg.total.known.output), (140, 30));
    }

    /// Scenarios "Unknown usage is not counted as zero" and "Unknown
    /// invocations are counted in the total row".
    #[test]
    fn unknown_usage_is_counted_not_summed() {
        let agg = aggregate(
            &[
                worker("feat-a", "sonnet", known(100, 20)),
                worker("feat-g", "generic", unknown()),
            ],
            &[unknown()],
        );
        assert_eq!((agg.total.known.input, agg.total.known.output), (100, 20));
        assert_eq!(agg.workers.unknown, 1);
        assert_eq!(agg.orchestrator.unknown, 1);
        assert_eq!(agg.total.unknown, 2);
        assert_eq!(agg.tiers["generic"].known_sessions, 0);
    }

    /// Scenario "Cost appears only when the CLI reports it": the reported
    /// cost is summed even when another source reports none.
    #[test]
    fn reported_cost_sums_the_sources_that_report_one() {
        let agg = aggregate(
            &[
                worker("feat-a", "sonnet", with_cost(10, 1, 1.20)),
                worker("feat-b", "sonnet", known(10, 1)),
            ],
            &[],
        );
        assert_eq!(agg.total.reported_cost, Some(1.20));
        assert_eq!(
            agg.total.known.cost, None,
            "the complete cost needs every source"
        );
    }

    /// Scenario "Cache reads are shown apart from fresh tokens": the share of
    /// the known token total.
    #[test]
    fn cache_read_share_is_a_whole_percent_of_known_tokens() {
        let report = UsageReport::Known(UsageTotals {
            input: 2_000,
            output: 2_000,
            cache_read: 990_000,
            cache_write: 6_000,
            ..UsageTotals::default()
        });
        let agg = aggregate(&[worker("feat-a", "sonnet", report)], &[]);
        assert_eq!(agg.total.cache_read_percent(), Some(99));
        assert_eq!(GroupTotals::default().cache_read_percent(), None);
    }

    /// Scenario "A cost cap with a source that reports no cost is not
    /// evaluable": a Claude worker at 12.00 and a worker reporting no cost,
    /// cap 10 — the partial 12.00 is never shown as exceeded.
    #[test]
    fn a_partial_cost_is_never_compared_with_the_cap() {
        let agg = aggregate(
            &[
                worker("feat-a", "claude", with_cost(10, 1, 12.0)),
                worker("feat-b", "codex", known(10, 1)),
            ],
            &[],
        );
        let caps = Caps {
            max_tokens: None,
            max_cost: Some(10.0),
        };
        assert_eq!(
            cap_progress(&agg.total, caps),
            [CapProgress::CostNotEvaluable {
                cap: 10.0,
                unpriced: 1
            }]
        );
    }

    /// Scenarios "Progress against the token cap", "A cost cap without a
    /// cost source is not evaluable" and "No cap, no progress line".
    #[test]
    fn cap_progress_per_configured_cap() {
        let tokens = |input, output, cache_read, cache_write| GroupTotals {
            known: UsageTotals {
                input,
                output,
                cache_read,
                cache_write,
                ..UsageTotals::default()
            },
            known_sessions: 1,
            sessions: 1,
            ..GroupTotals::default()
        };
        let token_cap = Caps {
            max_tokens: Some(1000),
            max_cost: None,
        };
        assert_eq!(
            cap_progress(&tokens(100, 50, 400, 50), token_cap),
            [CapProgress::Tokens {
                used: 600,
                cap: 1000,
                percent: 60,
                exceeded: false
            }]
        );
        assert_eq!(
            cap_progress(&tokens(1000, 100, 0, 0), token_cap),
            [CapProgress::Tokens {
                used: 1100,
                cap: 1000,
                percent: 110,
                exceeded: true
            }]
        );
        assert_eq!(
            cap_progress(&tokens(1000, 0, 0, 0), token_cap),
            [CapProgress::Tokens {
                used: 1000,
                cap: 1000,
                percent: 100,
                exceeded: true
            }],
            "exceeded at 100%"
        );
        let cost_cap = Caps {
            max_tokens: None,
            max_cost: Some(25.0),
        };
        assert_eq!(
            cap_progress(&tokens(1, 1, 0, 0), cost_cap),
            [CapProgress::CostNotEvaluable {
                cap: 25.0,
                unpriced: 0
            }]
        );
        let mut costed = tokens(1, 1, 0, 0);
        costed.known.cost = Some(30.0);
        costed.reported_cost = Some(30.0);
        assert_eq!(
            cap_progress(&costed, cost_cap),
            [CapProgress::Cost {
                used: 30.0,
                cap: 25.0,
                percent: 120,
                exceeded: true
            }]
        );
        assert!(cap_progress(&tokens(1, 1, 0, 0), Caps::default()).is_empty());
    }
}
