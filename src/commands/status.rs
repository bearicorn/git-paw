//! `git paw status` — shows session state for the current repo (human or
//! `--json`).

use std::collections::BTreeMap;

use crate::agent_cli::{CliProfile, UsageReport, UsageTotals};
use crate::broker;
use crate::domain::SessionName;
use crate::error::PawError;
use crate::output::{
    self, AgentStateOutput, BrokerOutput, NoSessionOutput, OrchestratorUsageOutput,
    ProfileUsageOutput, StatusOutput, StatusWorktree, UsageOutput, UsageTotalOutput,
};
use crate::session;
use crate::terminal::TerminalBackend;
use crate::terminal::tmux::TmuxBackend;
use crate::tmux;

use super::helpers::BROKER_SERVICE;
use super::{CommandContext, Output};

/// Options for [`status`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StatusOptions {
    /// Render the machine-readable JSON body instead of the human report.
    pub json: bool,
}

/// What [`status`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StatusOutcome {
    /// The repository has no session.
    NoSession,
    /// The session's state, as reported.
    Session {
        /// The session.
        session_name: String,
        /// Its displayed status.
        status: session::DisplayStatus,
        /// Whether its terminal session exists.
        terminal_alive: bool,
    },
}

/// Builds the `--json` body.
///
/// `wave` is set only when the session's own broker answered (see
/// [`status`]), so it is `null` otherwise rather than a zeroed object a
/// script could mistake for "idle since the epoch".
// Each argument is one independent fact the probe in `status` gathered.
#[allow(clippy::too_many_arguments)]
fn status_json(
    ctx: &CommandContext,
    existing: &session::Session,
    display: session::DisplayStatus,
    terminal_alive: bool,
    broker: Option<BrokerOutput>,
    wave: Option<broker::WaveStatus>,
    agents: &[Option<AgentStateOutput>],
    out: &mut dyn Output,
) -> StatusOutput {
    let usage = &worker_usage(ctx, existing, out);
    let worktrees = existing
        .worktrees
        .iter()
        .zip(usage)
        .zip(agents)
        .map(|((e, usage), agent)| StatusWorktree {
            branch: e.branch.clone(),
            cli: e.cli.clone(),
            profile: e.profile.clone(),
            worktree_path: e.worktree_path.as_path().to_path_buf(),
            cli_session_id: e.cli_session_id.clone(),
            usage: usage.known().map(usage_json),
            agent: agent.clone(),
        })
        .collect();
    let workers: Vec<crate::usage::WorkerReport> = existing
        .worktrees
        .iter()
        .zip(usage)
        .map(|(e, report)| crate::usage::WorkerReport {
            agent_id: e.branch.clone(),
            tier: e.cli.clone(),
            report: report.clone(),
        })
        .collect();
    let invocations = invocation_usage(ctx, existing, out);
    let aggregate = crate::usage::aggregate(&workers, &invocations);
    // `tokens` uses the same formula as `budget_max_tokens`
    // (`UsageTotals::tokens`), over current workers only.
    let usage_total = UsageTotalOutput {
        usage: usage_json(&aggregate.workers.known),
        tokens: aggregate.workers.known.tokens(),
        unknown_workers: aggregate.workers.unknown,
    };
    let orchestrator_usage = orchestrator_usage_json(&aggregate.orchestrator);
    StatusOutput {
        schema_version: output::SCHEMA_VERSION,
        session: existing.session_name.to_string(),
        status: display.as_str(),
        terminal_alive,
        broker,
        worktrees,
        usage_total,
        orchestrator_usage,
        usage_by_profile: usage_by_profile(ctx, existing, usage, out),
        wave,
    }
}

/// One profile's share of `usage_by_profile`.
#[derive(Default)]
struct ProfileUsage {
    kind: &'static str,
    workers: usize,
    delegate_runs: usize,
    known: Vec<UsageTotals>,
    unknown: usize,
}

impl ProfileUsage {
    fn add(&mut self, report: &UsageReport) {
        match report.known() {
            Some(t) => self.known.push(*t),
            None => self.unknown += 1,
        }
    }
}

/// `usage_by_profile`: workers grouped by their recorded profile, and the
/// delegate runs of the run ledger that started at or after the session's
/// creation, resolved through each run's CLI usage facet at the repository
/// root. Workers without a profile do not appear; `usage_total` is
/// unaffected.
fn usage_by_profile(
    ctx: &CommandContext,
    existing: &session::Session,
    worker_usage: &[UsageReport],
    out: &mut dyn Output,
) -> BTreeMap<String, ProfileUsageOutput> {
    let config = ctx.config(out).ok();
    let kind_of = |name: &str, fallback: &'static str| {
        config
            .and_then(|c| c.profile(name))
            .map_or(fallback, |p| p.kind.as_str())
    };
    let mut by: BTreeMap<String, ProfileUsage> = BTreeMap::new();
    for (entry, report) in existing.worktrees.iter().zip(worker_usage) {
        let Some(profile) = &entry.profile else {
            continue;
        };
        let acc = by.entry(profile.clone()).or_default();
        acc.kind = kind_of(profile, "worker");
        acc.workers += 1;
        acc.add(report);
    }
    let since = existing
        .created_at
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default();
    let clis = config.map(|c| c.clis.clone()).unwrap_or_default();
    for run in crate::delegate::read_ledger(&existing.repo_path) {
        if run.started_at < since {
            continue;
        }
        let report = CliProfile::resolve(&run.cli, &clis)
            .usage(run.session_id.as_deref(), &existing.repo_path);
        let acc = by.entry(run.profile.clone()).or_default();
        acc.kind = kind_of(&run.profile, "delegate");
        acc.delegate_runs += 1;
        acc.add(&report);
    }
    by.into_iter()
        .map(|(name, acc)| {
            let usage = (!acc.known.is_empty()).then(|| usage_json(&UsageTotals::sum(&acc.known)));
            (
                name,
                ProfileUsageOutput {
                    kind: acc.kind,
                    workers: acc.workers,
                    delegate_runs: acc.delegate_runs,
                    usage,
                    unknown: acc.unknown,
                },
            )
        })
        .collect()
}

fn usage_json(t: &UsageTotals) -> UsageOutput {
    UsageOutput {
        input_tokens: t.input,
        output_tokens: t.output,
        cache_read_tokens: t.cache_read,
        cache_write_tokens: t.cache_write,
        cost: t.cost,
    }
}

/// Read only for `--json`. An unreadable config resolves every CLI without
/// its entry.
fn worker_usage(
    ctx: &CommandContext,
    existing: &session::Session,
    out: &mut dyn Output,
) -> Vec<UsageReport> {
    let clis = ctx.config(out).map(|c| c.clis.clone()).unwrap_or_default();
    existing
        .worktrees
        .iter()
        .map(|e| {
            CliProfile::resolve(&e.cli, &clis)
                .usage(e.cli_session_id.as_deref(), e.worktree_path.as_path())
        })
        .collect()
}

/// `orchestrator_usage`: `None` with no recorded invocation. Its `cost` is
/// the complete cost only, `null` unless every known invocation reported
/// one, as `usage_total.cost` is.
fn orchestrator_usage_json(o: &crate::usage::GroupTotals) -> Option<OrchestratorUsageOutput> {
    (o.sessions > 0).then(|| OrchestratorUsageOutput {
        invocations: o.sessions,
        usage: usage_json(&o.known),
        tokens: o.known.tokens(),
        unknown_invocations: o.unknown,
    })
}

/// The usage of each headless orchestrator invocation the session recorded,
/// read through its CLI's usage facet at the repository root. One without a
/// CLI session id is unknown.
fn invocation_usage(
    ctx: &CommandContext,
    existing: &session::Session,
    out: &mut dyn Output,
) -> Vec<UsageReport> {
    let clis = ctx.config(out).map(|c| c.clis.clone()).unwrap_or_default();
    existing
        .orchestrator_invocations
        .iter()
        .map(|inv| {
            CliProfile::resolve(&inv.cli, &clis)
                .usage(inv.cli_session_id.as_deref(), &existing.repo_path)
        })
        .collect()
}

/// Each worktree's agent state: the broker's `/status` row for its agent id
/// joined with the pane its worktree owns. All `None` when the broker did
/// not answer; `None` for an agent the broker has no record of.
fn join_agent_states(
    worktrees: &[session::WorktreeEntry],
    agents: Option<&[broker::wire::AgentStatus]>,
    pane_paths: &[(usize, String)],
) -> Vec<Option<AgentStateOutput>> {
    worktrees
        .iter()
        .map(|entry| {
            let id = crate::domain::BranchName::new(&entry.branch)
                .agent_id()
                .into_string();
            let agent = agents?.iter().find(|a| a.agent_id == id)?;
            Some(AgentStateOutput {
                status: agent.status.clone(),
                phase: agent.phase.clone().filter(|p| !p.trim().is_empty()),
                last_seen_seconds: agent.last_seen_seconds,
                pane_index: crate::coordination::inventory::match_pane(&id, pane_paths),
            })
        })
        .collect()
}

/// [`join_agent_states`] against the live panes; the terminal is read only
/// when the broker answered.
fn live_agent_states(
    existing: &session::Session,
    broker_status: Option<&broker::wire::StatusResponse>,
    terminal_alive: bool,
) -> Vec<Option<AgentStateOutput>> {
    let panes = if broker_status.is_some() && terminal_alive {
        pane_paths(&existing.session_name)
    } else {
        Vec::new()
    };
    join_agent_states(
        &existing.worktrees,
        broker_status.map(|st| st.agents.as_slice()),
        &panes,
    )
}

/// The `(pane index, owning directory)` of every surface in the session's
/// terminal; empty when they cannot be listed.
fn pane_paths(session_name: &SessionName) -> Vec<(usize, String)> {
    use crate::terminal::TerminalBackend as _;
    crate::terminal::tmux::TmuxBackend::new()
        .list_surfaces(session_name)
        .unwrap_or_default()
        .iter()
        .filter_map(|s| Some((s.position, s.owner.as_ref()?.to_string_lossy().into_owned())))
        .collect()
}

/// ` — <phase or status>, <age>, pane <n>` for a worktree line.
fn agent_suffix(agent: &AgentStateOutput) -> String {
    let what = agent.phase.as_deref().unwrap_or(&agent.status);
    let age = crate::dashboard::format_age(std::time::Duration::from_secs(agent.last_seen_seconds));
    let pane = agent
        .pane_index
        .map_or_else(|| "pane ?".to_string(), |p| format!("pane {p}"));
    format!(" \u{2014} {what}, {age}, {pane}")
}

/// What `git paw status` knows about the session's broker: the
/// repository-scoped probe verdict, whether the session's broker host is
/// alive, and — from this repository's own broker — its `/status` answer.
struct BrokerView {
    probe: broker::ProbeResult,
    host_alive: bool,
    status: Option<broker::wire::StatusResponse>,
}

/// Formats an uptime for the `Broker:` line: `45s`, `12m`, `3h5m`.
fn uptime_human(seconds: u64) -> String {
    broker::WaveStatus {
        last_progress_unix_secs: 0,
        idle_seconds: seconds,
        stall_threshold_seconds: 0,
        stalled: false,
        last_activity_unix_secs: None,
        busy_agents: Vec::new(),
    }
    .idle_human()
}

/// The broker URL `status` queries for `existing`: its recorded address,
/// else — when the config enables the broker — the address an older receipt
/// without one implies (the pinned port, else 9119). `None` when the session
/// recorded no broker and the config does not enable one.
fn broker_endpoint(
    existing: &session::Session,
    broker: Option<&crate::config::BrokerConfig>,
    repo_root: &std::path::Path,
) -> Option<String> {
    let recorded = existing.broker_port.is_some() && existing.broker_bind.is_some();
    let enabled = broker.is_some_and(|b| b.enabled);
    (recorded || enabled).then(|| {
        let default = crate::config::BrokerConfig::default();
        session::effective_broker_of(broker.unwrap_or(&default), repo_root, Some(existing)).url()
    })
}

/// What the broker probe says about the session's broker.
///
/// The broker is running only when the probe finds this repository's broker
/// AND the session's broker host is alive: a process still answering on the
/// port after `git paw stop` is a leftover, not this session's broker
/// (PP-27). A broker serving a *different* repository is foreign.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BrokerState {
    Running,
    Leftover,
    Foreign,
    Paused,
    NotResponding,
}

impl BrokerState {
    fn of(view: &BrokerView, display: session::DisplayStatus) -> Self {
        match &view.probe {
            broker::ProbeResult::LiveBroker if view.host_alive => Self::Running,
            broker::ProbeResult::LiveBroker => Self::Leftover,
            broker::ProbeResult::OtherRepoBroker { .. } => Self::Foreign,
            _ if display == session::DisplayStatus::Paused => Self::Paused,
            _ => Self::NotResponding,
        }
    }

    /// The `--json` `broker.state` value. A leftover is not this session's
    /// broker, so to a script the session's broker is not responding.
    fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Foreign => "foreign",
            Self::Paused => "paused",
            Self::Leftover | Self::NotResponding => "not_responding",
        }
    }
}

/// The `Broker:` line for `url`.
fn broker_line(url: &str, view: &BrokerView, display: session::DisplayStatus) -> String {
    match BrokerState::of(view, display) {
        BrokerState::Running => {
            let detail = view.status.as_ref().map_or_else(String::new, |st| {
                format!(
                    ", {} agents, up {}",
                    st.agents.len(),
                    uptime_human(st.uptime_seconds)
                )
            });
            format!("Broker:  {url} (running{detail})")
        }
        BrokerState::Leftover => format!(
            "Broker:  {url} (leftover broker answering with no live session host \u{2014} \
             not this session's broker)"
        ),
        BrokerState::Foreign => {
            format!("Broker:  {url} (held by another repository's git-paw broker)")
        }
        BrokerState::Paused => {
            format!("Broker:  {url} (paused \u{2014} run 'git paw start' to resume)")
        }
        BrokerState::NotResponding => format!("Broker:  {url} (not responding)"),
    }
}

/// Prints the `Broker:` line for `url`, plus the stalled-wave line when the
/// session's own broker reports the wave stalled.
fn print_broker_block(
    url: &str,
    view: &BrokerView,
    display: session::DisplayStatus,
    wave: Option<broker::WaveStatus>,
    out: &mut dyn Output,
) {
    out.line(&broker_line(url, view, display));
    // A roster of `working` agents can hide a wave that has not moved in
    // days, so say so explicitly rather than leaving the reader to infer it
    // from per-agent rows.
    if let Some(wave) = wave
        && wave.stalled
    {
        out.line(&format!(
            "  \u{21b3} wave stalled \u{2014} no progress for {}",
            wave.idle_human()
        ));
    }
    out.line("");
}

/// Whether the session's broker host is alive: its `broker` service surface
/// is, or — for a session started before the host split, which has no such
/// surface — its terminal session is. Either way a dead terminal session
/// means no live host.
fn broker_host_alive(session_name: &SessionName, terminal_alive: bool) -> bool {
    let backend = TmuxBackend::new();
    backend
        .service_alive(&backend.service(session_name, BROKER_SERVICE))
        .unwrap_or(false)
        || terminal_alive
}

/// The `Session:`, `Status:` and `Tmux:` lines, with their hints.
fn print_session_header(
    session_name: &SessionName,
    display: session::DisplayStatus,
    liveness: tmux::SessionLiveness,
    terminal_alive: bool,
    out: &mut dyn Output,
) {
    out.line(&format!("Session: {session_name}"));
    out.line(&format!("Status:  {} {display}", display.icon()));
    match display {
        session::DisplayStatus::Paused => {
            out.line("  \u{21b3} run 'git paw start' to resume");
        }
        session::DisplayStatus::Stale => {
            out.line(
                "  \u{21b3} tmux session no longer exists — run 'git paw start' to \
                 recover it on its existing worktrees, or 'git paw purge --stale' to clear it \
                 (it skips uncommitted work unless --force)",
            );
        }
        _ => {}
    }
    if matches!(liveness, tmux::SessionLiveness::AgentsExited) {
        out.line("  \u{21b3} agent panes exited — run 'git paw start' to recover them");
    }
    out.line(&format!(
        "Tmux:    {}",
        if terminal_alive {
            "running"
        } else {
            "not running"
        }
    ));
    out.line("");
}

/// Shows session state for the repository.
///
/// # Errors
///
/// Returns an error when the session state cannot be read.
pub fn status(
    ctx: &CommandContext,
    opts: StatusOptions,
    out: &mut dyn Output,
) -> Result<StatusOutcome, PawError> {
    let json = opts.json;
    let Some(existing) = session::find_session_for_repo(ctx.repo_root())? else {
        if json {
            output::print_json(
                out,
                &NoSessionOutput {
                    schema_version: output::SCHEMA_VERSION,
                    session: None,
                },
                false,
            )?;
        } else {
            out.line("No session for this repo.");
        }
        return Ok(StatusOutcome::NoSession);
    };

    // Liveness probe (spec: "Liveness probe is cheap"). The probe
    // distinguishes a genuinely-absent tmux session (Stale) from a probe
    // that could not run at all (Indeterminate → never reports stale), and
    // additionally requires a live agent-pane CLI process once past the
    // launch grace period (GP-03c) — a session whose panes all reverted to a
    // bare shell reports AgentsExited, so it displays as stopped rather than
    // healthy even though the tmux session object still exists. Its tmux
    // session IS still running, so it counts as running below, and only an
    // absent tmux session (Stale) yields the stale display.
    let liveness = existing.reconcile_liveness(tmux::session_liveness_for(
        existing.session_name.as_str(),
        existing.created_at,
        existing.agent_pane_offset(),
    ));
    let display = session::DisplayStatus::from_receipt(&existing.status, liveness);
    let terminal_alive = matches!(
        liveness,
        tmux::SessionLiveness::Alive | tmux::SessionLiveness::AgentsExited
    );

    // Probe the recorded broker port ONCE, with this repository's identity,
    // and reuse the verdict for both the wave read and the human `Broker:`
    // line below.
    //
    // The identity check is not optional here: the default port is shared
    // across repositories, so a neighbouring repository's live broker can be
    // holding it. Reading its wave would attribute *its* progress to *this*
    // session — printing a stalled-wave line, or hiding one, on the strength
    // of an unrelated repository's agents. Probing once also keeps
    // `--json` from paying a second round-trip it never paid before.
    let broker_config = ctx.config(out).map(|c| c.broker.clone()).ok();
    let broker_endpoint = broker_endpoint(&existing, broker_config.as_ref(), ctx.repo_root());
    let broker_probe = broker_endpoint
        .as_deref()
        .map(|url| broker::probe_broker_for_repo(url, &existing.repo_path));

    // `/status` (agents, uptime, wave) is only read from a broker that has
    // confirmed it serves THIS repository.
    let broker_status = match (&broker_endpoint, &broker_probe) {
        (Some(url), Some(broker::ProbeResult::LiveBroker)) => {
            broker::client::BrokerClient::new(url.as_str())
                .status()
                .ok()
        }
        _ => None,
    };

    // Wave staleness: whether *anything* in the session has progressed
    // recently. A broker that predates the field yields `None`, and nothing
    // extra is shown.
    let wave = broker_status.as_ref().and_then(|st| st.wave.clone());

    let agents = live_agent_states(&existing, broker_status.as_ref(), terminal_alive);

    let broker = broker_endpoint.zip(broker_probe).map(|(url, probe)| {
        let view = BrokerView {
            probe,
            host_alive: broker_host_alive(&existing.session_name, terminal_alive),
            status: broker_status,
        };
        (url, view)
    });

    if json {
        let broker = broker.as_ref().map(|(url, view)| BrokerOutput {
            url: url.clone(),
            state: BrokerState::of(view, display).as_str(),
        });
        let doc = status_json(
            ctx,
            &existing,
            display,
            terminal_alive,
            broker,
            wave,
            &agents,
            out,
        );
        output::print_json(out, &doc, false)?;
        return Ok(StatusOutcome::Session {
            session_name: existing.session_name.into_string(),
            status: display,
            terminal_alive,
        });
    }

    print_session_header(
        &existing.session_name,
        display,
        liveness,
        terminal_alive,
        out,
    );

    if let Some((url, view)) = &broker {
        print_broker_block(url, view, display, wave, out);
    }

    if existing.worktrees.is_empty() {
        out.line("  (no worktrees)");
    } else {
        for (entry, agent) in existing.worktrees.iter().zip(&agents) {
            out.line(&format!(
                "  {} \u{2192} {} ({}){}",
                entry.branch,
                entry.cli,
                entry.worktree_path.display(),
                agent.as_ref().map(agent_suffix).unwrap_or_default()
            ));
        }
    }

    Ok(StatusOutcome::Session {
        session_name: existing.session_name.into_string(),
        status: display,
        terminal_alive,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worktree(branch: &str, cli: &str, profile: Option<&str>) -> session::WorktreeEntry {
        session::WorktreeEntry {
            branch: branch.to_string(),
            worktree_path: crate::domain::WorktreePath::new(std::path::PathBuf::from(format!(
                "/nonexistent/{branch}"
            ))),
            cli: cli.to_string(),
            profile: profile.map(str::to_string),
            branch_created: false,
            base_branch: None,
            pending_boot_prompt: None,
            pending_entry_point: None,
            runtime_slot: None,
            cli_session_id: None,
            conversation_started: None,
            spec_id: None,
            ..crate::session::test_support::worktree_entry()
        }
    }

    /// `broker-runtime` "Status finds a stepped broker" and "A session from
    /// an older version keeps working": the recorded address wins; a receipt
    /// without one queries 9119 when the config enables an unpinned broker.
    #[test]
    fn status_queries_the_recorded_broker_else_the_legacy_port() {
        let root = std::path::Path::new("/nonexistent/repo");
        let enabled = crate::config::BrokerConfig {
            enabled: true,
            ..crate::config::BrokerConfig::default()
        };
        let mut stepped = session_with(Vec::new());
        stepped.broker_port = Some(9307);
        stepped.broker_bind = Some("127.0.0.1".to_string());
        let legacy = session_with(Vec::new());

        assert_eq!(
            broker_endpoint(&stepped, Some(&enabled), root).as_deref(),
            Some("http://127.0.0.1:9307")
        );
        assert_eq!(
            broker_endpoint(&legacy, Some(&enabled), root).as_deref(),
            Some("http://127.0.0.1:9119")
        );
        assert_eq!(broker_endpoint(&legacy, None, root), None);
    }

    fn session_with(worktrees: Vec<session::WorktreeEntry>) -> session::Session {
        session::Session {
            session_name: crate::domain::SessionName::from_recorded("paw-test".to_string()),
            repo_path: std::path::PathBuf::from("/nonexistent/repo"),
            project_name: "test".to_string(),
            created_at: std::time::SystemTime::now(),
            status: session::SessionStatus::Active,
            worktrees,
            broker_port: None,
            broker_bind: None,
            broker_log_path: None,
            mode: session::SessionMode::Bare,
            dashboard_pane: None,
            layout: None,
            broker_authority: None,
            grid: None,
            orchestrator_invocations: Vec::new(),
            ..crate::session::test_support::session()
        }
    }

    fn agent(id: &str, status: &str, phase: Option<&str>, seen: u64) -> broker::wire::AgentStatus {
        broker::wire::AgentStatus {
            agent_id: id.to_string(),
            status: status.to_string(),
            phase: phase.map(String::from),
            last_seen_seconds: seen,
            ..serde_json::from_str(r#"{"agent_id":""}"#).unwrap()
        }
    }

    /// Scenarios "A live broker adds the agent state", "JSON carries the
    /// agent object", "An agent with no phase shows its status", "An agent
    /// the broker does not know is null", "An unresolved pane is null" and
    /// "An unreachable broker leaves the lines unchanged".
    #[test]
    fn agent_state_joins_the_broker_row_with_the_owned_pane() {
        let worktrees = vec![
            worktree("feat/a", "claude", None),
            worktree("feat/b", "claude", None),
            worktree("feat/c", "claude", None),
        ];
        let agents = [
            agent("feat-a", "working", Some("running tests"), 40),
            agent("feat-c", "working", None, 5),
        ];
        let panes = vec![(1, "/repo/.git-paw/worktrees/repo-feat-a".to_string())];
        let states = join_agent_states(&worktrees, Some(&agents), &panes);

        let a = states[0].as_ref().expect("feat/a is known");
        assert_eq!(
            serde_json::to_value(a).unwrap(),
            serde_json::json!({
                "status": "working",
                "phase": "running tests",
                "last_seen_seconds": 40,
                "pane_index": 1
            })
        );
        assert_eq!(agent_suffix(a), " \u{2014} running tests, 40s ago, pane 1");
        assert!(states[1].is_none(), "the broker has no record of feat-b");
        let c = states[2].as_ref().expect("feat/c is known");
        assert_eq!(c.pane_index, None, "no pane resolves to feat-c");
        assert!(agent_suffix(c).contains("working"), "{}", agent_suffix(c));

        let unreachable = join_agent_states(&worktrees, None, &panes);
        assert!(unreachable.iter().all(Option::is_none));
    }

    /// `orchestrator_usage.cost` is the complete cost only: with one
    /// invocation reporting 12.00 and one reporting none it is `null`, and
    /// with both reporting it is their sum.
    #[test]
    fn orchestrator_cost_is_null_unless_every_invocation_reports_one() {
        let report = |cost| {
            UsageReport::Known(UsageTotals {
                input: 10,
                output: 1,
                cost,
                ..UsageTotals::default()
            })
        };
        let cost_of = |reports: &[UsageReport]| {
            let agg = crate::usage::aggregate(&[], reports);
            let out = orchestrator_usage_json(&agg.orchestrator).expect("invocations recorded");
            serde_json::to_value(out).unwrap()["cost"].clone()
        };
        assert_eq!(
            cost_of(&[report(Some(12.0)), report(None)]),
            serde_json::Value::Null
        );
        assert_eq!(
            cost_of(&[report(Some(12.0)), report(Some(3.0))]),
            serde_json::json!(15.0)
        );
        assert!(orchestrator_usage_json(&crate::usage::GroupTotals::default()).is_none());
    }

    /// Spec scenario "Status JSON carries the profile".
    #[test]
    fn status_json_carries_the_profile() {
        let ctx = CommandContext::with_config(
            std::path::PathBuf::from("/nonexistent/repo"),
            crate::config::PawConfig::default(),
        );
        let existing = session_with(vec![
            worktree("feat/a", "beta", Some("routine")),
            worktree("feat/b", "alpha", None),
        ]);
        let json = serde_json::to_value(status_json(
            &ctx,
            &existing,
            session::DisplayStatus::Active,
            false,
            None,
            None,
            &[None, None],
            &mut crate::commands::CaptureOutput::default(),
        ))
        .unwrap();
        assert_eq!(json["worktrees"][0]["profile"], "routine");
        assert_eq!(json["worktrees"][1]["profile"], serde_json::Value::Null);
        assert!(
            json["worktrees"][1]
                .as_object()
                .unwrap()
                .contains_key("profile")
        );
    }

    const URL: &str = "http://127.0.0.1:9119";

    fn status_with(agents: usize, uptime_seconds: u64) -> broker::wire::StatusResponse {
        broker::wire::StatusResponse {
            git_paw: true,
            version: "0.0.0".to_string(),
            schema_version: broker::wire::SCHEMA_VERSION,
            uptime_seconds,
            repo_root: "/repo".to_string(),
            agents: (0..agents)
                .map(|i| broker::wire::AgentStatus {
                    agent_id: format!("feat-{i}"),
                    cli: "claude".to_string(),
                    status: "working".to_string(),
                    last_seen_seconds: 0,
                    phase: None,
                    modified_files: Vec::new(),
                    ..Default::default()
                })
                .collect(),
            wave: None,
            verified_shas: std::collections::BTreeMap::new(),
            frozen: std::collections::BTreeMap::new(),
        }
    }

    /// "Status shows running broker with agents".
    #[test]
    fn a_live_host_with_three_agents_reports_running_and_the_agent_count() {
        let view = BrokerView {
            probe: broker::ProbeResult::LiveBroker,
            host_alive: true,
            status: Some(status_with(3, 125)),
        };
        let line = broker_line(URL, &view, session::DisplayStatus::Active);
        assert!(line.contains(URL), "got {line}");
        assert!(line.contains("running"), "got {line}");
        assert!(line.contains("3 agents"), "got {line}");
        assert!(line.contains("up 2m"), "got {line}");
    }

    /// "Status after stop does not report the broker running" (PP-27): a
    /// process still answering on the port with no live session host is a
    /// leftover, never this session's running broker.
    #[test]
    fn an_answering_broker_with_no_live_host_is_not_reported_running() {
        let view = BrokerView {
            probe: broker::ProbeResult::LiveBroker,
            host_alive: false,
            status: Some(status_with(3, 125)),
        };
        let line = broker_line(URL, &view, session::DisplayStatus::Stopped);
        assert!(!line.contains("(running"), "got {line}");
        assert!(line.contains("leftover"), "got {line}");
    }

    /// The same after stop when nothing answers at all.
    #[test]
    fn a_stopped_session_with_no_broker_reports_not_responding() {
        let view = BrokerView {
            probe: broker::ProbeResult::NoListener,
            host_alive: false,
            status: None,
        };
        let line = broker_line(URL, &view, session::DisplayStatus::Stopped);
        assert!(!line.contains("running"), "got {line}");
        assert!(line.contains("not responding"), "got {line}");
    }

    /// "Status shows paused session with broker offline".
    #[test]
    fn a_paused_session_reports_the_broker_paused_not_in_error_terms() {
        let view = BrokerView {
            probe: broker::ProbeResult::NoListener,
            host_alive: true,
            status: None,
        };
        let line = broker_line(URL, &view, session::DisplayStatus::Paused);
        assert!(line.contains("paused"), "got {line}");
        assert!(line.contains("git paw start"), "got {line}");
        assert!(!line.contains("not responding"), "got {line}");
    }

    /// "Status shows broker not responding for crashed active session".
    #[test]
    fn a_crashed_host_of_an_active_session_reports_not_responding() {
        let view = BrokerView {
            probe: broker::ProbeResult::NoListener,
            host_alive: false,
            status: None,
        };
        let line = broker_line(URL, &view, session::DisplayStatus::Active);
        assert!(line.contains("not responding"), "got {line}");
    }

    /// "Status reports a port held by another repository".
    #[test]
    fn another_repositorys_broker_is_never_reported_running() {
        let view = BrokerView {
            probe: broker::ProbeResult::OtherRepoBroker {
                repo_root: Some("/elsewhere".to_string()),
            },
            host_alive: true,
            status: None,
        };
        let line = broker_line(URL, &view, session::DisplayStatus::Active);
        assert!(line.contains("another repository"), "got {line}");
        assert!(!line.contains("running"), "got {line}");
    }

    #[test]
    fn usage_json_bytes_are_pinned() {
        let mut t = UsageTotals {
            input: 5,
            output: 150,
            cache_read: 2500,
            cache_write: 520,
            cost: None,
            ..Default::default()
        };
        assert_eq!(
            serde_json::to_string(&usage_json(&t)).unwrap(),
            r#"{"input_tokens":5,"output_tokens":150,"cache_read_tokens":2500,"cache_write_tokens":520,"cost":null}"#
        );
        t.cost = Some(1.25);
        assert_eq!(
            serde_json::to_string(&usage_json(&t)).unwrap(),
            r#"{"input_tokens":5,"output_tokens":150,"cache_read_tokens":2500,"cache_write_tokens":520,"cost":1.25}"#
        );
    }
}
