//! The `--json` documents (the `cli-machine-output` contract).
//!
//! Every command that takes `--json` renders one of these typed documents
//! through [`print_json`], so a schema change is a compile-visible edit rather
//! than a `json!` literal. Key order is declaration order; whitespace is not
//! part of the contract.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::Serialize;

use crate::broker::WaveStatus;
use crate::commands::Output;
use crate::config::validate::{ConfigFinding, ConfigKind};
use crate::doctor::{CheckResult, CheckStatus};
use crate::error::PawError;

/// The `schema_version` every document carries. Bumped only for an
/// incompatible change; added keys never bump it.
pub const SCHEMA_VERSION: u32 = 1;

/// Serialises `doc`, compact or pretty.
///
/// # Errors
///
/// Returns [`PawError::SessionError`] if `doc` cannot be serialised.
pub fn render_json<T: Serialize>(doc: &T, pretty: bool) -> Result<String, PawError> {
    let text = if pretty {
        serde_json::to_string_pretty(doc)
    } else {
        serde_json::to_string(doc)
    };
    text.map_err(|e| PawError::SessionError(format!("failed to serialize JSON: {e}")))
}

/// Writes `doc` as the command's one stdout document. The caller's output
/// adapter adds the trailing newline.
///
/// # Errors
///
/// Returns [`PawError::SessionError`] if `doc` cannot be serialised.
pub fn print_json<T: Serialize>(
    out: &mut dyn Output,
    doc: &T,
    pretty: bool,
) -> Result<(), PawError> {
    out.line(&render_json(doc, pretty)?);
    Ok(())
}

/// The output adapter a command runs under in JSON mode: its progress lines
/// go to stderr with its warnings, so stdout carries only the document.
pub struct ProgressToStderr<'a>(pub &'a mut dyn Output);

impl Output for ProgressToStderr<'_> {
    fn line(&mut self, text: &str) {
        self.0.warn(text);
    }

    fn warn(&mut self, text: &str) {
        self.0.warn(text);
    }
}

// ---------------------------------------------------------------------------
// status
// ---------------------------------------------------------------------------

/// `git paw status --json` when the repository has no session.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NoSessionOutput {
    /// Always [`SCHEMA_VERSION`].
    pub schema_version: u32,
    /// Always `null`.
    pub session: Option<String>,
}

/// `git paw status --json` for a session.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StatusOutput {
    /// Always [`SCHEMA_VERSION`].
    pub schema_version: u32,
    /// The session name.
    pub session: String,
    /// `active`, `paused`, `stopped` or `stale`.
    pub status: &'static str,
    /// Whether the session's terminal session exists, even when its agent
    /// CLIs have all exited.
    pub terminal_alive: bool,
    /// The session's broker, `null` when it recorded none.
    pub broker: Option<BrokerOutput>,
    /// One entry per worktree, in receipt order.
    pub worktrees: Vec<StatusWorktree>,
    /// Usage summed over the current workers.
    pub usage_total: UsageTotalOutput,
    /// The orchestrator's recorded headless invocations, `null` when the
    /// session records none. Not part of `usage_total`.
    pub orchestrator_usage: Option<OrchestratorUsageOutput>,
    /// Usage grouped by profile, keyed by profile name.
    pub usage_by_profile: BTreeMap<String, ProfileUsageOutput>,
    /// The wave state, `null` unless the session's own broker answered.
    pub wave: Option<WaveStatus>,
}

/// `broker` of [`StatusOutput`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BrokerOutput {
    /// The recorded broker URL.
    pub url: String,
    /// `running`, `paused`, `not_responding` or `foreign`.
    pub state: &'static str,
}

/// One `worktrees` entry of [`StatusOutput`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StatusWorktree {
    /// The branch.
    pub branch: String,
    /// The CLI running in it.
    pub cli: String,
    /// The recorded profile, if any.
    pub profile: Option<String>,
    /// The worktree directory.
    pub worktree_path: PathBuf,
    /// The CLI's own session id, if recorded.
    pub cli_session_id: Option<String>,
    /// The worker's usage, `null` when unknown.
    pub usage: Option<UsageOutput>,
    /// The agent's broker-reported state, `null` when the broker does not
    /// answer or has no record of the agent.
    pub agent: Option<AgentStateOutput>,
}

/// `agent` of [`StatusWorktree`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AgentStateOutput {
    /// The status the agent last published (`working`, `done`, ...).
    pub status: String,
    /// The phase it last published, `null` when none.
    pub phase: Option<String>,
    /// Seconds since the broker last heard from it.
    pub last_seen_seconds: u64,
    /// Its pane index, `null` when no pane resolves to it.
    pub pane_index: Option<usize>,
}

/// Token usage. Scripts parse it: keep the key names and order stable.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct UsageOutput {
    /// Input tokens not served from the prompt cache.
    pub input_tokens: u64,
    /// Output tokens.
    pub output_tokens: u64,
    /// Input tokens read from the prompt cache.
    pub cache_read_tokens: u64,
    /// Input tokens written to the prompt cache.
    pub cache_write_tokens: u64,
    /// The cost the CLI reported, `null` when it reported none.
    pub cost: Option<f64>,
}

/// `usage_total` of [`StatusOutput`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct UsageTotalOutput {
    /// The summed usage.
    #[serde(flatten)]
    pub usage: UsageOutput,
    /// Input, output, cache-read and cache-write tokens together.
    pub tokens: u64,
    /// Workers whose usage is unknown.
    pub unknown_workers: usize,
}

/// `orchestrator_usage` of [`StatusOutput`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct OrchestratorUsageOutput {
    /// How many invocations the session recorded.
    pub invocations: usize,
    /// Their summed known usage; `cost` is `null` unless every invocation
    /// with known usage reported one, as in `usage_total`.
    #[serde(flatten)]
    pub usage: UsageOutput,
    /// Input, output, cache-read and cache-write tokens together.
    pub tokens: u64,
    /// Invocations whose usage is unknown.
    pub unknown_invocations: usize,
}

/// One `usage_by_profile` value of [`StatusOutput`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProfileUsageOutput {
    /// The profile kind.
    pub kind: &'static str,
    /// Workers recorded with this profile.
    pub workers: usize,
    /// Delegate runs with this profile since the session started.
    pub delegate_runs: usize,
    /// Their summed known usage, `null` when none is known.
    pub usage: Option<UsageOutput>,
    /// How many of them have unknown usage.
    pub unknown: usize,
}

// ---------------------------------------------------------------------------
// approvals
// ---------------------------------------------------------------------------

/// `git paw approvals --json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ApprovalsOutput {
    /// Always [`SCHEMA_VERSION`].
    pub schema_version: u32,
    /// The session reported on.
    pub session: String,
    /// The approved patterns, most frequent first.
    pub approvals: Vec<ApprovalEntry>,
}

/// One `approvals` entry of [`ApprovalsOutput`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ApprovalEntry {
    /// The approved command pattern.
    pub pattern: String,
    /// How many times it was approved.
    pub count: u64,
    /// `project-allowlist` or `user-allowlist`.
    pub suggested_target: &'static str,
    /// Earliest approval (ISO-8601 UTC).
    pub first_seen: String,
    /// Latest approval (ISO-8601 UTC).
    pub last_seen: String,
}

// ---------------------------------------------------------------------------
// doctor
// ---------------------------------------------------------------------------

/// `git paw doctor --json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DoctorOutput<'a> {
    /// Always [`SCHEMA_VERSION`].
    pub schema_version: u32,
    /// The worst status across the checks.
    pub status: CheckStatus,
    /// Every check, in report order. Under `--fix`, the Session group is the
    /// re-check made after the repairs.
    pub checks: &'a [CheckResult],
    /// Under `--fix`, every repair attempted or skipped; `null` otherwise.
    pub repairs: Option<&'a [crate::doctor::RepairReport]>,
    /// One entry per detected CLI: its support tier and verified version.
    pub support: &'a [crate::doctor::SupportEntry],
}

// ---------------------------------------------------------------------------
// add / remove / list-clis
// ---------------------------------------------------------------------------

/// `git paw add --json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AddOutput {
    /// Always [`SCHEMA_VERSION`].
    pub schema_version: u32,
    /// The session the agent joined.
    pub session: String,
    /// The branch attached.
    pub branch: String,
    /// The agent's broker id (the branch's slug).
    pub agent_id: String,
    /// The CLI launched for it.
    pub cli: String,
    /// Its worktree directory, lossily converted so a non-UTF-8 path cannot
    /// fail the command after the agent was added.
    pub worktree_path: String,
    /// Whether the session is paused, so the agent starts on `git paw start`.
    pub paused: bool,
    /// Whether this is an `add --dry-run` plan: nothing was attached.
    pub dry_run: bool,
    /// The pane's launch command (for a dry run, the one it would run).
    pub launch_command: String,
}

/// `git paw remove --json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RemoveOutput {
    /// Always [`SCHEMA_VERSION`].
    pub schema_version: u32,
    /// The session the agent left.
    pub session: String,
    /// The branch removed.
    pub branch: String,
    /// Its worktree directory, lossily converted so a non-UTF-8 path cannot
    /// fail the command after the agent was removed.
    pub worktree_path: String,
    /// Whether `--keep-worktree` left the worktree on disk.
    pub worktree_kept: bool,
}

/// `git paw finish --json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FinishReport {
    /// Always [`SCHEMA_VERSION`].
    pub schema_version: u32,
    /// The integration target.
    pub target: String,
    /// Whether finish created the target.
    pub target_created: bool,
    /// `"ff-only"` or `"merge-commit"`.
    pub strategy: String,
    /// Whether an `agent.advanced-main` was published.
    pub broker_notified: bool,
    /// One entry per processed branch, in processing order.
    pub branches: Vec<FinishBranchReport>,
    /// The rebase directives a queue published (or printed) for skipped
    /// live agents.
    pub directives: Vec<FinishDirectiveReport>,
    /// The error that stopped a queue; `null` when none did.
    pub error: Option<String>,
}

/// One rebase directive in a [`FinishReport`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FinishDirectiveReport {
    /// The skipped branch.
    pub branch: String,
    /// The directive text.
    pub message: String,
}

/// One branch in a [`FinishReport`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FinishBranchReport {
    /// The branch.
    pub branch: String,
    /// `"integrated"`, `"integrated_after_rebase"`, `"already_integrated"`
    /// or `"refused"` (a skipped queue branch).
    pub outcome: String,
    /// Why it was refused; `null` otherwise.
    pub reason: Option<String>,
    /// The target's tip after the branch was processed.
    pub target_tip: String,
    /// Whether the branch's worktree was removed.
    pub worktree_removed: bool,
    /// Whether the branch was deleted.
    pub branch_deleted: bool,
}

/// `git paw list-clis --json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ClisOutput {
    /// Always [`SCHEMA_VERSION`].
    pub schema_version: u32,
    /// Every detected and custom CLI.
    pub clis: Vec<CliEntry>,
}

/// One `clis` entry of [`ClisOutput`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CliEntry {
    /// The binary name.
    pub name: String,
    /// The human-readable name.
    pub display_name: String,
    /// `detected` or `custom`.
    pub source: &'static str,
    /// The resolved path.
    pub path: PathBuf,
}

// ---------------------------------------------------------------------------
// config check
// ---------------------------------------------------------------------------

/// `git paw config check --json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConfigCheckReport {
    /// Always [`SCHEMA_VERSION`].
    pub schema_version: u32,
    /// Every config file considered, global first.
    pub files: Vec<ConfigCheckFile>,
    /// Every finding, grouped by file in `files` order.
    pub findings: Vec<ConfigFinding>,
}

/// One `files` entry of [`ConfigCheckReport`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ConfigCheckFile {
    /// Where the file is (or would be).
    pub path: PathBuf,
    /// `global` or `repo`.
    pub kind: ConfigKind,
    /// Whether the file exists.
    pub present: bool,
    /// The schema version the migration API reads from it; `null` when the
    /// file is absent or unparseable.
    pub config_version: Option<u32>,
}

// ---------------------------------------------------------------------------
// replay
// ---------------------------------------------------------------------------

/// `git paw replay --json`: a session record's timeline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TimelineDoc {
    /// Always [`SCHEMA_VERSION`].
    pub schema_version: u32,
    /// The session record's directory name.
    pub record: String,
    /// The session name.
    pub session: String,
    /// When the session started (RFC 3339, UTC).
    pub started_at: String,
    /// The entries, oldest first.
    pub entries: Vec<TimelineEntryDoc>,
    /// Why some source contributed nothing.
    pub notes: Vec<String>,
}

/// One `entries` entry of [`TimelineDoc`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TimelineEntryDoc {
    /// When it happened (RFC 3339, UTC).
    pub at: String,
    /// The agent id; `null` for a session-level entry.
    pub agent: Option<String>,
    /// `session`, `broker`, `commit` or `transcript`.
    pub source: &'static str,
    /// The entry kind (`started`, `status`, `commit`, `prompt`, ...).
    pub kind: String,
    /// The sanitized one-line summary.
    pub summary: String,
    /// How many identical status heartbeats the entry stands for.
    pub repeat: usize,
}

fn rfc3339(at: &chrono::DateTime<chrono::Utc>) -> String {
    at.to_rfc3339_opts(chrono::SecondsFormat::AutoSi, true)
}

impl From<&crate::replay::Timeline> for TimelineDoc {
    fn from(timeline: &crate::replay::Timeline) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            record: timeline.record.clone(),
            session: timeline.session.clone(),
            started_at: rfc3339(&timeline.started_at),
            entries: timeline
                .entries
                .iter()
                .map(|e| TimelineEntryDoc {
                    at: rfc3339(&e.at),
                    agent: e.agent.clone(),
                    source: e.source.as_str(),
                    kind: e.kind.clone(),
                    summary: e.summary.clone(),
                    repeat: e.repeat,
                })
                .collect(),
            notes: timeline.notes.clone(),
        }
    }
}

/// `git paw replay --list --json`: the session records, newest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReplayListDoc {
    /// Always [`SCHEMA_VERSION`].
    pub schema_version: u32,
    /// The records, newest first.
    pub records: Vec<ReplayRecordDoc>,
}

/// One `records` entry of [`ReplayListDoc`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReplayRecordDoc {
    /// The record's directory name.
    pub name: String,
    /// The session name.
    pub session: String,
    /// When the run started (RFC 3339, UTC).
    pub started_at: String,
    /// Whether the record predates per-run records.
    pub legacy: bool,
    /// Which sources the record holds.
    pub sources: ReplaySourcesDoc,
    /// The record's agents.
    pub agents: Vec<ReplayAgentDoc>,
}

/// The `sources` of a [`ReplayRecordDoc`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ReplaySourcesDoc {
    /// A manifest.
    pub manifest: bool,
    /// A broker event record.
    pub events: bool,
    /// At least one terminal capture.
    pub terminal_capture: bool,
}

/// One `agents` entry of a [`ReplayRecordDoc`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReplayAgentDoc {
    /// The agent id.
    pub agent_id: String,
    /// The branch.
    pub branch: String,
    /// The CLI; `null` for a legacy record.
    pub cli: Option<String>,
}

impl From<&[crate::replay::RecordListing]> for ReplayListDoc {
    fn from(records: &[crate::replay::RecordListing]) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            records: records
                .iter()
                .map(|r| ReplayRecordDoc {
                    name: r.name.clone(),
                    session: r.session.clone(),
                    started_at: rfc3339(&r.started_at),
                    legacy: r.legacy,
                    sources: ReplaySourcesDoc {
                        manifest: r.sources.manifest,
                        events: r.sources.events,
                        terminal_capture: r.sources.terminal_capture,
                    },
                    agents: r
                        .agents
                        .iter()
                        .map(|a| ReplayAgentDoc {
                            agent_id: a.agent_id.clone(),
                            branch: a.branch.clone(),
                            cli: a.cli.clone(),
                        })
                        .collect(),
                })
                .collect(),
        }
    }
}
