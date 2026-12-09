//! Read-only preflight diagnostics for `git paw doctor`.
//!
//! Answers "why won't it launch?" in one command. Doctor probes the
//! environment, the AI CLIs on `PATH`, the parsed configuration, the resolved
//! spec system, the bundled helper scripts, the broker port, the supervisor's
//! gate commands, and repository hygiene, then prints a grouped report where
//! every check carries a ✓ / ⚠ / ✗ status and every non-✓ check carries an
//! actionable remedy.
//!
//! The module has two layers (design D3):
//!
//! - a **probe layer** ([`collect_probes`]) that performs every side-effecting
//!   read — `which` lookups, `--version` banners, config and `.gitignore`
//!   reads, a TCP port probe, directory listings — and captures the answers as
//!   plain data;
//! - **pure check functions** ([`check_environment`], [`check_clis`],
//!   [`check_config`], [`check_spec_system`], [`check_bundled_scripts`],
//!   [`check_broker`], [`check_supervisor`], [`check_session`],
//!   [`check_hygiene`]) that map probed data to [`CheckResult`]s. They do no
//!   I/O, so every ✓/⚠/✗ decision is unit-testable without a real environment.
//!
//! Without `--fix`, doctor never creates, modifies, or deletes a file, config,
//! session, or any other persistent state. With `--fix` it applies only the
//! session-state repairs [`crate::session::reconcile::repair_plan`] allows —
//! the session file and discovery file under the session lock, a gated
//! `git worktree prune`, and the session's own leftover temp files — and never
//! touches a worktree directory, a branch, a process, or configuration.
//!
//! Ambiguous states resolve to ⚠ rather than ✗ so a diagnostic never blocks a
//! launch spuriously; only a genuinely missing prerequisite is ✗.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Serialize;

use crate::config::{PawConfig, WorktreePlacement};
use crate::error::PawError;

/// Environment group heading.
pub const GROUP_ENVIRONMENT: &str = "Environment";
/// AI-CLI availability group heading.
pub const GROUP_CLIS: &str = "CLIs";
/// Configuration group heading.
pub const GROUP_CONFIG: &str = "Config";
/// Spec-system group heading.
pub const GROUP_SPEC_SYSTEM: &str = "Spec system";
/// Bundled helper-script group heading.
pub const GROUP_BUNDLED_SCRIPTS: &str = "Bundled scripts";
/// Broker group heading.
pub const GROUP_BROKER: &str = "Broker";
/// Coordination group heading.
pub const GROUP_COORDINATION: &str = "Coordination";
/// Session-state reconciliation group heading.
pub const GROUP_SESSION: &str = "Session";
/// Repository-hygiene group heading.
pub const GROUP_HYGIENE: &str = "Hygiene";
/// Live session-lifecycle smoke group heading. Present only under `--live`.
pub const GROUP_LIVE_SMOKE: &str = "Live smoke";

/// Detail of a check skipped because the configuration could not be loaded.
pub const NOT_EVALUATED: &str = "not evaluated \u{2014} the configuration could not be loaded";

/// Minimum supported `git` version — `git worktree`, the primitive git-paw is
/// built on, landed in 2.5.
pub const MIN_GIT_VERSION: (u32, u32) = (2, 5);

/// Minimum supported `tmux` version — pane zoom (`-Z`) and the `#{…}` format
/// vocabulary the layout code depends on landed in 1.8.
pub const MIN_TMUX_VERSION: (u32, u32) = (1, 8);

/// Status of a single diagnostic check.
///
/// The ordering is severity ordering (`Ok` < `Warn` < `Fail`), so the report's
/// overall status is the maximum over its evaluated checks; a `Skipped` check
/// is left out of that verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CheckStatus {
    /// The check passed, or is informational.
    Ok,
    /// The check found something worth fixing that does not block a launch.
    Warn,
    /// The check found a hard blocker.
    Fail,
    /// The check was not evaluated. Never a report's overall status.
    Skipped,
}

impl CheckStatus {
    /// Returns the report glyph for this status (`✓`, `⚠`, `✗`, or `○`).
    #[must_use]
    pub fn glyph(self) -> &'static str {
        match self {
            Self::Ok => "\u{2713}",
            Self::Warn => "\u{26a0}",
            Self::Fail => "\u{2717}",
            Self::Skipped => "\u{25cb}",
        }
    }
}

/// The outcome of one diagnostic check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CheckResult {
    /// Stable machine identifier, `<group>.<check>` in lowercase letters,
    /// digits and hyphens. Declared beside the check (see
    /// [`CheckResult::with_id`]), never derived from display text.
    pub id: String,
    /// Report heading this check is printed under (one of the `GROUP_*`
    /// constants).
    pub group: &'static str,
    /// Short check name, unique within its group.
    pub name: String,
    /// The check's verdict.
    pub status: CheckStatus,
    /// What was observed.
    pub detail: String,
    /// How to fix it. Always `Some` for a non-[`CheckStatus::Ok`] check, and
    /// always `None` for an `Ok` one.
    pub remedy: Option<String>,
}

impl CheckResult {
    /// Builds a passing (or informational) check.
    #[must_use]
    pub fn ok(group: &'static str, name: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            id: String::new(),
            group,
            name: name.into(),
            status: CheckStatus::Ok,
            detail: detail.into(),
            remedy: None,
        }
    }

    /// Builds a warning check — something to fix that does not block a launch.
    #[must_use]
    pub fn warn(
        group: &'static str,
        name: impl Into<String>,
        detail: impl Into<String>,
        remedy: impl Into<String>,
    ) -> Self {
        Self {
            id: String::new(),
            group,
            name: name.into(),
            status: CheckStatus::Warn,
            detail: detail.into(),
            remedy: Some(remedy.into()),
        }
    }

    /// Builds a failing check — a hard blocker.
    #[must_use]
    pub fn fail(
        group: &'static str,
        name: impl Into<String>,
        detail: impl Into<String>,
        remedy: impl Into<String>,
    ) -> Self {
        Self {
            id: String::new(),
            group,
            name: name.into(),
            status: CheckStatus::Fail,
            detail: detail.into(),
            remedy: Some(remedy.into()),
        }
    }

    /// Builds a check that was not evaluated.
    #[must_use]
    pub fn skipped(
        group: &'static str,
        name: impl Into<String>,
        detail: impl Into<String>,
        remedy: impl Into<String>,
    ) -> Self {
        Self {
            id: String::new(),
            group,
            name: name.into(),
            status: CheckStatus::Skipped,
            detail: detail.into(),
            remedy: Some(remedy.into()),
        }
    }

    /// The one \u{25cb} check a config-derived group reports when the
    /// configuration could not be loaded.
    #[must_use]
    pub fn not_evaluated(group: &'static str, name: &str, id: &str) -> Self {
        Self::skipped(
            group,
            name,
            NOT_EVALUATED,
            "fix the Config \u{2717} above, then re-run `git paw doctor`",
        )
        .with_id(id)
    }

    /// Sets the check's stable machine identifier.
    #[must_use]
    pub fn with_id(mut self, id: impl Into<String>) -> Self {
        self.id = id.into();
        self
    }
}

/// Turns a data value (a CLI id, a package name, a config field) into the
/// check part of a [`CheckResult::id`]: lowercase letters, digits and hyphens.
#[must_use]
pub fn id_slug(value: &str) -> String {
    let mut slug = String::new();
    for c in value.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    while slug.ends_with('-') {
        slug.pop();
    }
    slug
}

// ---------------------------------------------------------------------------
// Probed inputs
// ---------------------------------------------------------------------------

/// An external tool looked up on `PATH`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToolProbe {
    /// Resolved path to the binary, or `None` when it is not on `PATH`.
    pub path: Option<String>,
    /// First line of the tool's version banner, when it could be read.
    pub version: Option<String>,
}

/// Environment facts: the two hard tool dependencies and repository presence.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EnvironmentProbe {
    /// The `git` binary.
    pub git: ToolProbe,
    /// The `tmux` binary.
    pub tmux: ToolProbe,
    /// Whether the working directory is inside a git repository.
    pub in_repo: bool,
}

/// Availability of this OS's FS-scoped sandbox backend.
///
/// The sandbox is an optional, user-configured hardening (it confines an agent
/// CLI's writes to its worktree via a wrapper on `[clis.*].command`); git-paw
/// never launches it. This probe only reports whether the backend the docs
/// reference is installed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SandboxProbe {
    /// The sandbox binary this OS uses — `sandbox-exec` (macOS) or `bwrap`
    /// (Linux/WSL). Empty when the platform has no known FS-scoped backend.
    pub backend: &'static str,
    /// Whether that backend resolves on `PATH`.
    pub available: bool,
}

/// One worker CLI and the sandbox mode its `[clis.<id>]` entry declares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerSandboxProbe {
    /// The CLI id a worker resolves to.
    pub cli: String,
    /// The declared `[clis.<id>].sandbox` value, or `None` when undeclared.
    pub declared: Option<String>,
    /// The refusal a launch at the effective level would report, if any.
    pub refusal: Option<String>,
    /// For a `wrapper` declaration whose `command` is itself a known agent
    /// CLI binary, that binary's name.
    pub wrapper_agent_binary: Option<String>,
    /// The worker profile this row evaluates, `None` for a plain CLI.
    pub profile: Option<String>,
    /// Whether this worker runs at `full-auto`, when its level is its own (a
    /// worker profile's); `None` evaluates it at the session-wide level.
    pub full_auto: Option<bool>,
}

/// One approval level of a CLI and the flags a launch at it carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalLevelRow {
    /// The level.
    pub level: crate::config::ApprovalLevel,
    /// The exact flag string a launch at `level` carries; empty for none.
    pub flags: String,
    /// Whether `flags` come from `[clis.<id>].approval_args` rather than the
    /// family's built-in row.
    pub overridden: bool,
    /// Who launches this CLI at this level: `workers`, `profile <name>`,
    /// `orchestrator`, in first-seen order.
    pub in_effect: Vec<String>,
}

/// One CLI a launch of the configuration can use, with all four levels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalCliProbe {
    /// The CLI id.
    pub cli: String,
    /// Its provider family.
    pub family: crate::agent_cli::CliFamily,
    /// `manual`, `accept-edits`, `auto` and `full-auto`, in that order.
    pub levels: Vec<ApprovalLevelRow>,
}

/// Read from config only, through the same resolution the launch builder
/// uses. No CLI is run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ApprovalLevelsProbe {
    /// Every CLI a launch can use, in first-seen order.
    pub clis: Vec<ApprovalCliProbe>,
}

/// One worker CLI the worker user-settings check considers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerUserSettingsCli {
    /// The CLI id.
    pub cli: String,
    /// Its provider family.
    pub family: crate::agent_cli::CliFamily,
    /// Whether its `[clis.<id>]` entry sets `inherit_operator_config = true`.
    pub inherit_operator_config: bool,
}

/// Whether claude-family workers would skip a worker config folder's user
/// settings. Read from doctor's own environment, one file check and config.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkerUserSettingsProbe {
    /// `CLAUDE_CONFIG_DIR` as doctor sees it, or `None` when unset.
    pub config_dir: Option<String>,
    /// Whether `<config_dir>/settings.json` exists.
    pub settings_exists: bool,
    /// Every considered worker CLI, in first-seen order.
    pub clis: Vec<WorkerUserSettingsCli>,
}

/// Read from config only. No CLI or sandbox is run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SandboxModeProbe {
    /// Whether the effective worker approval level is `full-auto`.
    pub full_auto: bool,
    /// Every CLI a worker of this configuration can resolve to — the
    /// configured default, spec-driven and preset CLIs — in first-seen order.
    pub workers: Vec<WorkerSandboxProbe>,
}

/// One AI CLI that resolved on `PATH`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliProbe {
    /// The CLI's binary name.
    pub name: String,
    /// `true` when the entry came from a `[clis.*]` config block rather than
    /// the known roster.
    pub custom: bool,
}

/// One CLI id the configuration names, and whether it resolves here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfiguredCliProbe {
    /// The CLI id.
    pub id: String,
    /// Each key that names it, with the display path of the file that set it.
    pub sources: Vec<ConfiguredCliSource>,
    /// The resolved executable, or `None` when it does not resolve.
    pub resolved: Option<String>,
}

/// One config key naming a CLI id, and the file that set it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfiguredCliSource {
    /// The key, e.g. `default_cli` or `[presets.review].cli`.
    pub key: String,
    /// Display path of the config file that set the key.
    pub file: String,
}

/// One `[clis.<id>]` entry and whether a launch would refuse it as an
/// ambiguous PATH shim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliIdentityProbe {
    /// The entry's key.
    pub id: String,
    /// The refusal a launch would report, or `None` when it is unambiguous.
    pub ambiguity: Option<String>,
}

/// Configuration facts read from `.git-paw/config.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConfigProbe {
    /// Display path of the repo-level config file.
    pub path: String,
    /// Whether that file exists.
    pub present: bool,
    /// The load error, when the config could not be parsed.
    pub parse_error: Option<String>,
    /// The resolved worktree placement (defaults apply when the file is
    /// absent).
    pub placement: WorktreePlacement,
    /// The shared validator's findings for each config file present, global
    /// first.
    pub files: Vec<ConfigFileProbe>,
    /// The schema `version` the file declares, when it declares a supported
    /// one. `None` for an unversioned (implicit version 1) or absent file.
    pub version: Option<u32>,
    /// Why the declared `version` cannot be loaded: newer than this binary
    /// supports, or not a positive integer.
    pub version_error: Option<crate::config::migrate::VersionError>,
}

/// One config file present on disk and what the shared validator found in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigFileProbe {
    /// Global or repo.
    pub kind: crate::config::validate::ConfigKind,
    /// Display path of the file.
    pub path: String,
    /// [`crate::config::validate::validate_file`]'s findings, in order.
    pub findings: Vec<crate::config::validate::ConfigFinding>,
}

/// Spec-system resolution facts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SpecSystemProbe {
    /// The explicitly configured spec format, or `None` when `[specs]` is
    /// absent (there is no filesystem auto-detection).
    pub resolved_type: Option<String>,
    /// Number of specs the backend discovered.
    pub spec_count: Option<usize>,
    /// The scan error, when a configured spec system could not be scanned.
    pub scan_error: Option<String>,
}

/// Spec-driven CLI-resolution facts (GP-10): whether `default_spec_cli` is
/// actually reachable by the discovered specs, independent of which command
/// (`start --specs` or `--supervisor --specs`) launches them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SpecCliProbe {
    /// The configured `default_spec_cli`, if any.
    pub configured_default_spec_cli: Option<String>,
    /// Number of specs discovered (mirrors [`SpecSystemProbe::spec_count`]).
    pub discovered_spec_count: usize,
    /// The CLI each discovered spec would resolve to — its own `paw_cli`
    /// override when set, else `default_spec_cli` (falling back to
    /// `default_cli`) — deduplicated in first-seen order. Empty when no
    /// specs are discovered.
    pub resolved_clis: Vec<String>,
}

/// One candidate location of a workflow command's definition, as found at the
/// repository root.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkflowDefinitionProbe {
    /// Repo-relative path of the candidate, e.g. `.claude/commands/opsx/apply.md`.
    pub path: String,
    /// Whether the file exists at the repository root.
    pub present: bool,
    /// Whether it is committed at the main checkout's `HEAD`, and therefore
    /// checked out into every worktree created from it. A merely staged file
    /// is *not* committed: `git worktree add` populates from a commit, so a
    /// new worktree would not carry it.
    pub committed: bool,
}

/// One spec-driven worker CLI's view of the instructed workflow command.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkflowCliProbe {
    /// The CLI the discovered specs resolve to.
    pub cli: String,
    /// Every location where this CLI's definition of the command can live.
    /// **Empty means git-paw does not know this CLI's layout** — reachability
    /// cannot be verified for it, which is reported, never warned about.
    pub locations: Vec<WorkflowDefinitionProbe>,
}

/// Reachability facts for the workflow command the boot task prompt instructs
/// spec-driven agents to run (GP-30).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SpecWorkflowProbe {
    /// The resolved spec format, or `None` when no spec system is configured.
    pub resolved_format: Option<String>,
    /// The workflow command that format's task prompt names, or `None` when it
    /// names none (see [`instructed_workflow_command`]).
    pub command: Option<String>,
    /// The configured worktree placement — a worktree under the repository root
    /// reaches the root's untracked definitions by ancestor search.
    pub placement: WorktreePlacement,
    /// One entry per effective spec-driven worker CLI
    /// ([`SpecCliProbe::resolved_clis`]). Empty when no specs are discovered.
    pub clis: Vec<WorkflowCliProbe>,
}

/// State of one bundled helper script on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptProbe {
    /// File name, e.g. `sweep.sh`.
    pub name: &'static str,
    /// Path relative to the repository root, e.g.
    /// `.git-paw/skills/orchestrator/scripts/sweep.sh`.
    pub path: String,
    /// Whether the file exists.
    pub present: bool,
    /// Whether it carries the executable bit (always `true` off Unix).
    pub executable: bool,
    /// Whether its content matches the running binary's embedded copy.
    pub matches_embedded: bool,
}

/// State of one bundled package installed at the repository root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageProbe {
    /// The package name, e.g. `orchestrator`.
    pub name: &'static str,
    /// Whether `.git-paw/skills/<name>/SKILL.md` exists.
    pub skill_md_present: bool,
    /// Rendered files (`SKILL.md`, references) present on disk whose content
    /// differs from what the running binary renders from the current config,
    /// relative to the repository root.
    pub stale: Vec<String>,
    /// The package's scripts under its `scripts/`.
    pub scripts: Vec<ScriptProbe>,
}

/// Bundled-package facts, plus the interpreter every bundled script needs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BundledScriptsProbe {
    /// Whether `.git-paw/config.toml` exists. When it does not, the packages,
    /// helpers and compatibility copies are reported as one line.
    pub initialised: bool,
    /// One entry per registered bundled package.
    pub packages: Vec<PackageProbe>,
    /// The helpers' deprecated compatibility copies under `.git-paw/scripts/`.
    pub compatibility: Vec<ScriptProbe>,
    /// Description of the Python 3 interpreter found on `PATH`, or `None`.
    pub python3: Option<String>,
    /// Whether the configuration failed to load, so whether the rendered
    /// skill files are stale could not be evaluated.
    pub staleness_not_evaluated: bool,
}

/// Where one registered bundled skill package resolves from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkillSource {
    /// The embedded default.
    Embedded,
    /// The repository override at this `SKILL.md`.
    Repo(PathBuf),
    /// The user override at this `SKILL.md`.
    User(PathBuf),
    /// An override exists but fails to load.
    Broken {
        /// The override `SKILL.md`, when it could be located.
        path: Option<PathBuf>,
        /// The resolver's error.
        error: String,
    },
}

/// Where every registered bundled skill resolves from, through the production
/// resolver, plus the ignored override directories of non-overridable skills.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SkillSourcesProbe {
    /// One `(package name, source)` per registered package, in registry order.
    pub skills: Vec<(String, SkillSource)>,
    /// Override directories for `cli-setup` that resolution ignores.
    pub ignored_overrides: Vec<PathBuf>,
}

/// What is listening on the broker's configured address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortState {
    /// Nothing is listening — the broker can bind.
    Free,
    /// A git-paw broker for *this* repository is already reachable there.
    LiveBroker,
    /// A git-paw broker holds the port, but it serves a different repository
    /// — or reports none at all, as an older git-paw broker does. Starting a
    /// session here would be refused.
    OtherRepo,
    /// Some other service holds the port.
    Foreign,
    /// The probe could not reach a verdict (it timed out).
    Unknown,
}

/// Broker facts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrokerProbe {
    /// Whether `[broker] enabled = true`.
    pub enabled: bool,
    /// The configured bind address.
    pub bind: String,
    /// The port probed.
    pub port: u16,
    /// How the port was chosen.
    pub port_source: crate::config::PortSource,
    /// What holds the address. Meaningless (and not probed) when disabled.
    pub port_state: PortState,
}

impl Default for BrokerProbe {
    fn default() -> Self {
        Self {
            enabled: false,
            bind: String::new(),
            port: 0,
            port_source: crate::config::PortSource::Derived,
            port_state: PortState::Free,
        }
    }
}

/// One configured supervisor gate command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GateCommandProbe {
    /// The `[orchestrator.gates]` key the command came from, e.g. `test_command`.
    pub label: &'static str,
    /// The configured command string, verbatim.
    pub command: String,
    /// Its leading token — the binary the command invokes.
    pub binary: String,
    /// Whether that binary resolves on `PATH`.
    pub on_path: bool,
}

/// Supervisor facts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SupervisorProbe {
    /// Whether coordinated mode is the configured default.
    pub enabled: bool,
    /// The gate commands the operator configured, in config-field order. The
    /// verbs come from the resolved stack preset, never from a hard-coded
    /// git-paw toolchain (design D7).
    pub gates: Vec<GateCommandProbe>,
    /// Whether the orchestrator package's `sweep.sh` is installed.
    pub sweep_installed: bool,
    /// Whether `budget_max_cost` is set while not every configured worker CLI
    /// reports cost, so the cap can never fire.
    pub unenforceable_cost_cap: bool,
}

/// Repository-hygiene facts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HygieneProbe {
    /// Required `.gitignore` entries that are absent.
    pub missing_gitignore_entries: Vec<String>,
    /// The root `AGENTS.md` carries the orchestrator pointer section, but not
    /// the one this binary writes (for example one written before the section
    /// was scoped to the root session).
    pub stale_orchestrator_pointer: bool,
    /// Files tracked in the main checkout's index under the paths init
    /// ignores, or `None` when git could not be asked.
    pub tracked_generated: Option<Vec<crate::init::TrackedGenerated>>,
}

/// The reconciled state of the repository's session.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum SessionProbe {
    /// The repository has no session.
    #[default]
    NoSession,
    /// The session state could not be read; the payload says why.
    Unreadable(String),
    /// This repository's session file declares a newer schema and could not be
    /// loaded.
    NewerSchemaOnly {
        /// The session file.
        file: PathBuf,
        /// The schema version it declares.
        declared: u64,
    },
    /// The session was reconciled against what was observed.
    Reconciled {
        /// The session name.
        session: String,
        /// Every drift found, in report order.
        drifts: Vec<crate::session::reconcile::Drift>,
        /// The drift kinds that could not be evaluated, reported as skipped.
        unobserved: Vec<crate::session::reconcile::DriftKind>,
    },
}

/// Every probed input the check functions consume.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Probes {
    /// Environment facts.
    pub environment: EnvironmentProbe,
    /// Detected AI CLIs.
    pub clis: Vec<CliProbe>,
    /// Every `[clis.*]` entry's launch identity.
    pub cli_identities: Vec<CliIdentityProbe>,
    /// Every CLI id the configuration names.
    pub configured_clis: Vec<ConfiguredCliProbe>,
    /// Configuration facts.
    pub config: ConfigProbe,
    /// Spec-system facts.
    pub spec_system: SpecSystemProbe,
    /// Spec-driven CLI-resolution facts.
    pub spec_cli: SpecCliProbe,
    /// Reachability facts for the instructed spec-workflow command.
    pub spec_workflow: SpecWorkflowProbe,
    /// Bundled-script facts.
    pub bundled_scripts: BundledScriptsProbe,
    /// Where each bundled skill resolves from.
    pub skill_sources: SkillSourcesProbe,
    /// Broker facts.
    pub broker: BrokerProbe,
    /// Supervisor facts.
    pub supervisor: SupervisorProbe,
    /// Session-state reconciliation facts.
    pub session: SessionProbe,
    /// Hygiene facts.
    pub hygiene: HygieneProbe,
    /// FS-scoped sandbox backend availability.
    pub sandbox: SandboxProbe,
    /// Declared sandbox mode of each worker CLI.
    pub sandbox_mode: SandboxModeProbe,
    /// What each approval level launches, per CLI in use.
    pub approval_levels: ApprovalLevelsProbe,
    /// Whether workers would skip a worker config folder's user settings.
    pub worker_user_settings: WorkerUserSettingsProbe,
    /// Per-CLI setup state (what `git paw setup-cli` has applied).
    pub cli_setup: crate::cli_setup::doctor::SetupProbe,
    /// Durable allow rules already in the project's CLI settings.
    pub broad_grants: crate::cli_setup::doctor::BroadGrantProbe,
    /// The project's CLI settings files, for the grant-residue report.
    pub grant_residue: crate::cli_setup::doctor::ResidueProbe,
}

// ---------------------------------------------------------------------------
// Pure checks
// ---------------------------------------------------------------------------

/// Extracts the leading `major.minor` pair from a version banner.
///
/// Scans for the first digit run immediately followed by `.` and another digit
/// run, so it copes with the prefixes and suffixes real tools emit —
/// `git version 2.39.3 (Apple Git-146)`, `tmux 3.4`, `tmux next-3.5`,
/// `tmux 3.3a`. Returns `None` when no such pair is present, which callers
/// treat as "version unknown" (⚠) rather than "too old" (✗).
#[must_use]
pub fn parse_version(raw: &str) -> Option<(u32, u32)> {
    let bytes = raw.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if !bytes[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let major_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        let major_end = i;
        if i >= bytes.len() || bytes[i] != b'.' {
            continue;
        }
        i += 1;
        let minor_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if minor_start == i {
            continue;
        }
        let major = raw[major_start..major_end].parse().ok()?;
        let minor = raw[minor_start..i].parse().ok()?;
        return Some((major, minor));
    }
    None
}

/// Judges one required external tool against its minimum version.
fn check_tool(
    id: &'static str,
    name: &'static str,
    probe: &ToolProbe,
    minimum: (u32, u32),
    install_hint: &str,
) -> CheckResult {
    let (min_major, min_minor) = minimum;
    let Some(path) = probe.path.as_deref() else {
        return CheckResult::fail(
            GROUP_ENVIRONMENT,
            name,
            format!("{name} is not on PATH"),
            install_hint.to_string(),
        )
        .with_id(id);
    };
    let banner = probe.version.as_deref().unwrap_or("");
    match parse_version(banner) {
        Some(version) if version >= minimum => {
            CheckResult::ok(GROUP_ENVIRONMENT, name, format!("{banner} ({path})"))
.with_id(id)
        }
        Some((major, minor)) => CheckResult::fail(
            GROUP_ENVIRONMENT,
            name,
            format!("{name} {major}.{minor} is older than the required {min_major}.{min_minor}"),
            format!("upgrade {name} to {min_major}.{min_minor} or newer — {install_hint}"),
        )
.with_id(id),
        None => CheckResult::warn(
            GROUP_ENVIRONMENT,
            name,
            format!("found at {path} but its version could not be determined"),
            format!(
                "check that `{name} --version` prints a version — git-paw needs {name} {min_major}.{min_minor} or newer"
            ),
        )
.with_id(id),
    }
}

/// The `approval levels` check: for every CLI a launch can use, its family,
/// each level's exact flags (or `no flags`), which levels an
/// `approval_args` override supplies, and which levels are in effect and for
/// whom. ⚠ when a level in effect other than `manual` launches no flags, so
/// those panes run in the CLI's default permission mode; ✓ otherwise; never
/// ✗. Read-only: it never invokes a CLI.
#[must_use]
pub fn check_approval_levels(probe: &ApprovalLevelsProbe) -> CheckResult {
    const NAME: &str = "approval levels";
    const ID: &str = "clis.approval-levels";
    if probe.clis.is_empty() {
        return CheckResult::ok(GROUP_CLIS, NAME, "no CLI configured to report").with_id(ID);
    }
    let mut lines: Vec<String> = Vec::new();
    let mut unflagged: Vec<(String, &'static str)> = Vec::new();
    for cli in &probe.clis {
        lines.push(format!("{} ({} family):", cli.cli, cli.family));
        for row in &cli.levels {
            let name = row.level.kebab_name();
            let flags = if row.flags.trim().is_empty() {
                "no flags".to_string()
            } else {
                row.flags.clone()
            };
            let source = if row.overridden {
                format!(" [clis.{}].approval_args", cli.cli)
            } else {
                String::new()
            };
            let effect = if row.in_effect.is_empty() {
                String::new()
            } else {
                format!(" \u{2190} in effect: {}", row.in_effect.join(", "))
            };
            lines.push(format!("  {name:<12}  {flags}{source}{effect}"));
            if !row.in_effect.is_empty()
                && row.level != crate::config::ApprovalLevel::Manual
                && row.flags.trim().is_empty()
            {
                unflagged.push((cli.cli.clone(), name));
            }
        }
        let accept_edits_in_effect = cli.levels.iter().any(|r| {
            r.level == crate::config::ApprovalLevel::AcceptEdits && !r.in_effect.is_empty()
        });
        if cli.family == crate::agent_cli::CliFamily::Claude && accept_edits_in_effect {
            let auto = cli
                .levels
                .iter()
                .find(|r| r.level == crate::config::ApprovalLevel::Auto)
                .map(|r| r.flags.clone())
                .unwrap_or_default();
            lines.push(format!(
                "  note: `auto` launches the CLI's own auto mode ({auto}), in which the CLI \
                 decides each action itself"
            ));
        }
    }
    let detail = lines.join("\n      ");
    if unflagged.is_empty() {
        return CheckResult::ok(GROUP_CLIS, NAME, detail).with_id(ID);
    }
    let named = unflagged
        .iter()
        .map(|(cli, level)| format!("{cli} at {level}"))
        .collect::<Vec<_>>()
        .join(", ");
    let remedy = unflagged
        .iter()
        .map(|(cli, _)| format!("[clis.{cli}].approval_args"))
        .fold(Vec::<String>::new(), |mut acc, r| {
            if !acc.contains(&r) {
                acc.push(r);
            }
            acc
        })
        .join(", ");
    CheckResult::warn(
        GROUP_CLIS,
        NAME,
        format!(
            "{named} launches no flags, so its panes run in the CLI's default permission \
             mode\n      {detail}"
        ),
        format!("set {remedy} to the CLI's flags for that level"),
    )
    .with_id(ID)
}

/// The settings file of the worker config folder `config_dir` names.
fn worker_settings_file(config_dir: &str) -> PathBuf {
    Path::new(config_dir).join("settings.json")
}

/// The `worker user settings` check: ⚠ when `CLAUDE_CONFIG_DIR` names a
/// folder with a `settings.json` that a claude-family worker will not read,
/// because git-paw launches it with `--setting-sources project,local`; ○ when
/// no considered CLI is claude-family; ✓ otherwise. Never ✗.
#[must_use]
pub fn check_worker_user_settings(probe: &WorkerUserSettingsProbe) -> CheckResult {
    const NAME: &str = "worker user settings";
    const ID: &str = "clis.worker-user-settings";
    let claude: Vec<&WorkerUserSettingsCli> = probe
        .clis
        .iter()
        .filter(|c| c.family == crate::agent_cli::CliFamily::Claude)
        .collect();
    if claude.is_empty() {
        return CheckResult::skipped(
            GROUP_CLIS,
            NAME,
            "no claude-family worker CLI configured",
            "nothing to do",
        )
        .with_id(ID);
    }
    let Some(dir) = probe.config_dir.as_deref().filter(|d| !d.is_empty()) else {
        return CheckResult::ok(GROUP_CLIS, NAME, "CLAUDE_CONFIG_DIR is not set").with_id(ID);
    };
    let file = worker_settings_file(dir);
    if !probe.settings_exists {
        return CheckResult::ok(GROUP_CLIS, NAME, format!("no {} to skip", file.display()))
            .with_id(ID);
    }
    let isolated: Vec<&str> = claude
        .iter()
        .filter(|c| !c.inherit_operator_config)
        .map(|c| c.cli.as_str())
        .collect();
    if isolated.is_empty() {
        return CheckResult::ok(
            GROUP_CLIS,
            NAME,
            format!(
                "every claude-family worker CLI sets inherit_operator_config = true, so \
                 workers read {}",
                file.display()
            ),
        )
        .with_id(ID);
    }
    CheckResult::warn(
        GROUP_CLIS,
        NAME,
        format!(
            "workers on {} launch with --setting-sources project,local, so they will not \
             read {}",
            isolated.join(", "),
            file.display()
        ),
        format!(
            "if workers should use that folder, launch them through a [clis.<name>] wrapper \
             entry with inherit_operator_config = true — see Customising Workers: \
             {}/user-guide/customising-workers.html",
            crate::config::DEFAULT_DOCS_BASE_URL
        ),
    )
    .with_id(ID)
}

/// Environment checks: `git` and `tmux` present and recent enough, and the
/// working directory inside a git repository.
#[must_use]
pub fn check_environment(probe: &EnvironmentProbe) -> Vec<CheckResult> {
    vec![
        check_tool(
            "environment.git",
            "git",
            &probe.git,
            MIN_GIT_VERSION,
            "install git from https://git-scm.com/downloads",
        ),
        check_tool(
            "environment.tmux",
            "tmux",
            &probe.tmux,
            MIN_TMUX_VERSION,
            "install tmux: `brew install tmux` (macOS) or `apt install tmux` (Linux)",
        ),
        if probe.in_repo {
            CheckResult::ok(
                GROUP_ENVIRONMENT,
                "git repository",
                "the working directory is inside a git repository",
            )
            .with_id("environment.git-repository")
        } else {
            CheckResult::fail(
                GROUP_ENVIRONMENT,
                "git repository",
                "the working directory is not inside a git repository",
                "run git-paw from inside a git project, or `git init` here first",
            )
            .with_id("environment.git-repository")
        },
    ]
}

/// Sandbox-availability check: whether this OS's FS-scoped sandbox backend
/// (`sandbox-exec` on macOS, `bwrap` on Linux/WSL) is on `PATH`.
///
/// The sandbox is optional, user-configured worker confinement (git-paw never
/// launches it), so its absence is a ⚠ with a remedy pointing at the docs —
/// never a ✗ that blocks a launch. This check is read-only: it only consults a
/// probe of `PATH`.
#[must_use]
pub fn check_sandbox(probe: &SandboxProbe) -> CheckResult {
    const DOCS: &str = "see the FS-scoped sandbox guide in the security-posture docs";
    if probe.backend.is_empty() {
        return CheckResult::warn(
            GROUP_ENVIRONMENT,
            "sandbox",
            "no known FS-scoped sandbox backend for this platform".to_string(),
            format!("optional worker confinement is unavailable here — {DOCS}"),
        )
        .with_id("environment.sandbox");
    }
    if probe.available {
        CheckResult::ok(
            GROUP_ENVIRONMENT,
            "sandbox",
            format!(
                "{} available for optional worker confinement",
                probe.backend
            ),
        )
        .with_id("environment.sandbox")
    } else {
        CheckResult::warn(
            GROUP_ENVIRONMENT,
            "sandbox",
            format!("{} not found on PATH", probe.backend),
            format!(
                "install {} to optionally confine agents to their worktree — {DOCS}",
                probe.backend
            ),
        )
        .with_id("environment.sandbox")
    }
}

/// Reports declared modes; a declaration is never shown as verified. Fails
/// only where a launch would be refused.
#[must_use]
pub fn check_sandbox_mode(probe: &SandboxModeProbe) -> Vec<CheckResult> {
    const GUIDE: &str = "see the FS-scoped sandbox guide (Sandboxed full-auto workers)";
    if probe.workers.is_empty() {
        return vec![
            CheckResult::ok(
                GROUP_CLIS,
                "sandbox mode",
                "no default_cli, spec or preset worker CLI configured to report",
            )
            .with_id("clis.sandbox-mode"),
        ];
    }
    probe
        .workers
        .iter()
        .map(|worker| {
            let cli = &worker.cli;
            let row_id = match &worker.profile {
                Some(profile) => {
                    format!("clis.sandbox-mode-{}-{}", id_slug(cli), id_slug(profile))
                }
                None => format!("clis.sandbox-mode-{}", id_slug(cli)),
            };
            let name = match &worker.profile {
                Some(profile) => format!("sandbox mode: {cli} (profile {profile})"),
                None => format!("sandbox mode: {cli}"),
            };
            if let Some(refusal) = &worker.refusal {
                return CheckResult::fail(
                    GROUP_CLIS,
                    name,
                    format!("{cli}: a launch would be refused — {refusal}"),
                    format!("set [clis.{cli}].approval_args to flags that keep the sandbox on — {GUIDE}"),
                )
.with_id(&row_id);
            }
            let full_auto = worker.full_auto.unwrap_or(probe.full_auto);
            let runs_at = match &worker.profile {
                Some(profile) => format!("worker profile `{profile}` runs at approval = \"full-auto\""),
                None => "workers run at agent_approval = \"full-auto\"".to_string(),
            };
            match (&worker.declared, &worker.wrapper_agent_binary, full_auto) {
                (Some(mode), Some(binary), _) => CheckResult::warn(
                    GROUP_CLIS,
                    name,
                    format!(
                        "{cli}: {mode} (declared, not verified) — but `command` is the agent \
                         CLI `{binary}` itself, not a sandbox wrapper"
                    ),
                    format!("point [clis.{cli}] command at the wrapper script — {GUIDE}"),
                )
.with_id(&row_id),
                (Some(mode), None, true) => CheckResult::warn(
                    GROUP_CLIS,
                    name,
                    format!(
                        "{cli}: {mode} (declared, not verified) — {runs_at}, so nothing but \
                         that sandbox confines them"
                    ),
                    format!("confirm the sandbox actually confines `{cli}`; git-paw does not check it — {GUIDE}"),
                )
.with_id(&row_id),
                (Some(mode), None, false) => {
                    CheckResult::ok(GROUP_CLIS, name, format!("{cli}: {mode} (declared)"))
.with_id(&row_id)
                }
                (None, _, false) => CheckResult::ok(GROUP_CLIS, name, format!("{cli}: none"))
.with_id(&row_id),
                (None, _, true) => CheckResult::warn(
                    GROUP_CLIS,
                    name,
                    format!("{cli}: none — {runs_at} with no declared sandbox"),
                    format!(
                        "confine `{cli}` and declare it with [clis.{cli}] sandbox = \"wrapper\" \
                         or \"native\" — {GUIDE}"
                    ),
                )
.with_id(&row_id),
            }
        })
        .collect()
}

/// CLI-availability check: the detected roster, or the `NoCLIsFound` launch
/// condition surfaced early as a ⚠.
#[must_use]
pub fn check_clis(clis: &[CliProbe]) -> Vec<CheckResult> {
    if clis.is_empty() {
        return vec![
            CheckResult::warn(
                GROUP_CLIS,
                "detected CLIs",
                "no AI CLI resolved on PATH — a launch would fail with `No AI CLIs found`",
                "install an AI CLI (claude, codex, agy, …), or register one with \
             `git paw add-cli <name> <command>` / a `[clis.<name>]` config entry",
            )
            .with_id("clis.detected"),
        ];
    }
    let listed = clis
        .iter()
        .map(|c| {
            if c.custom {
                format!("{} (custom)", c.name)
            } else {
                c.name.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(", ");
    vec![
        CheckResult::ok(
            GROUP_CLIS,
            "detected CLIs",
            format!("{} available: {listed}", clis.len()),
        )
        .with_id("clis.detected"),
    ]
}

/// One row per CLI id the configuration names: ✓ with the resolved path, or
/// ⚠ naming the keys and files that set it, with a remedy.
#[must_use]
pub fn check_configured_clis(entries: &[ConfiguredCliProbe]) -> Vec<CheckResult> {
    // Two ids can share a slug (`claude_oss`, `claude-oss`); a later one gets
    // a numeric suffix so every row id stays unique.
    let mut seen: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    entries
        .iter()
        .map(|entry| {
            let slug = id_slug(&entry.id);
            let count = seen.entry(slug.clone()).or_insert(0);
            *count += 1;
            let row_id = if *count == 1 {
                format!("clis.configured-{slug}")
            } else {
                format!("clis.configured-{slug}-{count}")
            };
            if let Some(path) = &entry.resolved {
                return CheckResult::ok(
                    GROUP_CLIS,
                    entry.id.clone(),
                    format!("resolves to {path}"),
                )
                .with_id(&row_id);
            }
            let from = entry
                .sources
                .iter()
                .map(|s| format!("{} in {}", s.key, s.file))
                .collect::<Vec<_>>()
                .join(", ");
            CheckResult::warn(
                GROUP_CLIS,
                entry.id.clone(),
                format!(
                    "{} (from {from}) does not resolve on this machine",
                    entry.id
                ),
                format!(
                    "install it, set `[clis.{}] command` to where it lives here, \
                     or pass `--cli`",
                    entry.id
                ),
            )
            .with_id(&row_id)
        })
        .collect()
}

/// One row per `[clis.*]` entry: ✗ when a launch would refuse it as an
/// ambiguous PATH shim, so doctor is never green while `start` refuses.
#[must_use]
pub fn check_cli_identities(entries: &[CliIdentityProbe]) -> Vec<CheckResult> {
    entries
        .iter()
        .map(|entry| {
            let name = format!("[clis.{}]", entry.id);
            let row_id = format!("clis.identity-{}", id_slug(&entry.id));
            match &entry.ambiguity {
                None => {
                    CheckResult::ok(GROUP_CLIS, name, "launches unambiguously").with_id(&row_id)
                }
                Some(error) => CheckResult::fail(
                    GROUP_CLIS,
                    name,
                    error.clone(),
                    format!(
                        "rename the [clis.{id}] key, or set [clis.{id}] command to the full \
                         path of the executable you mean",
                        id = entry.id
                    ),
                )
                .with_id(&row_id),
            }
        })
        .collect()
}

/// Config checks: each file loads, the resolved worktree placement, the
/// schema version, and the shared validator's warnings for each file.
#[must_use]
pub fn check_config(probe: &ConfigProbe) -> Vec<CheckResult> {
    use crate::config::validate::{ConfigKind, Severity};
    let mut checks = Vec::new();
    let file = |kind| probe.files.iter().find(|f| f.kind == kind);
    let has_error =
        |kind| file(kind).is_some_and(|f| f.findings.iter().any(|x| x.severity == Severity::Error));

    if let Some(global) = file(ConfigKind::Global).filter(|_| has_error(ConfigKind::Global)) {
        checks.push(file_error_check(
            global,
            "global config",
            "config.global-file",
        ));
    }

    if let Some(repo) = file(ConfigKind::Repo).filter(|_| has_error(ConfigKind::Repo)) {
        checks.push(file_error_check(repo, "config.toml", "config.file"));
    } else if let Some(error) = probe
        .parse_error
        .as_ref()
        .filter(|_| !has_error(ConfigKind::Global))
    {
        checks.push(
            CheckResult::fail(
                GROUP_CONFIG,
                "config.toml",
                format!("could not be loaded: {error}"),
                format!(
                    "fix the TOML syntax in {} (or move it aside to fall back to built-in \
                     defaults)",
                    probe.path
                ),
            )
            .with_id("config.file"),
        );
    } else if probe.present {
        checks.push(
            CheckResult::ok(
                GROUP_CONFIG,
                "config.toml",
                format!("{} parses", probe.path),
            )
            .with_id("config.file"),
        );
    } else {
        checks.push(
            CheckResult::warn(
                GROUP_CONFIG,
                "config.toml",
                format!(
                    "{} does not exist \u{2014} running on built-in defaults",
                    probe.path
                ),
                "run `git paw init` to create it",
            )
            .with_id("config.file"),
        );
    }

    checks.push(if probe.parse_error.is_some() {
        CheckResult::not_evaluated(
            GROUP_CONFIG,
            "worktree placement",
            "config.worktree-placement",
        )
    } else {
        CheckResult::ok(
            GROUP_CONFIG,
            "worktree placement",
            match probe.placement {
                WorktreePlacement::Child => {
                    "child \u{2014} worktrees live in <repo>/.git-paw/worktrees/".to_string()
                }
                WorktreePlacement::Sibling => {
                    "sibling \u{2014} worktrees live beside the repository".to_string()
                }
            },
        )
        .with_id("config.worktree-placement")
    });

    if probe.present {
        checks.push(check_schema_version(probe));
    }

    checks.extend(file_warning_checks(probe));
    checks
}

/// One \u{26a0} check per config file with warning findings, naming each.
fn file_warning_checks(probe: &ConfigProbe) -> Vec<CheckResult> {
    use crate::config::validate::{ConfigKind, Severity};
    let mut checks = Vec::new();
    for (kind, name, id) in [
        (
            ConfigKind::Global,
            "global config fields",
            "config.global-fields",
        ),
        (ConfigKind::Repo, "config.toml fields", "config.fields"),
    ] {
        let Some(f) = probe.files.iter().find(|f| f.kind == kind) else {
            continue;
        };
        let warnings: Vec<_> = f
            .findings
            .iter()
            .filter(|x| x.severity == Severity::Warning)
            .collect();
        // A version-1 key's remedy, `git paw config migrate`, fixes the most,
        // so it leads when the file has one.
        let Some(first) = warnings
            .iter()
            .find(|w| w.remedy.contains(crate::config::validate::MIGRATE_COMMAND))
            .or(warnings.first())
        else {
            continue;
        };
        let messages: Vec<&str> = warnings.iter().map(|w| w.message.as_str()).collect();
        checks.push(
            CheckResult::warn(
                GROUP_CONFIG,
                name,
                format!("{}: {}", f.path, messages.join("; ")),
                file_remedy(f, &first.remedy),
            )
            .with_id(id),
        );
    }

    checks
}

/// The \u{2717} check for a config file with at least one error finding.
fn file_error_check(file: &ConfigFileProbe, name: &str, id: &str) -> CheckResult {
    use crate::config::validate::Severity;
    let errors: Vec<_> = file
        .findings
        .iter()
        .filter(|x| x.severity == Severity::Error)
        .collect();
    let first = errors[0];
    CheckResult::fail(
        GROUP_CONFIG,
        name,
        format!("{} could not be loaded: {}", file.path, first.message),
        file_remedy(file, &first.remedy),
    )
    .with_id(id)
}

/// `remedy` when `file` has one finding; a pointer at `git paw config check`
/// when it has several.
fn file_remedy(file: &ConfigFileProbe, remedy: &str) -> String {
    if file.findings.len() > 1 {
        format!(
            "{remedy}; run `git paw config check` for the full list of {} findings in {}",
            file.findings.len(),
            file.path
        )
    } else {
        remedy.to_string()
    }
}

/// Schema-version check for the repo config: the declared or implicit
/// version, or a failure with a remedy when the binary cannot read it.
fn check_schema_version(probe: &ConfigProbe) -> CheckResult {
    use crate::config::migrate::{CURRENT_CONFIG_VERSION, VersionError};
    match (&probe.version_error, probe.version) {
        (Some(VersionError::Unsupported(v)), _) => CheckResult::fail(
            GROUP_CONFIG,
            "schema version",
            format!(
                "{} declares version {v}; this git-paw supports up to version \
                 {CURRENT_CONFIG_VERSION}",
                probe.path
            ),
            "upgrade git-paw to a release that reads this config version",
        ),
        (Some(VersionError::Invalid(raw)), _) => CheckResult::fail(
            GROUP_CONFIG,
            "schema version",
            format!("{} declares an invalid version {raw}", probe.path),
            format!(
                "set `version = {CURRENT_CONFIG_VERSION}` in {} (a positive integer), \
                 or remove the key",
                probe.path
            ),
        ),
        (None, Some(v)) => CheckResult::ok(GROUP_CONFIG, "schema version", format!("version {v}")),
        (None, None) => CheckResult::ok(
            GROUP_CONFIG,
            "schema version",
            "version 1 (implicit — no `version` key)",
        ),
    }
}

/// Spec-system check: the explicitly resolved format and how many specs it
/// discovered, or actionable guidance when nothing is configured.
#[must_use]
pub fn check_spec_system(probe: &SpecSystemProbe) -> Vec<CheckResult> {
    let Some(spec_type) = probe.resolved_type.as_deref() else {
        return vec![
            CheckResult::warn(
                GROUP_SPEC_SYSTEM,
                "spec system",
                "no spec system configured — spec-driven launch is unavailable",
                "add a [specs] section to .git-paw/config.toml \
             (type = \"openspec\" | \"markdown\" | \"speckit\" | \"superpowers\") \
             or pass --specs-format",
            )
            .with_id("spec-system.format"),
        ];
    };

    if let Some(error) = &probe.scan_error {
        return vec![
            CheckResult::warn(
                GROUP_SPEC_SYSTEM,
                "spec system",
                format!("{spec_type} is configured but could not be scanned: {error}"),
                "correct the [specs] `dir`/`type` in .git-paw/config.toml so the \
             spec directory resolves",
            )
            .with_id("spec-system.format"),
        ];
    }

    let count = probe.spec_count.unwrap_or(0);
    vec![
        CheckResult::ok(
            GROUP_SPEC_SYSTEM,
            "spec system",
            format!("{spec_type} — {count} spec(s) discovered"),
        )
        .with_id("spec-system.format"),
    ]
}

/// Spec-worker CLI check (GP-10): surfaces the CLI spec-driven worker panes
/// would resolve to, and warns when a configured `default_spec_cli` is never
/// actually reachable by any discovered spec — the silent divergence that let
/// `--supervisor --specs` launch an unexpected (potentially unsandboxed) CLI
/// while doctor stayed green.
///
/// Degrades to informational rather than warning when there is nothing to
/// verify against: no `default_spec_cli` configured, or no specs discovered.
#[must_use]
pub fn check_spec_cli(probe: &SpecCliProbe) -> CheckResult {
    let Some(default_spec_cli) = &probe.configured_default_spec_cli else {
        return CheckResult::ok(
            GROUP_SPEC_SYSTEM,
            "spec-worker CLI",
            "no default_spec_cli configured — spec workers fall back to default_cli \
             or the interactive picker",
        )
        .with_id("spec-system.spec-worker-cli");
    };

    if probe.discovered_spec_count == 0 {
        return CheckResult::ok(
            GROUP_SPEC_SYSTEM,
            "spec-worker CLI",
            format!(
                "default_spec_cli = \"{default_spec_cli}\" (no specs discovered to verify against)"
            ),
        )
        .with_id("spec-system.spec-worker-cli");
    }

    if probe
        .resolved_clis
        .iter()
        .any(|cli| cli == default_spec_cli)
    {
        CheckResult::ok(
            GROUP_SPEC_SYSTEM,
            "spec-worker CLI",
            format!(
                "spec-driven worker panes resolve to \"{default_spec_cli}\", matching default_spec_cli"
            ),
        )
.with_id("spec-system.spec-worker-cli")
    } else {
        CheckResult::warn(
            GROUP_SPEC_SYSTEM,
            "spec-worker CLI",
            format!(
                "default_spec_cli = \"{default_spec_cli}\" is configured, but discovered specs \
                 resolve to {} instead",
                probe.resolved_clis.join(", ")
            ),
            "every discovered spec pins its own `paw_cli`, overriding default_spec_cli — \
             confirm this is intentional, or drop the per-spec overrides so default_spec_cli \
             applies",
        )
        .with_id("spec-system.spec-worker-cli")
    }
}

/// The workflow command the boot task prompt for `backend` instructs a
/// spec-driven agent to run, or `None` when that prompt names no command.
///
/// Reads the launch's own entry-point selector
/// ([`crate::task_prompts::workflow_command`]) rather than keeping a second
/// per-backend match: the command this check probes for reachability is, by
/// construction, the command the launch will submit. A format whose entry
/// point changes — or a new [`SpecBackendKind`](crate::specs::SpecBackendKind)
/// variant — cannot leave the doctor reporting on a command nothing types.
#[must_use]
fn instructed_workflow_command(backend: crate::specs::SpecBackendKind) -> Option<&'static str> {
    crate::task_prompts::workflow_command(backend)
}

/// Where an agent CLI keeps its definitions of `command`, as repo-relative
/// paths; empty when git-paw does not know that CLI's layout (design D2).
///
/// A row is added only after the locations are verified against a real install
/// of the spec tool for that CLI — guessing a path would produce a false
/// warning about a definition that never lived there. Unknown CLIs are
/// reported as unverified instead.
///
/// Keyed by provider family, not CLI name: a `[clis.<name>]` variant of a
/// family (for example one pinned to a model) keeps its definitions where
/// the family's CLI does.
fn workflow_definition_locations(
    family: crate::agent_cli::CliFamily,
    command: &str,
) -> &'static [&'static str] {
    match (family, command) {
        // Verified against this repository's OpenSpec install for Claude Code.
        (crate::agent_cli::CliFamily::Claude, "/opsx:apply") => &[
            ".claude/commands/opsx/apply.md",
            ".claude/skills/openspec-apply-change/SKILL.md",
        ],
        _ => &[],
    }
}

/// Per-CLI verdict of the spec-workflow reachability rule (design D1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorkflowReach {
    /// A definition is committed, or placement is `child` and one exists at
    /// the repository root.
    Reachable,
    /// Locations are known but no definition reaches the worktrees.
    Unreachable,
    /// git-paw does not know where this CLI keeps the definition.
    Unverified,
}

/// Applies the reachability rule to one CLI's probed locations.
fn workflow_reach(cli: &WorkflowCliProbe, placement: WorktreePlacement) -> WorkflowReach {
    if cli.locations.is_empty() {
        return WorkflowReach::Unverified;
    }
    let committed = cli.locations.iter().any(|l| l.committed);
    let at_root = cli.locations.iter().any(|l| l.present);
    if committed || (placement == WorktreePlacement::Child && at_root) {
        WorkflowReach::Reachable
    } else {
        WorkflowReach::Unreachable
    }
}

/// Renders `cli` as `name (checked a, b)` for the report's detail line.
fn workflow_cli_summary(cli: &WorkflowCliProbe) -> String {
    let paths: Vec<&str> = cli.locations.iter().map(|l| l.path.as_str()).collect();
    format!("{} (checked {})", cli.cli, paths.join(", "))
}

/// Spec-workflow reachability check (GP-30): whether the workflow command the
/// boot task prompt instructs spec-driven agents to run can be found from where
/// worktrees are placed.
///
/// A worktree is populated from a commit, so an uncommitted command definition
/// at the repository root is invisible to a sibling worktree — the agent then
/// silently replaces the spec workflow with an ad-hoc one. Child placement puts
/// the worktree under the root, where the CLI's ancestor search still finds it.
///
/// Never ✗: an unreachable workflow degrades a launch, it does not block one.
/// A CLI whose definition locations git-paw does not know is ⚠, not ✓.
#[must_use]
pub fn check_spec_workflow(probe: &SpecWorkflowProbe) -> CheckResult {
    const NAME: &str = "spec workflow";

    let Some(command) = probe.command.as_deref() else {
        let detail = match probe.resolved_format.as_deref() {
            Some(format) => format!("{format} — the format declares no workflow entry point"),
            None => "no spec system configured — the format declares no workflow entry point"
                .to_string(),
        };
        return CheckResult::ok(GROUP_SPEC_SYSTEM, NAME, detail).with_id("spec-system.workflow");
    };

    if probe.clis.is_empty() {
        return CheckResult::ok(
            GROUP_SPEC_SYSTEM,
            NAME,
            format!("{command} is instructed, but no spec-driven worker CLI resolves to check"),
        )
        .with_id("spec-system.workflow");
    }

    let mut reachable = Vec::new();
    let mut unreachable = Vec::new();
    let mut unverified = Vec::new();
    for cli in &probe.clis {
        match workflow_reach(cli, probe.placement) {
            WorkflowReach::Reachable => reachable.push(cli.cli.clone()),
            WorkflowReach::Unreachable => unreachable.push(workflow_cli_summary(cli)),
            WorkflowReach::Unverified => unverified.push(cli.cli.clone()),
        }
    }

    if !unreachable.is_empty() {
        return CheckResult::warn(
            GROUP_SPEC_SYSTEM,
            NAME,
            format!(
                "{command} is instructed by the boot task prompt but is unreachable from \
                 {} worktrees for {}",
                placement_word(probe.placement),
                unreachable.join("; ")
            ),
            match probe.placement {
                // Under sibling placement the definitions exist but do not
                // travel; under child placement they are simply not there, so
                // pointing at `child` again would contradict the detail.
                WorktreePlacement::Sibling => format!(
                    "commit the {command} definitions so every new worktree checks them out, \
                     or set worktree_placement = \"child\" in .git-paw/config.toml so worktrees \
                     sit under the repository root"
                ),
                WorktreePlacement::Child => format!(
                    "install the {command} definitions at the repository root with your spec \
                     tool, and commit them so every new worktree checks them out"
                ),
            },
        )
        .with_id("spec-system.workflow");
    }

    // Name the CLIs the verdict actually covers: "reachable from every
    // worktree" alongside "could not be verified for X" would read as a
    // claim about X too.
    let mut detail = if reachable.is_empty() {
        format!("{command} is instructed by the boot task prompt")
    } else {
        format!(
            "{command} is reachable from every worktree for {}",
            reachable.join(", ")
        )
    };
    if unverified.is_empty() {
        return CheckResult::ok(GROUP_SPEC_SYSTEM, NAME, detail).with_id("spec-system.workflow");
    }
    let _ = write!(
        detail,
        "; reachability could not be verified for {} (git-paw does not know where that CLI \
         keeps command definitions)",
        unverified.join(", ")
    );
    // A check git-paw could not make must not read as passed.
    CheckResult::warn(
        GROUP_SPEC_SYSTEM,
        NAME,
        detail,
        format!(
            "make sure every worktree can find the {command} definitions: list each of that \
             CLI's command definition files under [worktree.env] copy in .git-paw/config.toml \
             (one entry per file), or commit them"
        ),
    )
    .with_id("spec-system.workflow")
}

/// The adjective for a placement, for the warning's prose.
fn placement_word(placement: WorktreePlacement) -> &'static str {
    match placement {
        WorktreePlacement::Sibling => "sibling",
        WorktreePlacement::Child => "child",
    }
}

/// Bundled-scripts checks: each root package's `SKILL.md` present and current
/// with the config, each package helper present, executable and matching the
/// running binary's embedded copy (✗/✗/⚠), the compatibility copies (⚠
/// only), one "not initialised" line when there is no config, and the Python 3
/// interpreter the helpers need.
#[must_use]
pub fn check_bundled_scripts(probe: &BundledScriptsProbe) -> Vec<CheckResult> {
    const REINSTALL: &str = "run `git paw init` to (re)install the bundled skill packages";
    const RERENDER: &str = "run `git paw start` or `git paw init` to re-render it from the \
                            current config";

    let mut checks: Vec<CheckResult> = Vec::new();
    if probe.initialised && probe.staleness_not_evaluated {
        checks.push(CheckResult::not_evaluated(
            GROUP_BUNDLED_SCRIPTS,
            "rendered skills",
            "bundled-scripts.rendered-skills",
        ));
    }
    if probe.initialised {
        for package in &probe.packages {
            let dir = format!("{}/{}", crate::skills::INSTALL_DIR, package.name);
            let package_id = format!("bundled-scripts.package-{}", id_slug(package.name));
            checks.push(if !package.skill_md_present {
                CheckResult::fail(
                    GROUP_BUNDLED_SCRIPTS,
                    package.name,
                    format!("{dir}/SKILL.md is missing"),
                    REINSTALL,
                )
                .with_id(&package_id)
            } else if !package.stale.is_empty() {
                CheckResult::warn(
                    GROUP_BUNDLED_SCRIPTS,
                    package.name,
                    format!(
                        "{} is stale — it differs from what the current config renders",
                        package.stale.join(", ")
                    ),
                    RERENDER,
                )
                .with_id(&package_id)
            } else if probe.staleness_not_evaluated {
                CheckResult::ok(
                    GROUP_BUNDLED_SCRIPTS,
                    package.name,
                    format!("installed at {dir}/"),
                )
                .with_id(&package_id)
            } else {
                CheckResult::ok(
                    GROUP_BUNDLED_SCRIPTS,
                    package.name,
                    format!("installed at {dir}/, rendered from the current config"),
                )
                .with_id(&package_id)
            });
            checks.extend(package.scripts.iter().map(|script| {
                script_check(
                    script,
                    &format!("bundled-scripts.script-{}", id_slug(script.name)),
                    script.name,
                    REINSTALL,
                    true,
                )
            }));
        }
        // Nothing bundled invokes the compatibility path, so a missing or
        // stale copy only warns.
        checks.extend(probe.compatibility.iter().map(|script| {
            script_check(
                script,
                &format!("bundled-scripts.compat-{}", id_slug(script.name)),
                &format!("{} (compatibility copy)", script.name),
                REINSTALL,
                false,
            )
        }));
    } else {
        checks.push(
            CheckResult::warn(
                GROUP_BUNDLED_SCRIPTS,
                "packages",
                "not initialised — no .git-paw/config.toml, so the bundled skill packages \
             and helpers were not checked",
                "run `git paw init`",
            )
            .with_id("bundled-scripts.packages"),
        );
    }

    checks.push(match &probe.python3 {
        Some(found) => CheckResult::ok(GROUP_BUNDLED_SCRIPTS, "python3", found.clone())
            .with_id("bundled-scripts.python3"),
        None => CheckResult::warn(
            GROUP_BUNDLED_SCRIPTS,
            "python3",
            "no Python 3 interpreter on PATH — the bundled helper scripts need one",
            "install Python 3 (`brew install python` on macOS, `apt install python3` \
             on Linux); core start/add/remove keeps working without it",
        )
        .with_id("bundled-scripts.python3"),
    });

    checks
}

/// One helper-script line. A missing or non-executable script is ✗ when
/// `missing_fails` (a package helper) and ⚠ otherwise (a compatibility copy);
/// a stale one is always ⚠.
fn script_check(
    script: &ScriptProbe,
    id: &str,
    name: &str,
    remedy: &str,
    missing_fails: bool,
) -> CheckResult {
    let missing = |detail: String| {
        if missing_fails {
            CheckResult::fail(GROUP_BUNDLED_SCRIPTS, name, detail, remedy).with_id(id)
        } else {
            CheckResult::warn(GROUP_BUNDLED_SCRIPTS, name, detail, remedy).with_id(id)
        }
    };
    if !script.present {
        missing(format!("{} is missing", script.path))
    } else if !script.executable {
        missing(format!("{} is not executable", script.path))
    } else if script.matches_embedded {
        CheckResult::ok(
            GROUP_BUNDLED_SCRIPTS,
            name,
            format!(
                "{} — installed, executable, matches this binary",
                script.path
            ),
        )
        .with_id(id)
    } else {
        CheckResult::warn(
            GROUP_BUNDLED_SCRIPTS,
            name,
            format!(
                "{} differs from this binary's embedded version",
                script.path
            ),
            remedy,
        )
        .with_id(id)
    }
}

/// `skill sources` check: names where each bundled skill resolves from. ✗ when
/// an override fails to load (a launch would fail the same way), ⚠ when a
/// `cli-setup` override directory is present and ignored, ✓ otherwise.
#[must_use]
pub fn check_skill_sources(probe: &SkillSourcesProbe) -> CheckResult {
    const NAME: &str = "skill sources";
    let describe = |source: &SkillSource| match source {
        SkillSource::Embedded => "embedded".to_string(),
        SkillSource::Repo(path) => format!("repo {}", path.display()),
        SkillSource::User(path) => format!("user {}", path.display()),
        SkillSource::Broken { path, error } => match path {
            Some(path) => format!("broken override {} ({error})", path.display()),
            None => format!("broken override ({error})"),
        },
    };
    let listing = probe
        .skills
        .iter()
        .map(|(name, source)| format!("{name}: {}", describe(source)))
        .collect::<Vec<_>>()
        .join("; ");

    let broken: Vec<String> = probe
        .skills
        .iter()
        .filter_map(|(name, source)| match source {
            SkillSource::Broken { path, .. } => Some(match path {
                Some(path) => format!("{name} at {}", path.display()),
                None => name.clone(),
            }),
            _ => None,
        })
        .collect();
    if !broken.is_empty() {
        return CheckResult::fail(
            GROUP_BUNDLED_SCRIPTS,
            NAME,
            listing,
            format!(
                "fix or remove the skill override ({}) — `git paw start` fails on it too",
                broken.join(", ")
            ),
        )
        .with_id("bundled-scripts.skill-sources");
    }
    if !probe.ignored_overrides.is_empty() {
        let dirs = probe
            .ignored_overrides
            .iter()
            .map(|d| d.display().to_string())
            .collect::<Vec<_>>()
            .join(", ");
        return CheckResult::warn(
            GROUP_BUNDLED_SCRIPTS,
            NAME,
            format!("{listing}; ignored cli-setup override: {dirs} (cli-setup is not overridable)"),
            format!("remove {dirs} — it has no effect"),
        )
        .with_id("bundled-scripts.skill-sources");
    }
    CheckResult::ok(GROUP_BUNDLED_SCRIPTS, NAME, listing).with_id("bundled-scripts.skill-sources")
}

/// Broker check: the configured address is free or already serving a broker,
/// or the informational pure-manual baseline when the broker is disabled.
#[must_use]
pub fn check_broker(probe: &BrokerProbe) -> Vec<CheckResult> {
    if !probe.enabled {
        return vec![
            CheckResult::ok(
                GROUP_BROKER,
                "broker",
                "disabled — the pure-manual baseline (no agent coordination, no dashboard feed)",
            )
            .with_id("broker.port"),
        ];
    }

    let address = format!("{}:{} ({} port)", probe.bind, probe.port, probe.port_source);
    // A held derived port does not refuse a start: it steps past it.
    let derived = probe.port_source == crate::config::PortSource::Derived;
    let held_remedy = |pinned: &str| {
        if derived {
            "nothing to fix: `git paw start` steps to the next free port in 9120\u{2013}9919; \
             set `[broker] port` to choose one"
                .to_string()
        } else {
            pinned.to_string()
        }
    };
    vec![match probe.port_state {
        PortState::Free => CheckResult::ok(
            GROUP_BROKER,
            "broker",
            format!("enabled — {address} is free to bind"),
        )
        .with_id("broker.port"),
        PortState::LiveBroker => CheckResult::ok(
            GROUP_BROKER,
            "broker",
            format!("enabled — a git-paw broker is already reachable at {address}"),
        )
        .with_id("broker.port"),
        PortState::OtherRepo => CheckResult::warn(
            GROUP_BROKER,
            "broker",
            format!("enabled — {address} is held by another repository's git-paw broker"),
            held_remedy(
                "set a distinct `[broker] port` in .git-paw/config.toml for one of the repositories",
            ),
        )
        .with_id("broker.port"),
        PortState::Foreign => CheckResult::warn(
            GROUP_BROKER,
            "broker",
            format!("enabled — {address} is held by another service"),
            held_remedy("stop that service, or set a free `[broker] port` in .git-paw/config.toml"),
        )
        .with_id("broker.port"),
        PortState::Unknown => CheckResult::warn(
            GROUP_BROKER,
            "broker",
            format!("enabled — the probe of {address} timed out"),
            "re-run doctor; if it keeps timing out, set a different `[broker] port`",
        )
        .with_id("broker.port"),
    }]
}

/// The orchestrator package's `sweep.sh`, relative to the repository root.
fn sweep_helper_path() -> String {
    crate::skills::helper_invocation_path("sweep.sh").unwrap_or_default()
}

/// Coordination checks: every configured gate command resolves on `PATH`, and
/// `sweep.sh` is installed.
///
/// The verbs probed come from the operator's `[orchestrator.gates]`
/// configuration — the resolved stack preset — so the check stays
/// project-agnostic and never assumes git-paw's own toolchain (design D7).
#[must_use]
pub fn check_supervisor(probe: &SupervisorProbe) -> Vec<CheckResult> {
    if !probe.enabled {
        return vec![
            CheckResult::ok(
                GROUP_COORDINATION,
                "coordinated mode",
                "not the default — sessions start bare unless `--coordinated` is passed",
            )
            .with_id("coordination.mode"),
        ];
    }

    let mut checks = Vec::new();

    if probe.gates.is_empty() {
        checks.push(
            CheckResult::ok(
                GROUP_COORDINATION,
                "gate commands",
                "none configured — the five-gate verification runs its manual steps only",
            )
            .with_id("coordination.gate-commands"),
        );
    } else {
        for gate in &probe.gates {
            let gate_id = format!("coordination.gate-{}", id_slug(gate.label));
            if gate.on_path {
                checks.push(
                    CheckResult::ok(
                        GROUP_COORDINATION,
                        gate.label,
                        format!("`{}` — `{}` is on PATH", gate.command, gate.binary),
                    )
                    .with_id(&gate_id),
                );
            } else {
                checks.push(
                    CheckResult::fail(
                        GROUP_COORDINATION,
                        gate.label,
                        format!("`{}` — `{}` is not on PATH", gate.command, gate.binary),
                        format!(
                            "install `{}`, or point `[orchestrator.gates] {}` at a command this \
                         machine has",
                            gate.binary, gate.label
                        ),
                    )
                    .with_id(&gate_id),
                );
            }
        }
    }

    checks.push(if probe.sweep_installed {
        CheckResult::ok(
            GROUP_COORDINATION,
            "sweep.sh",
            format!("{} is installed", sweep_helper_path()),
        )
        .with_id("coordination.sweep-sh")
    } else {
        CheckResult::fail(
            GROUP_COORDINATION,
            "sweep.sh",
            format!(
                "{} is missing — the orchestrator helper cannot run",
                sweep_helper_path()
            ),
            "run `git paw init` to install it",
        )
        .with_id("coordination.sweep-sh")
    });

    if probe.unenforceable_cost_cap {
        checks.push(CheckResult::warn(
            GROUP_COORDINATION,
            "budget_max_cost",
            "budget_max_cost is set, but not every configured worker CLI reports cost — the cap \
             can never be reached",
            "cap the run with `budget_max_tokens` instead, or remove `budget_max_cost`",
        )
.with_id("coordination.budget-max-cost"));
    }

    checks
}

/// Session checks: one per drift kind of the repository's session
/// ([`crate::session::reconcile::DriftKind::ALL`]), ✓ when that kind is
/// absent; a single informational ✓ when there is no session.
#[must_use]
pub fn check_session(probe: &SessionProbe) -> Vec<CheckResult> {
    use crate::session::reconcile::{Drift, DriftKind};

    let drifts = match probe {
        SessionProbe::NoSession => {
            return vec![
                CheckResult::ok(
                    GROUP_SESSION,
                    "session state",
                    "no session to reconcile in this repository",
                )
                .with_id("session.none"),
            ];
        }
        SessionProbe::Unreadable(reason) => {
            return vec![
                CheckResult::warn(
                    GROUP_SESSION,
                    "session state",
                    format!("the session state could not be read: {reason}"),
                    "check the git-paw sessions directory is readable, then re-run \
                     `git paw doctor`",
                )
                .with_id("session.unreadable"),
            ];
        }
        SessionProbe::NewerSchemaOnly { file, declared } => {
            return vec![newer_schema_check(&file.display().to_string(), *declared)];
        }
        SessionProbe::Reconciled {
            drifts, unobserved, ..
        } => (drifts, unobserved),
    };
    let (drifts, unobserved) = drifts;

    DriftKind::ALL
        .iter()
        .map(|&kind| {
            let found: Vec<&Drift> = drifts.iter().filter(|d| d.kind() == kind).collect();
            let check = if unobserved.contains(&kind) && found.is_empty() {
                CheckResult::skipped(
                    GROUP_SESSION,
                    session_check(kind, &[]).name,
                    "not evaluated: the observation it needs could not be made (the terminal \
                     backend or the broker probe gave no answer, or git could not be asked)",
                    "check that the terminal backend, the broker and git respond, then re-run \
                     `git paw doctor`",
                )
            } else {
                session_check(kind, &found)
            };
            check.with_id(format!("session.{}", kind.slug()))
        })
        .collect()
}

/// The ✗ check for a session file from a newer schema.
fn newer_schema_check(what: &str, declared: u64) -> CheckResult {
    CheckResult::fail(
        GROUP_SESSION,
        "session schema",
        format!(
            "{what} declares schema_version {declared}; this git-paw supports {}",
            crate::session::reconcile::SUPPORTED_SESSION_SCHEMA
        ),
        "upgrade git-paw to a release that reads this session file",
    )
    .with_id("session.newer-schema")
}

/// The check for one drift kind, given every drift of that kind.
#[allow(clippy::too_many_lines)] // one arm per drift kind
fn session_check(
    kind: crate::session::reconcile::DriftKind,
    found: &[&crate::session::reconcile::Drift],
) -> CheckResult {
    use crate::session::reconcile::{Drift, DriftKind};
    let g = GROUP_SESSION;
    let list = |f: &dyn Fn(&Drift) -> Option<String>| -> String {
        found
            .iter()
            .filter_map(|d| f(d))
            .collect::<Vec<_>>()
            .join(", ")
    };

    match kind {
        DriftKind::NewerSchema => match found.first() {
            Some(Drift::NewerSchema { declared }) => {
                newer_schema_check("the session file", *declared)
            }
            _ => CheckResult::ok(
                g,
                "session schema",
                "the session file's schema is supported",
            ),
        },
        DriftKind::SessionGone => match found.first() {
            Some(Drift::SessionGone { session, status }) => CheckResult::warn(
                g,
                "terminal session",
                format!(
                    "session '{session}' is recorded {status} but its terminal session is gone"
                ),
                "run `git paw doctor --fix` then `git paw start` to recover it, or \
                 `git paw purge --stale` to discard it",
            ),
            _ => CheckResult::ok(
                g,
                "terminal session",
                "the record matches the terminal session",
            ),
        },
        DriftKind::AgentsExited => match found.first() {
            Some(Drift::AgentsExited { session }) => CheckResult::warn(
                g,
                "agent CLIs",
                format!(
                    "session '{session}' is up but its agent panes exited: every agent CLI \
                     has stopped"
                ),
                "run `git paw start` to relaunch the agent CLIs, or `git paw stop`",
            ),
            _ => CheckResult::ok(g, "agent CLIs", "no exited agent CLIs in a running session"),
        },
        DriftKind::WorktreeMissing => {
            if found.is_empty() {
                return CheckResult::ok(
                    g,
                    "recorded worktrees",
                    "every recorded worktree exists on disk",
                );
            }
            let live = found.iter().any(|d| {
                matches!(
                    d,
                    Drift::WorktreeMissing {
                        session_gone: false,
                        ..
                    }
                )
            });
            CheckResult::warn(
                g,
                "recorded worktrees",
                format!(
                    "missing on disk: {}",
                    list(&|d| match d {
                        Drift::WorktreeMissing { branch, path, .. } => {
                            Some(format!("{branch} ({})", path.display()))
                        }
                        _ => None,
                    })
                ),
                if live {
                    "stop the session (`git paw stop`), then re-run `git paw doctor --fix` to \
                     drop the entries"
                } else {
                    "run `git paw doctor --fix` to drop the entries from the session record"
                },
            )
        }
        DriftKind::RegistrationStale => {
            if found.is_empty() {
                return CheckResult::ok(
                    g,
                    "worktree registrations",
                    "git registers no missing git-paw worktree",
                );
            }
            CheckResult::warn(
                g,
                "worktree registrations",
                format!(
                    "git still registers missing worktree(s): {}",
                    list(&|d| match d {
                        Drift::RegistrationStale { path } => Some(path.display().to_string()),
                        _ => None,
                    })
                ),
                "run `git worktree prune` (`git paw doctor --fix` prunes only when nothing \
                 outside git-paw would be pruned)",
            )
        }
        DriftKind::SurfaceMissing => {
            let branches: Vec<&str> = found
                .iter()
                .filter_map(|d| match d {
                    Drift::SurfaceMissing { branch, .. } => Some(branch.as_str()),
                    _ => None,
                })
                .collect();
            if branches.is_empty() {
                return CheckResult::ok(
                    g,
                    "agent surfaces",
                    "every recorded agent has a live surface",
                );
            }
            CheckResult::warn(
                g,
                "agent surfaces",
                format!("no live surface for: {}", branches.join(", ")),
                branches
                    .iter()
                    .map(|b| format!("run `git paw remove {b}` then `git paw add {b}`"))
                    .collect::<Vec<_>>()
                    .join("; "),
            )
        }
        DriftKind::UntrackedWorktree => {
            let paths: Vec<String> = found
                .iter()
                .filter_map(|d| match d {
                    Drift::UntrackedWorktree { path } => Some(path.display().to_string()),
                    _ => None,
                })
                .collect();
            if paths.is_empty() {
                return CheckResult::ok(
                    g,
                    "untracked worktrees",
                    "every directory under .git-paw/worktrees/ is in the session record",
                );
            }
            CheckResult::warn(
                g,
                "untracked worktrees",
                format!("not in the session record: {}", paths.join(", ")),
                paths
                    .iter()
                    .map(|p| format!("inspect {p}, then `git worktree remove {p}`"))
                    .collect::<Vec<_>>()
                    .join("; "),
            )
        }
        DriftKind::BrokerUnreachable => match found.first() {
            Some(Drift::BrokerUnreachable { url }) => CheckResult::warn(
                g,
                "broker reachability",
                format!("no broker answers at {url}"),
                "run `git paw pause` then `git paw start` to restart the broker host",
            ),
            _ => CheckResult::ok(
                g,
                "broker reachability",
                "the recorded broker answers, or none is expected",
            ),
        },
        DriftKind::BrokerForeign => match found.first() {
            Some(Drift::BrokerForeign { url, repo_root }) => CheckResult::fail(
                g,
                "broker identity",
                format!(
                    "the broker at {url} serves another repository ({})",
                    repo_root.as_deref().unwrap_or("unknown")
                ),
                "set a distinct `[broker] port` in .git-paw/config.toml",
            ),
            _ => CheckResult::ok(
                g,
                "broker identity",
                "no other repository's broker holds the recorded address",
            ),
        },
        DriftKind::DiscoveryStale => match found.first() {
            Some(Drift::DiscoveryStale { reason }) => CheckResult::warn(
                g,
                "discovery file",
                reason.clone(),
                "run `git paw doctor --fix` to rewrite it from the session record",
            ),
            _ => CheckResult::ok(g, "discovery file", "the discovery file matches the record"),
        },
        DriftKind::TempLeftover => {
            if found.is_empty() {
                return CheckResult::ok(g, "temp files", "no leftover session temp files");
            }
            CheckResult::warn(
                g,
                "temp files",
                format!(
                    "{} leftover session temp file(s): {}",
                    found.len(),
                    list(&|d| match d {
                        Drift::TempLeftover { path } => Some(path.display().to_string()),
                        _ => None,
                    })
                ),
                "run `git paw doctor --fix` to delete them",
            )
        }
    }
}

/// The number of findings `git paw init` repairs: missing `.gitignore`
/// entries, missing, non-executable or stale package helpers and
/// compatibility copies, and a stale orchestrator pointer. Tracked generated
/// files are not counted: init reports them but does not untrack them.
#[must_use]
pub fn init_repairable_count(bundled: &BundledScriptsProbe, hygiene: &HygieneProbe) -> usize {
    let helpers = if bundled.initialised {
        bundled
            .packages
            .iter()
            .flat_map(|p| &p.scripts)
            .chain(&bundled.compatibility)
            .filter(|s| !(s.present && s.executable && s.matches_embedded))
            .count()
    } else {
        0
    };
    hygiene.missing_gitignore_entries.len()
        + helpers
        + usize::from(hygiene.stale_orchestrator_pointer)
}

/// Hygiene checks: one summary row when the repository setup is behind this
/// binary (`init_repairable`, from [`init_repairable_count`]), required
/// `.gitignore` entries, the orchestrator pointer, and tracked generated
/// files. Session-state findings are the Session group's ([`check_session`]).
#[must_use]
pub fn check_hygiene(probe: &HygieneProbe, init_repairable: usize) -> Vec<CheckResult> {
    let mut checks = Vec::new();

    // On top of the individual rows, which say what is wrong: one command
    // fixes them all.
    if init_repairable > 0 {
        checks.push(
            CheckResult::warn(
                GROUP_HYGIENE,
                "repository setup",
                format!(
                    "behind this git-paw version: {init_repairable} item{} that `git paw init` \
                     repairs (listed in this report)",
                    if init_repairable == 1 { "" } else { "s" }
                ),
                "run `git paw init`",
            )
            .with_id("hygiene.repository-setup"),
        );
    }

    checks.push(if probe.missing_gitignore_entries.is_empty() {
        CheckResult::ok(
            GROUP_HYGIENE,
            ".gitignore",
            "every git-paw entry is ignored",
        )
        .with_id("hygiene.gitignore")
    } else {
        CheckResult::warn(
            GROUP_HYGIENE,
            ".gitignore",
            format!(
                "missing {}: {}",
                probe.missing_gitignore_entries.len(),
                probe.missing_gitignore_entries.join(", ")
            ),
            "run `git paw init` to add the missing entries",
        )
        .with_id("hygiene.gitignore")
    });

    // Only `git paw init` rewrites the section, so a repository initialised by
    // an earlier binary keeps telling worktree agents they are the orchestrator.
    if probe.stale_orchestrator_pointer {
        checks.push(
            CheckResult::warn(
                GROUP_HYGIENE,
                "orchestrator pointer",
                "the git-paw orchestrator section in AGENTS.md is out of date (it may not scope \
             itself to the root session, so worktree agents can read it as theirs)",
                "run `git paw init` to rewrite the section",
            )
            .with_id("hygiene.orchestrator-pointer"),
        );
    } else {
        checks.push(
            CheckResult::ok(
                GROUP_HYGIENE,
                "orchestrator pointer",
                "AGENTS.md carries the current orchestrator section, or none",
            )
            .with_id("hygiene.orchestrator-pointer"),
        );
    }

    checks.push(
        match &probe.tracked_generated {
            None => CheckResult::skipped(
                GROUP_HYGIENE,
                "tracked generated files",
                "not evaluated: git could not list the index",
                "run `git ls-files .git-paw/` to see why",
            ),
            Some(tracked) if tracked.is_empty() => CheckResult::ok(
                GROUP_HYGIENE,
                "tracked generated files",
                "no file git-paw generates is tracked",
            ),
            // A warning, not a failure: the session runs, but a launch rewrites
            // these files in every worktree, where an agent can commit them.
            Some(tracked) => CheckResult::warn(
                GROUP_HYGIENE,
                "tracked generated files",
                crate::init::tracked_generated_detail(tracked),
                crate::init::tracked_generated_remedy(tracked),
            ),
        }
        .with_id("hygiene.tracked-generated"),
    );

    checks
}

/// Outcome of the optional live session-lifecycle smoke run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LiveSmokeProbe {
    /// The lifecycle completed.
    Passed,
    /// The lifecycle did not run; the payload says why.
    Skipped(String),
    /// A lifecycle step failed; the payload names it.
    Failed(String),
}

/// Live-smoke check: folds the `selftest` lifecycle verdict into the report.
///
/// A skip (typically no tmux) is ⚠, not ✗ — the static checks already report
/// a missing tmux as the hard failure, so the smoke arm never double-fails.
#[must_use]
pub fn check_live_smoke(probe: &LiveSmokeProbe) -> Vec<CheckResult> {
    vec![match probe {
        LiveSmokeProbe::Passed => CheckResult::ok(
            GROUP_LIVE_SMOKE,
            "session lifecycle",
            "start \u{2192} add \u{2192} remove \u{2192} stop completed against an isolated \
             throwaway repository",
        )
        .with_id("live-smoke.session-lifecycle"),
        LiveSmokeProbe::Skipped(reason) => CheckResult::warn(
            GROUP_LIVE_SMOKE,
            "session lifecycle",
            format!("not run: {reason}"),
            "resolve the Environment findings above, then re-run `git paw doctor --live`",
        )
        .with_id("live-smoke.session-lifecycle"),
        LiveSmokeProbe::Failed(detail) => CheckResult::fail(
            GROUP_LIVE_SMOKE,
            "session lifecycle",
            detail.clone(),
            "re-run `git paw selftest` for the full step-by-step output, then file the \
             failing step",
        )
        .with_id("live-smoke.session-lifecycle"),
    }]
}

/// One detected CLI's place in the support matrix, as `--json` reports it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SupportEntry {
    /// The binary name.
    pub binary: String,
    /// The derived tier, or `null` without one (no row, or a row below
    /// launch-only).
    pub tier: Option<&'static str>,
    /// The CLI version the row was verified against, or `null`.
    pub verified_version: Option<&'static str>,
    /// The date the row was verified on, or `null`.
    pub verified_on: Option<&'static str>,
    /// Whether the CLI came from a `[clis.*]` entry rather than the roster.
    pub custom: bool,
}

/// The support-matrix entry of each detected CLI. Reads only the compiled
/// rows: nothing is run.
#[must_use]
pub fn support_entries(clis: &[CliProbe]) -> Vec<SupportEntry> {
    support_entries_with(clis, |name| {
        crate::agent_cli::roster_entry(name).map(|e| e.support)
    })
}

/// [`support_entries`] over the rows `row_of` returns.
#[must_use]
pub fn support_entries_with(
    clis: &[CliProbe],
    row_of: impl Fn(&str) -> Option<crate::agent_cli::SupportRow>,
) -> Vec<SupportEntry> {
    clis.iter()
        .map(|cli| {
            let row = (!cli.custom).then(|| row_of(&cli.name)).flatten();
            SupportEntry {
                binary: cli.name.clone(),
                tier: row
                    .as_ref()
                    .and_then(crate::agent_cli::derive_tier)
                    .map(crate::agent_cli::Tier::word),
                verified_version: row.and_then(|r| r.verified_version),
                verified_on: row.and_then(|r| r.verified_on),
                custom: cli.custom,
            }
        })
        .collect()
}

/// One informational ✓ per detected CLI, id `clis.support-<cli>`, naming
/// its tier, verified version and date, or that it is not in the matrix.
#[must_use]
pub fn check_support(clis: &[CliProbe]) -> Vec<CheckResult> {
    check_support_entries(support_entries(clis))
}

/// The `clis.support-<cli>` checks for `entries`.
#[must_use]
pub fn check_support_entries(entries: Vec<SupportEntry>) -> Vec<CheckResult> {
    entries
        .into_iter()
        .map(|entry| {
            let detail = match (entry.custom, entry.tier, entry.verified_version) {
                (true, _, _) => "custom CLI: not in the support matrix".to_string(),
                (false, Some(tier), Some(version)) => format!(
                    "{tier} \u{00b7} verified {version} ({})",
                    entry.verified_on.unwrap_or("undated")
                ),
                (false, None, Some(version)) => format!(
                    "below launch-only \u{00b7} verified {version} ({})",
                    entry.verified_on.unwrap_or("undated")
                ),
                (false, _, None) => "not yet audited: no tier in the support matrix".to_string(),
            };
            CheckResult::ok(GROUP_CLIS, format!("{} support", entry.binary), detail)
                .with_id(format!("clis.support-{}", id_slug(&entry.binary)))
        })
        .collect()
}

/// Runs every check function over `probes`, in report order.
#[must_use]
pub fn run_checks(probes: &Probes) -> Vec<CheckResult> {
    // A config load error leaves the config-derived probes unrun; each of
    // their groups reports one "not evaluated" check instead.
    let loaded = probes.config.parse_error.is_none();
    let mut checks = check_environment(&probes.environment);
    checks.push(check_sandbox(&probes.sandbox));
    checks.extend(check_clis(&probes.clis));
    checks.extend(check_support(&probes.clis));
    if loaded {
        checks.extend(check_configured_clis(&probes.configured_clis));
        checks.extend(check_cli_identities(&probes.cli_identities));
        checks.extend(check_sandbox_mode(&probes.sandbox_mode));
        checks.push(check_approval_levels(&probes.approval_levels));
        checks.push(check_worker_user_settings(&probes.worker_user_settings));
    } else {
        checks.push(CheckResult::not_evaluated(
            GROUP_CLIS,
            "configured CLIs",
            "clis.configured",
        ));
    }
    checks.extend(crate::cli_setup::doctor::check_cli_setup(&probes.cli_setup));
    checks.extend(crate::cli_setup::doctor::check_broad_grants(
        &probes.broad_grants,
    ));
    checks.extend(crate::cli_setup::doctor::check_grant_residue(
        &probes.grant_residue,
    ));
    checks.extend(check_config(&probes.config));
    if loaded {
        checks.extend(check_spec_system(&probes.spec_system));
        checks.push(check_spec_cli(&probes.spec_cli));
        checks.push(check_spec_workflow(&probes.spec_workflow));
    } else {
        checks.push(CheckResult::not_evaluated(
            GROUP_SPEC_SYSTEM,
            "spec system",
            "spec-system.format",
        ));
    }
    checks.extend(check_bundled_scripts(&probes.bundled_scripts));
    checks.push(check_skill_sources(&probes.skill_sources));
    if loaded {
        checks.extend(check_broker(&probes.broker));
        checks.extend(check_supervisor(&probes.supervisor));
    } else {
        checks.push(CheckResult::not_evaluated(
            GROUP_BROKER,
            "broker",
            "broker.enabled",
        ));
        checks.push(CheckResult::not_evaluated(
            GROUP_COORDINATION,
            "coordinated mode",
            "coordination.mode",
        ));
    }
    checks.extend(check_session(&probes.session));
    checks.extend(check_hygiene(
        &probes.hygiene,
        init_repairable_count(&probes.bundled_scripts, &probes.hygiene),
    ));
    checks
}

// ---------------------------------------------------------------------------
// Verdict + rendering
// ---------------------------------------------------------------------------

/// Returns the worst status across `checks` — the report's overall verdict.
#[must_use]
pub fn worst_status(checks: &[CheckResult]) -> CheckStatus {
    checks
        .iter()
        .map(|c| c.status)
        .filter(|s| *s != CheckStatus::Skipped)
        .max()
        .unwrap_or(CheckStatus::Ok)
}

/// Returns the process exit code for `checks`: non-zero when any check failed,
/// zero when the worst status is a warning or better.
#[must_use]
pub fn exit_code(checks: &[CheckResult]) -> i32 {
    match worst_status(checks) {
        CheckStatus::Fail => crate::error::exit_code::ERROR,
        CheckStatus::Ok | CheckStatus::Warn | CheckStatus::Skipped => 0,
    }
}

/// Renders the grouped human-readable report.
#[must_use]
pub fn render_human(checks: &[CheckResult]) -> String {
    let mut out = String::new();
    let width = checks
        .iter()
        .map(|c| c.name.chars().count())
        .max()
        .unwrap_or(0);
    let mut current_group = "";

    for check in checks {
        if check.group != current_group {
            if !current_group.is_empty() {
                out.push('\n');
            }
            out.push_str(check.group);
            out.push('\n');
            current_group = check.group;
        }
        let _ = writeln!(
            out,
            "  {} {:width$}  {}",
            check.status.glyph(),
            check.name,
            check.detail
        );
        if let Some(remedy) = &check.remedy {
            let _ = writeln!(out, "      \u{21b3} {remedy}");
        }
    }

    let mut counts: BTreeMap<CheckStatus, usize> = BTreeMap::new();
    for check in checks {
        *counts.entry(check.status).or_default() += 1;
    }
    let _ = writeln!(
        out,
        "\n{} {} \u{00b7} {} {} \u{00b7} {} {} \u{00b7} {} {}",
        counts.get(&CheckStatus::Ok).copied().unwrap_or(0),
        CheckStatus::Ok.glyph(),
        counts.get(&CheckStatus::Warn).copied().unwrap_or(0),
        CheckStatus::Warn.glyph(),
        counts.get(&CheckStatus::Fail).copied().unwrap_or(0),
        CheckStatus::Fail.glyph(),
        counts.get(&CheckStatus::Skipped).copied().unwrap_or(0),
        CheckStatus::Skipped.glyph(),
    );

    out
}

/// Renders the machine-readable `--json` document. `repairs` is present only
/// under `--fix`.
///
/// # Errors
///
/// Returns [`PawError::SessionError`] if the report cannot be serialised.
pub fn render_json(
    checks: &[CheckResult],
    repairs: Option<&[RepairReport]>,
    support: &[SupportEntry],
) -> Result<String, PawError> {
    let report = crate::output::DoctorOutput {
        schema_version: crate::output::SCHEMA_VERSION,
        status: worst_status(checks),
        checks,
        repairs,
        support,
    };
    crate::output::render_json(&report, true)
}

// ---------------------------------------------------------------------------
// Probe layer (all I/O lives here)
// ---------------------------------------------------------------------------

/// Looks a tool up on `PATH` and reads the first line of its version banner.
fn probe_tool(binary: &str, version_arg: &str) -> ToolProbe {
    let Ok(path) = which::which(binary) else {
        return ToolProbe::default();
    };
    let version = Command::new(binary)
        .arg(version_arg)
        .output()
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| first_line(&out.stdout).or_else(|| first_line(&out.stderr)));
    ToolProbe {
        path: Some(path.display().to_string()),
        version,
    }
}

/// Returns the first non-empty line of a command's output.
fn first_line(bytes: &[u8]) -> Option<String> {
    String::from_utf8_lossy(bytes)
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .map(ToString::to_string)
}

/// Finds a Python 3 interpreter: `python3`, or a `python` that reports major
/// version 3. Returns a human-readable description of the one it found.
fn probe_python3() -> Option<String> {
    for binary in ["python3", "python"] {
        if which::which(binary).is_err() {
            continue;
        }
        // Python 2 wrote its banner to stderr; probe_tool already falls back.
        let probe = probe_tool(binary, "--version");
        let Some(banner) = probe.version.as_deref() else {
            continue;
        };
        if let Some((3, _)) = parse_version(banner) {
            return Some(format!("{banner} ({binary})"));
        }
    }
    None
}

/// Reads the schema version `raw_toml` declares: the supported version when
/// one is declared, or the reason it cannot be loaded. Text that is not TOML
/// reports neither — the parse check covers it.
fn probe_schema_version(
    raw_toml: &str,
) -> (Option<u32>, Option<crate::config::migrate::VersionError>) {
    let Ok(table) = toml::from_str::<toml::Table>(raw_toml) else {
        return (None, None);
    };
    if !table.contains_key("version") {
        return (None, None);
    }
    match crate::config::migrate::declared_version(&toml::Value::Table(table)) {
        Ok(v) => (Some(v), None),
        Err(e) => (None, Some(e)),
    }
}

/// Runs the shared validator over the global config and `repo_config`, each
/// only when present.
fn probe_config_files(repo_root: &Path, repo_config: &Path) -> Vec<ConfigFileProbe> {
    use crate::config::validate::{ConfigKind, validate_file};
    let global = crate::config::global_config_path().ok();
    global
        .map(|p| (ConfigKind::Global, p.display().to_string(), p))
        .into_iter()
        .chain([(
            ConfigKind::Repo,
            display_relative(repo_root, repo_config),
            repo_config.to_path_buf(),
        )])
        .filter_map(|(kind, display, path)| {
            let raw = std::fs::read_to_string(&path).ok()?;
            Some(ConfigFileProbe {
                kind,
                findings: validate_file(kind, &path, &raw),
                path: display,
            })
        })
        .collect()
}

/// Gathers every probed input for the repository rooted at `repo_root`.
///
/// Read-only: every operation here is a lookup, a read, or a connect-probe.
/// Returns the probes and the warnings loading the configuration produced,
/// for the caller to show.
fn collect_probes(
    repo_root: &Path,
    environment: EnvironmentProbe,
) -> (Probes, Vec<crate::config::ConfigWarning>) {
    let config_path = crate::config::repo_config_path(repo_root);
    let raw_config = std::fs::read_to_string(&config_path).ok();
    // On a load error the config-derived probes are not run: their groups
    // report "not evaluated" instead of describing the built-in defaults.
    let (config, parse_error, config_warnings) = match crate::config::load_config(repo_root, None) {
        Ok(loaded) => (Some(loaded.config), None, loaded.warnings),
        Err(e) => (None, Some(e.to_string()), Vec::new()),
    };

    let (version, version_error) = raw_config
        .as_deref()
        .map_or((None, None), probe_schema_version);
    let config_probe = ConfigProbe {
        path: display_relative(repo_root, &config_path),
        present: raw_config.is_some(),
        parse_error,
        placement: config
            .as_ref()
            .map(PawConfig::worktree_placement)
            .unwrap_or_default(),
        files: probe_config_files(repo_root, &config_path),
        version,
        version_error,
    };

    let mut probes = Probes {
        environment,
        // Without a config, detection runs with the built-in roster only.
        clis: probe_clis(config.as_ref().unwrap_or(&PawConfig::default())),
        cli_setup: probe_cli_setup(repo_root),
        broad_grants: probe_broad_grants(repo_root),
        grant_residue: probe_grant_residue(repo_root),
        bundled_scripts: probe_bundled_scripts(repo_root, config.as_ref()),
        skill_sources: probe_skill_sources(repo_root),
        session: probe_session(repo_root),
        hygiene: probe_hygiene(repo_root),
        sandbox: probe_sandbox(),
        ..Probes::default()
    };
    if let Some(config) = &config {
        let spec_cli = probe_spec_cli(config, repo_root);
        probes.spec_workflow =
            probe_spec_workflow(config, repo_root, config_probe.placement, &spec_cli);
        probes.sandbox_mode = probe_sandbox_mode(config, &spec_cli);
        probes.approval_levels = probe_approval_levels(config, &spec_cli);
        let config_dir = std::env::var("CLAUDE_CONFIG_DIR").ok();
        probes.worker_user_settings = WorkerUserSettingsProbe {
            settings_exists: config_dir
                .as_deref()
                .filter(|d| !d.is_empty())
                .is_some_and(|d| worker_settings_file(d).is_file()),
            config_dir,
            clis: worker_user_settings_clis(config, || which::which("claude").is_ok()),
        };
        probes.spec_cli = spec_cli;
        probes.cli_identities = probe_cli_identities(config);
        probes.configured_clis = probe_configured_clis(config, repo_root, &config_path);
        probes.spec_system = probe_spec_system(config, repo_root);
        probes.broker = probe_broker(config, repo_root);
        probes.supervisor = probe_supervisor(config, repo_root);
    }
    probes.config = config_probe;
    (probes, config_warnings)
}

/// Collects every CLI a worker can resolve to — `default_cli`,
/// `default_spec_cli`, each discovered spec's CLI, then each preset's CLI
/// (presets sorted by name), then each worker profile's CLI at that
/// profile's own approval level — with the sandbox mode its entry declares, the
/// refusal a launch at the effective level would hit, and whether a
/// `wrapper` is really the agent CLI itself. Reads config and `PATH` only.
fn probe_sandbox_mode(config: &PawConfig, spec_cli: &SpecCliProbe) -> SandboxModeProbe {
    let level = config
        .supervisor
        .as_ref()
        .map(crate::config::SupervisorConfig::worker_approval)
        .unwrap_or_default();
    let mut presets: Vec<_> = config.presets.iter().collect();
    presets.sort_by_key(|(name, _)| *name);
    let candidates = config
        .default_cli
        .iter()
        .chain(&config.default_spec_cli)
        .chain(&spec_cli.resolved_clis)
        .chain(presets.into_iter().map(|(_, preset)| &preset.cli));
    let mut workers: Vec<WorkerSandboxProbe> = Vec::new();
    for identity in candidates {
        let Some(id) = identity.split_whitespace().next() else {
            continue;
        };
        if workers.iter().any(|w| w.cli == id) {
            continue;
        }
        let profile = crate::agent_cli::CliProfile::resolve(id, &config.clis);
        let declared = config.clis.get(id).and_then(|e| e.sandbox.clone());
        let wrapper_agent_binary = if declared.as_deref() == Some("wrapper") {
            agent_binary_behind(&profile)
        } else {
            None
        };
        workers.push(WorkerSandboxProbe {
            cli: id.to_string(),
            declared,
            refusal: profile
                .ensure_sandbox_kept(&level)
                .err()
                .map(|e| e.to_string()),
            wrapper_agent_binary,
            profile: None,
            full_auto: None,
        });
    }
    // Every worker profile's CLI, evaluated at that profile's own level.
    for (name, entry) in config.worker_profiles() {
        let id = entry.cli.split_whitespace().next().unwrap_or(&entry.cli);
        let profile_level = entry.effective_approval(level);
        let profile = crate::agent_cli::CliProfile::resolve(id, &config.clis);
        let declared = config.clis.get(id).and_then(|e| e.sandbox.clone());
        let wrapper_agent_binary = if declared.as_deref() == Some("wrapper") {
            agent_binary_behind(&profile)
        } else {
            None
        };
        workers.push(WorkerSandboxProbe {
            cli: id.to_string(),
            declared,
            refusal: profile
                .ensure_sandbox_kept(&profile_level)
                .err()
                .map(|e| e.to_string()),
            wrapper_agent_binary,
            profile: Some(name.to_string()),
            full_auto: Some(profile_level == crate::config::ApprovalLevel::FullAuto),
        });
    }
    SandboxModeProbe {
        full_auto: level == crate::config::ApprovalLevel::FullAuto,
        workers,
    }
}

/// Collects every CLI a launch of `config` can use — the worker CLIs
/// [`probe_sandbox_mode`] enumerates, each worker and delegate profile's CLI,
/// and the orchestrator CLI the headless hand-off would run — with each level's flags from the same
/// resolution the launch builder uses, and who runs it at which level.
/// Reads config only.
fn probe_approval_levels(config: &PawConfig, spec_cli: &SpecCliProbe) -> ApprovalLevelsProbe {
    use crate::config::ApprovalLevel;
    const LEVELS: [ApprovalLevel; 4] = [
        ApprovalLevel::Manual,
        ApprovalLevel::AcceptEdits,
        ApprovalLevel::Auto,
        ApprovalLevel::FullAuto,
    ];
    let worker_level = config
        .supervisor
        .as_ref()
        .map(crate::config::SupervisorConfig::worker_approval)
        .unwrap_or_default();
    let mut presets: Vec<_> = config.presets.iter().collect();
    presets.sort_by_key(|(name, _)| *name);
    let mut uses: Vec<(String, ApprovalLevel, String)> = Vec::new();
    for identity in config
        .default_cli
        .iter()
        .chain(&config.default_spec_cli)
        .chain(&spec_cli.resolved_clis)
        .chain(presets.into_iter().map(|(_, preset)| &preset.cli))
    {
        uses.push((identity.clone(), worker_level, "workers".to_string()));
    }
    for (name, entry) in config.worker_profiles().chain(config.delegate_profiles()) {
        uses.push((
            entry.cli.clone(),
            entry.effective_approval(worker_level),
            format!("profile {name}"),
        ));
    }
    // The headless hand-off runs on `[orchestrator] cli`, else `default_cli`,
    // with or without coordination tables.
    let group = config.supervisor.clone().unwrap_or_default();
    if group.escalation.enabled
        && let Some(cli) = group.cli.as_ref().or(config.default_cli.as_ref())
    {
        uses.push((
            cli.clone(),
            group.orchestrator_approval(),
            "orchestrator".to_string(),
        ));
    }
    let mut clis: Vec<ApprovalCliProbe> = Vec::new();
    for (identity, level, who) in uses {
        let Some(id) = identity.split_whitespace().next() else {
            continue;
        };
        let index = if let Some(index) = clis.iter().position(|c| c.cli == id) {
            index
        } else {
            let profile = crate::agent_cli::CliProfile::resolve(id, &config.clis);
            clis.push(ApprovalCliProbe {
                cli: id.to_string(),
                family: profile.family(),
                levels: LEVELS
                    .iter()
                    .map(|l| ApprovalLevelRow {
                        level: *l,
                        flags: profile.approval_flags(l),
                        overridden: profile.approval_overridden(l),
                        in_effect: Vec::new(),
                    })
                    .collect(),
            });
            clis.len() - 1
        };
        if let Some(row) = clis[index].levels.iter_mut().find(|r| r.level == level)
            && !row.in_effect.contains(&who)
        {
            row.in_effect.push(who);
        }
    }
    ApprovalLevelsProbe { clis }
}

/// The worker CLIs the worker user-settings check considers: `default_cli`,
/// `default_spec_cli`, each preset's CLI (presets sorted by name) and each
/// worker profile's CLI, or the built-in `claude` when none is configured and
/// `claude_on_path` says it resolves. Reads config only.
fn worker_user_settings_clis(
    config: &PawConfig,
    claude_on_path: impl FnOnce() -> bool,
) -> Vec<WorkerUserSettingsCli> {
    let mut presets: Vec<_> = config.presets.iter().collect();
    presets.sort_by_key(|(name, _)| *name);
    let mut ids: Vec<&str> = config
        .default_cli
        .iter()
        .chain(&config.default_spec_cli)
        .chain(presets.into_iter().map(|(_, preset)| &preset.cli))
        .map(String::as_str)
        .chain(
            config
                .worker_profiles()
                .map(|(_, entry)| entry.cli.as_str()),
        )
        .filter_map(|identity| identity.split_whitespace().next())
        .collect();
    if ids.is_empty() && claude_on_path() {
        ids.push("claude");
    }
    let mut clis: Vec<WorkerUserSettingsCli> = Vec::new();
    for id in ids {
        if clis.iter().any(|c| c.cli == id) {
            continue;
        }
        clis.push(WorkerUserSettingsCli {
            cli: id.to_string(),
            family: crate::agent_cli::CliProfile::resolve(id, &config.clis).family(),
            inherit_operator_config: config
                .clis
                .get(id)
                .is_some_and(|e| e.inherit_operator_config),
        });
    }
    clis
}

/// The known agent CLI name a profile's `command` is, by its own file name
/// or the file it resolves to on `PATH` (after symlinks), or `None`.
fn agent_binary_behind(profile: &crate::agent_cli::CliProfile) -> Option<String> {
    let resolved = profile.executable().map(|p| p.canonicalize().unwrap_or(p));
    [Some(PathBuf::from(profile.command())), resolved]
        .into_iter()
        .flatten()
        .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
        .find(|name| crate::agent_cli::roster_entry(name).is_some())
}

/// Probes the current OS's FS-scoped sandbox backend on `PATH`.
///
/// `sandbox-exec` on macOS, `bwrap` on Linux/WSL; other platforms have no known
/// backend (empty). Read-only: it only resolves the binary, never runs it.
fn probe_sandbox() -> SandboxProbe {
    let backend = if cfg!(target_os = "macos") {
        "sandbox-exec"
    } else if cfg!(target_os = "linux") {
        "bwrap"
    } else {
        ""
    };
    SandboxProbe {
        backend,
        available: !backend.is_empty() && which::which(backend).is_ok(),
    }
}

/// Renders `path` relative to `repo_root` when possible, for compact output.
fn display_relative(repo_root: &Path, path: &Path) -> String {
    path.strip_prefix(repo_root)
        .unwrap_or(path)
        .display()
        .to_string()
}

/// Resolves the AI CLIs available from the known roster plus `[clis.*]`.
fn probe_clis(config: &PawConfig) -> Vec<CliProbe> {
    let custom: Vec<crate::detect::CustomCliDef> = config
        .clis
        .iter()
        .map(|(name, cli)| crate::detect::CustomCliDef {
            name: name.clone(),
            command: cli.command.clone(),
            display_name: cli.display_name.clone(),
        })
        .collect();
    crate::detect::detect(&custom)
        .clis
        .into_iter()
        .map(|cli| CliProbe {
            name: cli.binary_name,
            custom: cli.source == crate::detect::CliSource::Custom,
        })
        .collect()
}

/// Every `(CLI id, key)` pair the configuration names: `default_cli`,
/// `default_spec_cli`, `[orchestrator].cli`, each preset's and worker profile's
/// CLI, and each `[clis.*]` entry.
fn configured_cli_keys(config: &PawConfig) -> Vec<(String, String)> {
    let first_word = |identity: &str| identity.split_whitespace().next().map(str::to_string);
    let mut pairs = Vec::new();
    let mut push = |identity: &str, key: String| {
        if let Some(id) = first_word(identity) {
            pairs.push((id, key));
        }
    };
    if let Some(cli) = &config.default_cli {
        push(cli, "default_cli".to_string());
    }
    if let Some(cli) = &config.default_spec_cli {
        push(cli, "default_spec_cli".to_string());
    }
    if let Some(cli) = config.supervisor.as_ref().and_then(|s| s.cli.as_ref()) {
        push(cli, "[orchestrator].cli".to_string());
    }
    let mut presets: Vec<_> = config.presets.iter().collect();
    presets.sort_by_key(|(name, _)| *name);
    for (name, preset) in presets {
        push(&preset.cli, format!("[presets.{name}].cli"));
    }
    for (name, profile) in config.worker_profiles() {
        push(&profile.cli, format!("[profiles.{name}].cli"));
    }
    let mut keys: Vec<&String> = config.clis.keys().collect();
    keys.sort();
    for id in keys {
        push(id, format!("[clis.{id}]"));
    }
    pairs
}

/// Resolves each CLI id the configuration names on this machine, naming the
/// file that set each key: the repo file when it sets that key to that id,
/// else the global file.
fn probe_configured_clis(
    config: &PawConfig,
    repo_root: &Path,
    repo_config: &Path,
) -> Vec<ConfiguredCliProbe> {
    // Parsed directly, so the loader's notes are not printed a second time.
    let repo_pairs = std::fs::read_to_string(repo_config)
        .ok()
        .and_then(|raw| raw.parse::<PawConfig>().ok())
        .map(|c| configured_cli_keys(&c))
        .unwrap_or_default();
    let repo_file = display_relative(repo_root, repo_config);
    let global_file = crate::config::global_config_path()
        .map_or_else(|_| "global config".to_string(), |p| p.display().to_string());
    let mut probes: std::collections::BTreeMap<String, ConfiguredCliProbe> =
        std::collections::BTreeMap::new();
    for (id, key) in configured_cli_keys(config) {
        let file = if repo_pairs.iter().any(|(i, k)| *i == id && *k == key) {
            repo_file.clone()
        } else {
            global_file.clone()
        };
        probes
            .entry(id.clone())
            .or_insert_with(|| ConfiguredCliProbe {
                resolved: crate::agent_cli::CliProfile::resolve(&id, &config.clis)
                    .executable()
                    .map(|p| p.display().to_string()),
                id,
                sources: Vec::new(),
            })
            .sources
            .push(ConfiguredCliSource { key, file });
    }
    probes.into_values().collect()
}

/// Sorted by key so the report is stable.
fn probe_cli_identities(config: &PawConfig) -> Vec<CliIdentityProbe> {
    let mut ids: Vec<&String> = config.clis.keys().collect();
    ids.sort();
    ids.into_iter()
        .map(|id| CliIdentityProbe {
            id: id.clone(),
            ambiguity: crate::agent_cli::CliProfile::resolve(id, &config.clis)
                .ensure_unambiguous()
                .err()
                .map(|e| e.to_string()),
        })
        .collect()
}

/// Resolves the configured spec system and counts what it discovers.
fn probe_spec_system(config: &PawConfig, repo_root: &Path) -> SpecSystemProbe {
    let Some(resolved_type) = crate::specs::resolved_spec_type(config, repo_root) else {
        return SpecSystemProbe::default();
    };
    match crate::specs::scan_specs(config, repo_root) {
        Ok(entries) => SpecSystemProbe {
            resolved_type: Some(resolved_type),
            spec_count: Some(entries.len()),
            scan_error: None,
        },
        Err(e) => SpecSystemProbe {
            resolved_type: Some(resolved_type),
            spec_count: None,
            scan_error: Some(e.to_string()),
        },
    }
}

/// Resolves the CLI each discovered spec would launch with — its
/// `paw_profile`'s CLI or its own `paw_cli` when set, else
/// `default_spec_cli` (falling back to
/// `default_cli`) — mirroring the non-interactive tiers of the spec-driven
/// resolution chain (`--cli` and the interactive picker do not apply to a
/// passive `doctor` run). A scan failure or an unconfigured spec system
/// yields no discovered specs, matching [`SpecSystemProbe`]'s behaviour.
fn probe_spec_cli(config: &PawConfig, repo_root: &Path) -> SpecCliProbe {
    let default = SpecCliProbe {
        configured_default_spec_cli: config.default_spec_cli.clone(),
        discovered_spec_count: 0,
        resolved_clis: Vec::new(),
    };
    if crate::specs::resolved_spec_type(config, repo_root).is_none() {
        return default;
    }
    let Ok(entries) = crate::specs::scan_specs(config, repo_root) else {
        return default;
    };
    let fallback = config
        .default_spec_cli
        .clone()
        .or_else(|| config.default_cli.clone());
    let mut resolved_clis: Vec<String> = Vec::new();
    for entry in &entries {
        // A spec's `paw_profile` resolves to that profile's CLI.
        let profile_cli = entry
            .profile
            .as_deref()
            .and_then(|name| config.profile(name))
            .map(|p| p.cli.clone());
        let Some(cli) = profile_cli
            .or_else(|| entry.cli.clone())
            .or_else(|| fallback.clone())
        else {
            continue;
        };
        if !resolved_clis.contains(&cli) {
            resolved_clis.push(cli);
        }
    }
    SpecCliProbe {
        discovered_spec_count: entries.len(),
        resolved_clis,
        ..default
    }
}

/// Resolves the instructed workflow command and, for each effective
/// spec-driven worker CLI, whether that command's definition exists at the
/// repository root and whether it is committed there.
///
/// Read-only: the only processes it runs are the `git rev-parse` calls that
/// locate the main checkout and a `git cat-file -e` per candidate, with
/// discrete arguments through
/// [`CommandRunner`](crate::command_runner::CommandRunner).
fn probe_spec_workflow(
    config: &PawConfig,
    repo_root: &Path,
    placement: WorktreePlacement,
    spec_cli: &SpecCliProbe,
) -> SpecWorkflowProbe {
    let resolved_format = crate::specs::resolved_spec_type(config, repo_root);
    let command = crate::specs::resolved_spec_kind(config).and_then(instructed_workflow_command);
    let Some(command) = command else {
        return SpecWorkflowProbe {
            resolved_format,
            command: None,
            placement,
            clis: Vec::new(),
        };
    };

    let runner = crate::command_runner::RealCommandRunner;
    // Definitions live in the main checkout. Doctor is routinely run from
    // inside an agent's worktree, whose own root never carries them — reading
    // presence there would report every child worktree as unreachable, the
    // very arrangement that makes the command reachable.
    let definition_root = crate::cli_setup::shell::resolve_layout(&runner, repo_root)
        .map_or_else(|_| repo_root.to_path_buf(), |layout| layout.main_checkout);
    let root = definition_root.display().to_string();
    let clis = spec_cli
        .resolved_clis
        .iter()
        .map(|cli| WorkflowCliProbe {
            cli: cli.clone(),
            locations: workflow_definition_locations(
                crate::agent_cli::CliProfile::resolve(cli, &config.clis).family(),
                command,
            )
            .iter()
            .map(|path| WorkflowDefinitionProbe {
                path: (*path).to_string(),
                present: definition_root.join(path).exists(),
                committed: is_committed(&runner, &root, path),
            })
            .collect(),
        })
        .collect();

    SpecWorkflowProbe {
        resolved_format,
        command: Some(command.to_string()),
        placement,
        clis,
    }
}

/// Asks git whether `path` (repo-relative) exists in `root`'s `HEAD` commit.
///
/// Reachability is about what a *new* worktree checks out, and
/// `git worktree add` populates from a commit — so an ignored, untracked, or
/// merely staged path does not travel, and only a committed one does. An
/// unborn `HEAD` (a repository with no commits yet) reports nothing committed.
fn is_committed(
    runner: &impl crate::command_runner::CommandRunner,
    root: &str,
    path: &str,
) -> bool {
    runner
        .run(
            "git",
            &["-C", root, "cat-file", "-e", &format!("HEAD:{path}")],
        )
        .is_ok_and(|out| out.success)
}

/// Reads the setup record, the files it names and the helper scripts a
/// granted invocation would run.
///
/// Strictly read-only: nothing here creates, modifies or deletes a file.
pub(crate) fn probe_cli_setup(repo_root: &Path) -> crate::cli_setup::doctor::SetupProbe {
    use crate::cli_setup::{doctor as setup_doctor, record};

    let runner = crate::command_runner::RealCommandRunner;
    let Ok(layout) = crate::cli_setup::shell::resolve_layout(&runner, repo_root) else {
        return setup_doctor::SetupProbe::default();
    };
    let entries = std::fs::read_to_string(record::record_path(&layout.git_common_dir))
        .ok()
        .and_then(|text| serde_json::from_str::<record::SetupRecord>(&text).ok())
        .map(|rec| rec.entries)
        .unwrap_or_default();

    let mut files = std::collections::BTreeMap::new();
    for entry in &entries {
        files
            .entry(entry.file.clone())
            .or_insert_with(|| std::fs::read_to_string(&entry.file).ok());
    }

    // The item's own target file, whether or not the record names it: an entry
    // the user already held is not recorded, so judging the plan against the
    // record alone reports it missing forever.
    let mut targets = std::collections::BTreeMap::new();
    for row in crate::cli_setup::facts::FACT_TABLE {
        if !row.declares(crate::cli_setup::facts::SetupItem::Allowlist) {
            continue;
        }
        let path = layout.main_checkout.join(row.allowlist_target);
        files
            .entry(path.clone())
            .or_insert_with(|| std::fs::read_to_string(&path).ok());
        targets.insert(row.identity.to_string(), path);
    }

    // The main checkout plus every worktree of the current session: a granted
    // relative path resolves against whichever of them a session runs in.
    let mut roots = vec![repo_root.to_path_buf()];
    roots.extend(session_worktree_roots(repo_root));
    // The allow entries that can run a helper without a prompt: every
    // recorded one, and every allow value the target file holds — planned or
    // not, so a durable grant the CLI saved ("don't ask again") or the user
    // wrote is drift-checked too.
    let mut applied_allow: Vec<String> = entries
        .iter()
        .filter(|e| e.kind == record::EntryKind::Allow)
        .map(|e| e.value.clone())
        .collect();
    for path in targets.values() {
        let allow = files
            .get(path)
            .cloned()
            .flatten()
            .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
            .and_then(|root| root.pointer("/permissions/allow").cloned());
        for value in allow
            .as_ref()
            .and_then(serde_json::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(serde_json::Value::as_str)
        {
            applied_allow.push(value.to_string());
        }
    }
    let helpers = setup_doctor::helper_paths(&roots, &applied_allow)
        .iter()
        .filter_map(|p| setup_doctor::helper_state(p))
        .collect();

    setup_doctor::SetupProbe {
        entries,
        files,
        targets,
        helpers,
        main_checkout: layout.main_checkout,
    }
}

/// Returns the worktree roots of the repository's sessions, if any.
///
/// A granted helper path is relative, so it resolves against whichever
/// directory a session runs in — the main checkout for the orchestrator, each
/// agent's worktree for a worker. All of them are checked for drift.
fn session_worktree_roots(repo_root: &Path) -> Vec<std::path::PathBuf> {
    let Ok(dir) = std::fs::read_dir(crate::session::repo_sessions_dir(repo_root)) else {
        return Vec::new();
    };
    let mut roots = Vec::new();
    for entry in dir.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        if let Ok(file) = serde_json::from_str::<crate::session::RepoSessionFile>(&text) {
            roots.extend(file.agents.iter().map(|a| a.worktree_path.clone()));
        }
    }
    roots
}

/// Reads the allowlist target file for the advisory, when it exists.
fn probe_broad_grants(repo_root: &Path) -> crate::cli_setup::doctor::BroadGrantProbe {
    use crate::cli_setup::{doctor as setup_doctor, facts};

    for row in facts::FACT_TABLE {
        if !row.declares(facts::SetupItem::Allowlist) {
            continue;
        }
        let path = repo_root.join(row.allowlist_target);
        if let Ok(content) = std::fs::read_to_string(&path) {
            return setup_doctor::BroadGrantProbe {
                target: Some((path, content)),
            };
        }
    }
    setup_doctor::BroadGrantProbe::default()
}

/// Reads the main checkout's project-shared and project-local CLI settings
/// files for the grant-residue report.
///
/// Strictly read-only, and only the files a fact row names — never a
/// user-level settings file, and never a worktree's own copy.
pub(crate) fn probe_grant_residue(repo_root: &Path) -> crate::cli_setup::doctor::ResidueProbe {
    use crate::cli_setup::{doctor as setup_doctor, facts, shell};

    let runner = crate::command_runner::RealCommandRunner;
    let root = shell::resolve_layout(&runner, repo_root)
        .map_or_else(|_| repo_root.to_path_buf(), |layout| layout.main_checkout);

    let mut files = Vec::new();
    for row in facts::FACT_TABLE {
        if !row.declares(facts::SetupItem::Allowlist) {
            continue;
        }
        for relative in [row.shared_settings, row.allowlist_target] {
            let path = root.join(relative);
            if let Ok(content) = std::fs::read_to_string(&path) {
                files.push((path, content));
            }
        }
    }
    setup_doctor::ResidueProbe { files }
}

/// Resolves every registered bundled skill through the production resolver.
/// Read-only.
fn probe_skill_sources(repo_root: &Path) -> SkillSourcesProbe {
    use crate::skills::Source;
    let skills = crate::skills::bundled_packages()
        .iter()
        .map(|package| {
            let source = match crate::skills::resolve(package.name, repo_root) {
                Ok(t) => match (t.source, t.origin_path) {
                    (Source::AgentsStandard, Some(path)) => SkillSource::Repo(path),
                    (Source::User, Some(path)) => SkillSource::User(path),
                    _ => SkillSource::Embedded,
                },
                Err(e) => SkillSource::Broken {
                    path: crate::skills::override_path(package.name, repo_root),
                    error: e.to_string(),
                },
            };
            (package.name.to_string(), source)
        })
        .collect();
    SkillSourcesProbe {
        skills,
        ignored_overrides: crate::skills::ignored_override_dirs(repo_root),
    }
}

/// Inspects the root packages under `.git-paw/skills/` and the compatibility
/// copies under `.git-paw/scripts/` against the binary's embedded packages,
/// and each rendered file against a fresh render from the current config.
/// Read-only: the render is computed in memory and nothing is written.
fn probe_bundled_scripts(repo_root: &Path, config: Option<&PawConfig>) -> BundledScriptsProbe {
    let initialised = repo_root.join(".git-paw").join("config.toml").is_file();
    let script = |rel: String, name: &'static str, embedded: &str| {
        let path = repo_root.join(&rel);
        let content = std::fs::read_to_string(&path).ok();
        ScriptProbe {
            name,
            path: rel,
            present: content.is_some(),
            executable: is_executable(&path),
            matches_embedded: content.is_some_and(|c| c == embedded),
        }
    };
    let rendered = config
        .and_then(|config| crate::init::render_root_packages(repo_root, config).ok())
        .unwrap_or_default();
    let packages = crate::skills::bundled_packages()
        .iter()
        .map(|package| {
            let dir = package.install_dir();
            let stale = rendered
                .iter()
                .filter(|(p, _)| p.name == package.name)
                .flat_map(|(_, files)| files.iter().filter(|f| !f.executable))
                .filter_map(|file| {
                    let rel = format!("{dir}/{}", file.path);
                    let on_disk = std::fs::read_to_string(repo_root.join(&rel)).ok()?;
                    (on_disk != file.content).then_some(rel)
                })
                .collect();
            PackageProbe {
                name: package.name,
                skill_md_present: repo_root.join(package.skill_md_path()).is_file(),
                stale,
                scripts: package
                    .scripts
                    .iter()
                    .map(|f| script(format!("{dir}/{}", f.path), f.file_name(), f.content))
                    .collect(),
            }
        })
        .collect();
    let compatibility = crate::init::bundled_scripts()
        .into_iter()
        .map(|(name, embedded)| {
            script(
                format!("{}/{name}", crate::init::COMPAT_SCRIPTS_DIR),
                name,
                embedded,
            )
        })
        .collect();
    BundledScriptsProbe {
        initialised,
        packages,
        compatibility,
        python3: probe_python3(),
        staleness_not_evaluated: config.is_none(),
    }
}

/// Returns whether `path` is a file carrying an owner-execute bit. Off Unix
/// there is no executable bit to read, so an existing file counts.
fn is_executable(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o100 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Probes the configured broker address, but only when the broker is enabled —
/// a disabled broker is reported without touching the network.
fn probe_broker(config: &PawConfig, repo_root: &Path) -> BrokerProbe {
    let broker = &config.broker;
    let effective = crate::session::effective_broker(broker, repo_root);
    let port_state = if broker.enabled {
        // Probe with this repository, so doctor distinguishes "our broker is
        // up" from "someone else's broker is squatting the port" — the
        // clash that would refuse the next `git paw start`.
        match crate::broker::probe_broker_for_repo(&effective.url(), repo_root) {
            crate::broker::ProbeResult::NoListener => PortState::Free,
            crate::broker::ProbeResult::LiveBroker => PortState::LiveBroker,
            crate::broker::ProbeResult::OtherRepoBroker { .. } => PortState::OtherRepo,
            crate::broker::ProbeResult::ForeignServer => PortState::Foreign,
            crate::broker::ProbeResult::Timeout => PortState::Unknown,
        }
    } else {
        PortState::Free
    };
    BrokerProbe {
        enabled: broker.enabled,
        bind: effective.bind,
        port: effective.port,
        port_source: effective.source,
        port_state,
    }
}

/// The worker CLI ids the config names: `default_cli`, `default_spec_cli`
/// and each preset's CLI.
fn configured_worker_clis(config: &PawConfig) -> impl Iterator<Item = &str> {
    config
        .default_cli
        .iter()
        .chain(&config.default_spec_cli)
        .chain(config.presets.values().map(|p| &p.cli))
        .filter_map(|identity| identity.split_whitespace().next())
}

/// Resolves the supervisor's configured gate commands to the binaries they
/// invoke and looks each one up on `PATH`.
fn probe_supervisor(config: &PawConfig, repo_root: &Path) -> SupervisorProbe {
    if config.supervisor.is_none() && config.default_mode.is_none() {
        return SupervisorProbe::default();
    }
    let supervisor = config.supervisor.clone().unwrap_or_default();
    let gates = supervisor.gate_commands();
    let configured = [
        ("test_command", gates.test_command),
        ("lint_command", gates.lint_command),
        ("build_command", gates.build_command),
        ("fmt_check_command", gates.fmt_check_command),
        ("doc_build_command", gates.doc_build_command),
        ("doc_tool_command", gates.doc_tool_command),
        ("spec_validate_command", gates.spec_validate_command),
        ("security_audit_command", gates.security_audit_command),
    ];
    SupervisorProbe {
        enabled: config.coordinated_by_default(),
        gates: configured
            .into_iter()
            .filter_map(|(label, command)| {
                let command = command?.trim();
                let binary = command.split_whitespace().next()?.to_string();
                Some(GateCommandProbe {
                    label,
                    command: command.to_string(),
                    on_path: which::which(&binary).is_ok(),
                    binary,
                })
            })
            .collect(),
        sweep_installed: is_executable(&repo_root.join(sweep_helper_path())),
        // The drive loop's rule over a different set: the doctor reads config,
        // so it checks the configured CLIs (`default_cli`, `default_spec_cli`,
        // the presets), where the loop checks the session's workers. With no
        // CLI configured nothing is known, so no warning.
        unenforceable_cost_cap: supervisor.budget_max_cost.is_some() && {
            let mut clis = configured_worker_clis(config).peekable();
            clis.peek().is_some()
                && !clis.all(|id| {
                    crate::agent_cli::CliProfile::resolve(id, &config.clis).reports_cost()
                })
        },
    }
}

/// Collects `.gitignore` gaps, whether the orchestrator pointer is current,
/// and the generated files tracked in the index. Read-only.
fn probe_hygiene(repo_root: &Path) -> HygieneProbe {
    let ignored: Vec<String> = std::fs::read_to_string(repo_root.join(".gitignore"))
        .map(|content| content.lines().map(|l| l.trim().to_string()).collect())
        .unwrap_or_default();
    let missing_gitignore_entries = crate::init::required_gitignore_entries()
        .iter()
        .filter(|entry| !ignored.iter().any(|line| line == *entry))
        .map(ToString::to_string)
        .collect();

    let stale_orchestrator_pointer = std::fs::read_to_string(repo_root.join("AGENTS.md"))
        .ok()
        .and_then(|content| crate::agents::orchestrator_pointer_is_current(&content))
        .is_some_and(|current| !current);

    HygieneProbe {
        missing_gitignore_entries,
        stale_orchestrator_pointer,
        tracked_generated: crate::init::tracked_generated_files(
            &crate::command_runner::RealCommandRunner,
            repo_root,
        ),
    }
}

// ---------------------------------------------------------------------------
// Session reconciliation: observation (read-only) and repair (`--fix` only)
// ---------------------------------------------------------------------------

/// A session record, its discovery file, and what was observed about it.
#[derive(Debug, Clone)]
struct ObservedSession {
    record: crate::session::Session,
    discovery: Option<crate::session::RepoSessionFile>,
    obs: crate::session::reconcile::Observations,
}

/// What looking up the repository's session found.
enum SessionLookup {
    None,
    Unreadable(String),
    NewerSchemaOnly { file: PathBuf, declared: u64 },
    Found(Box<ObservedSession>),
}

/// The `schema_version` a session file declares, or `None` when it declares
/// none or cannot be read.
fn declared_schema(file: &Path) -> Option<u64> {
    let raw = std::fs::read_to_string(file).ok()?;
    let value: serde_json::Value = serde_json::from_str(&raw).ok()?;
    crate::session::wire::declared_version(&value)
}

/// A session file in `dir` for `repo_root` that the session decoder refuses
/// as a newer schema.
fn newer_schema_file(dir: &Path, repo_root: &Path) -> Option<(PathBuf, u64)> {
    use crate::session::wire;
    let canonical = repo_root
        .canonicalize()
        .unwrap_or_else(|_| repo_root.to_path_buf());
    std::fs::read_dir(dir).ok()?.flatten().find_map(|entry| {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "json") {
            return None;
        }
        let value: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).ok()?).ok()?;
        let repo = PathBuf::from(value.get("repo_path")?.as_str()?);
        if repo != repo_root && repo.canonicalize().ok()? != canonical {
            return None;
        }
        let declared = wire::declared_version(&value)?;
        matches!(
            wire::decode_value(value),
            Err(wire::DecodeError::Newer { .. })
        )
        .then_some((path, declared))
    })
}

/// What answers on `record`'s broker address.
fn observe_broker(
    record: &crate::session::Session,
    repo_root: &Path,
) -> crate::session::reconcile::BrokerObs {
    use crate::session::reconcile::BrokerObs;
    let Some(port) = record.broker_port else {
        return BrokerObs::NotRecorded;
    };
    let bind = record.broker_bind.as_deref().unwrap_or("127.0.0.1");
    let url = format!("http://{}:{port}", crate::config::client_host(bind));
    match crate::broker::probe_broker_for_repo(&url, repo_root) {
        crate::broker::ProbeResult::LiveBroker => BrokerObs::ThisRepo,
        // The reported root is whatever answered the probe: printable only
        // once control characters are stripped.
        crate::broker::ProbeResult::OtherRepoBroker { repo_root } => BrokerObs::OtherRepo {
            url,
            repo_root: repo_root
                .as_deref()
                .map(crate::broker::sanitize_reported_repo_root),
        },
        crate::broker::ProbeResult::NoListener | crate::broker::ProbeResult::ForeignServer => {
            BrokerObs::Unreachable { url }
        }
        crate::broker::ProbeResult::Timeout => BrokerObs::Indeterminate,
    }
}

/// The directories directly under `<repo>/.git-paw/worktrees/`, sorted.
fn observe_worktree_dirs(repo_root: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(repo_root.join(".git-paw").join("worktrees"))
        .map(|entries| {
            let mut dirs: Vec<PathBuf> = entries
                .flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .map(|e| canonical_or_same(&e.path()))
                .collect();
            dirs.sort();
            dirs
        })
        .unwrap_or_default()
}

/// The session's own temp files (`<name>.json.*.tmp`, regular files only) in
/// `sessions_dir`, with their ages.
fn observe_temp_files(
    sessions_dir: &Path,
    name: &crate::domain::SessionName,
) -> Vec<crate::session::reconcile::TempFileObs> {
    let prefix = format!("{name}.json.");
    let now = std::time::SystemTime::now();
    std::fs::read_dir(sessions_dir)
        .map(|entries| {
            entries
                .flatten()
                .filter(|e| {
                    let file_name = e.file_name();
                    let n = file_name.to_string_lossy();
                    n.starts_with(&prefix)
                        && n.ends_with(".tmp")
                        && e.file_type().is_ok_and(|t| t.is_file())
                })
                .map(|e| crate::session::reconcile::TempFileObs {
                    path: e.path(),
                    age: e
                        .metadata()
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| now.duration_since(t).ok()),
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Looks up `repo_root`'s session and observes it. Read-only.
fn observe_session(
    repo_root: &Path,
    sessions_dir: &Path,
    backend: &dyn crate::terminal::TerminalBackend,
) -> SessionLookup {
    use crate::session::reconcile::{
        Observations, PruneCandidate, RegistrationObs, SurfaceObs, TerminalObs,
    };
    use crate::terminal::SessionLiveness;

    let record = match crate::session::find_session_for_repo_in(repo_root, sessions_dir) {
        Ok(Some(record)) => record,
        Ok(None) => {
            return match newer_schema_file(sessions_dir, repo_root) {
                Some((file, declared)) => SessionLookup::NewerSchemaOnly { file, declared },
                None => SessionLookup::None,
            };
        }
        Err(e) => {
            return match newer_schema_file(sessions_dir, repo_root) {
                Some((file, declared)) => SessionLookup::NewerSchemaOnly { file, declared },
                None => SessionLookup::Unreadable(e.to_string()),
            };
        }
    };
    let name = record.session_name.clone();

    let terminal = match record.reconcile_liveness(backend.liveness(
        &name,
        record.created_at,
        record.agent_pane_offset(),
    )) {
        SessionLiveness::Alive => TerminalObs::Alive,
        SessionLiveness::AgentsExited => TerminalObs::AgentsExited,
        SessionLiveness::Stale => TerminalObs::Gone,
        SessionLiveness::Indeterminate => TerminalObs::Indeterminate,
    };
    let surfaces = if terminal == TerminalObs::Indeterminate {
        None
    } else {
        backend.list_surfaces(&name).ok().map(|list| {
            list.into_iter()
                .map(|s| SurfaceObs {
                    position: s.position,
                    owner: s.owner.map(|o| canonical_or_same(&o)),
                })
                .collect()
        })
    };
    let canonical_paths = record
        .worktrees
        .iter()
        .filter_map(|w| {
            let c = w.worktree_path.as_path().canonicalize().ok()?;
            Some((w.worktree_path.as_path().to_path_buf(), c))
        })
        .collect();

    let (existing_dirs, missing_dirs) = record
        .worktrees
        .iter()
        .map(|w| w.worktree_path.as_path().to_path_buf())
        .partition(|p| p.exists());

    let registrations = crate::git::worktree_registrations(repo_root)
        .ok()
        .map(|list| {
            list.into_iter()
                .map(|r| RegistrationObs {
                    path: canonical_or_same(&r.path),
                    prunable: r.prunable,
                })
                .collect()
        });
    let prune_dry_run = crate::git::prune_dry_run(repo_root).ok().map(|list| {
        list.into_iter()
            .map(|c| PruneCandidate {
                id: c.id,
                path: c.path.map(|p| canonical_or_same(&p)),
            })
            .collect()
    });

    let broker = observe_broker(&record, repo_root);
    let worktree_dir_entries = observe_worktree_dirs(repo_root);
    let temp_files = observe_temp_files(sessions_dir, &name);

    let discovery = crate::session::read_repo_session_file(repo_root, &name)
        .ok()
        .flatten();
    let obs = Observations {
        repo_root: canonical_or_same(repo_root),
        canonical_paths,
        terminal,
        surfaces,
        existing_dirs,
        missing_dirs,
        registrations,
        prune_dry_run,
        broker,
        worktree_dir_entries,
        temp_files,
        session_schema: declared_schema(&sessions_dir.join(format!("{name}.json"))),
    };
    SessionLookup::Found(Box::new(ObservedSession {
        record,
        discovery,
        obs,
    }))
}

/// `p` canonicalized, or `p` as given when it cannot be (it does not exist).
fn canonical_or_same(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| p.to_path_buf())
}

/// Reconciles an observed session into a [`SessionProbe`].
fn session_probe_of(lookup: &SessionLookup) -> SessionProbe {
    match lookup {
        SessionLookup::None => SessionProbe::NoSession,
        SessionLookup::Unreadable(reason) => SessionProbe::Unreadable(reason.clone()),
        SessionLookup::NewerSchemaOnly { file, declared } => SessionProbe::NewerSchemaOnly {
            file: file.clone(),
            declared: *declared,
        },
        SessionLookup::Found(seen) => SessionProbe::Reconciled {
            session: seen.record.session_name.to_string(),
            drifts: crate::session::reconcile::reconcile(
                &seen.record,
                seen.discovery.as_ref(),
                &seen.obs,
            ),
            unobserved: crate::session::reconcile::unobserved_kinds(&seen.record, &seen.obs),
        },
    }
}

/// Reconciles `repo_root`'s session through the tmux terminal backend.
fn probe_session(repo_root: &Path) -> SessionProbe {
    match crate::session::sessions_dir() {
        Ok(dir) => session_probe_of(&observe_session(
            repo_root,
            &dir,
            &crate::terminal::tmux::TmuxBackend::new(),
        )),
        Err(e) => SessionProbe::Unreadable(e.to_string()),
    }
}

/// How one repair went.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RepairOutcome {
    /// The repair was made.
    Applied,
    /// The repair was considered and not made; `detail` says why.
    Skipped,
    /// The repair was attempted and failed; `detail` says why.
    Failed,
}

/// One repair `--fix` attempted or skipped, as reported.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct RepairReport {
    /// The id of the Session check the repair addresses (`session.<kind>`).
    pub id: String,
    /// What was done (`mark-stopped`, `drop-worktree-entry`,
    /// `prune-registrations`, `rewrite-discovery`, `delete-temp-file`).
    pub action: String,
    /// What it was done to.
    pub target: String,
    /// How it went.
    pub outcome: RepairOutcome,
    /// What happened, or why it was skipped or failed.
    pub detail: String,
}

/// Renders the repairs as `fixed:` / `skipped:` / `failed:` lines.
#[must_use]
pub fn render_repairs(repairs: &[RepairReport]) -> String {
    let mut out = String::from("Repairs\n");
    if repairs.is_empty() {
        out.push_str("  nothing to repair\n");
    }
    for r in repairs {
        let label = match r.outcome {
            RepairOutcome::Applied => "fixed",
            RepairOutcome::Skipped => "skipped",
            RepairOutcome::Failed => "failed",
        };
        let _ = writeln!(
            out,
            "  {label}: {} {} \u{2014} {}",
            r.action, r.target, r.detail
        );
    }
    out.push('\n');
    out
}

/// Applies the repair plan for `seen` and reports every planned repair.
///
/// Writes only the session file and discovery file (each under the session
/// lock, against a freshly read record), git's worktree metadata through
/// `git worktree prune` after re-checking the dry-run gate, and the session's
/// own leftover temp files. A failed repair does not stop the others.
fn apply_repairs(
    repo_root: &Path,
    store: &crate::session::store::SessionStore,
    backend: &dyn crate::terminal::TerminalBackend,
    seen: &ObservedSession,
) -> Vec<RepairReport> {
    use crate::session::reconcile::{Repair, reconcile, repair_plan};

    let drifts = reconcile(&seen.record, seen.discovery.as_ref(), &seen.obs);
    let name = &seen.record.session_name;
    repair_plan(&seen.record, &drifts, &seen.obs)
        .into_iter()
        .map(|planned| {
            let repair = planned.repair;
            let target = match &repair {
                Repair::MarkStopped => name.to_string(),
                Repair::DropWorktreeEntry { branch, .. } => branch.clone(),
                Repair::PruneRegistrations => "git worktree prune".to_string(),
                Repair::RewriteDiscovery => crate::session::repo_session_path(repo_root, name)
                    .display()
                    .to_string(),
                Repair::DeleteTempFile { path } => path.display().to_string(),
            };
            let report = |outcome, detail: String| RepairReport {
                id: format!("session.{}", repair.kind().slug()),
                action: repair.action().to_string(),
                target: target.clone(),
                outcome,
                detail,
            };
            if let Some(reason) = planned.skip {
                return report(RepairOutcome::Skipped, reason);
            }
            match apply_repair(repo_root, store, backend, seen, &repair) {
                Ok(Ok(detail)) => report(RepairOutcome::Applied, detail),
                Ok(Err(reason)) => report(RepairOutcome::Skipped, reason),
                Err(e) => report(RepairOutcome::Failed, e.to_string()),
            }
        })
        .collect()
}

/// Applies one repair: `Ok(Ok(detail))` when made, `Ok(Err(reason))` when
/// the state changed since it was planned so it no longer applies.
fn apply_repair(
    repo_root: &Path,
    store: &crate::session::store::SessionStore,
    backend: &dyn crate::terminal::TerminalBackend,
    seen: &ObservedSession,
    repair: &crate::session::reconcile::Repair,
) -> Result<Result<String, String>, PawError> {
    use crate::session::SessionStatus;
    use crate::session::reconcile::Repair;
    const NOT_GONE: &str = "the terminal session is no longer determinately gone";

    // Re-probed under the session lock: a session that came back since it was
    // observed must not be marked stopped or lose entries.
    let still_gone = |s: &crate::session::Session| {
        s.reconcile_liveness(backend.liveness(&s.session_name, s.created_at, s.agent_pane_offset()))
            == crate::terminal::SessionLiveness::Stale
    };
    let name = &seen.record.session_name;
    match repair {
        Repair::MarkStopped => store.update(name, |s| {
            if !still_gone(s) {
                return Ok(Err(NOT_GONE.to_string()));
            }
            Ok(match s.status {
                SessionStatus::Active | SessionStatus::Paused => {
                    let was = s.status.to_string();
                    s.status = SessionStatus::Stopped;
                    Ok(format!("status {was} \u{2192} stopped"))
                }
                SessionStatus::Stopped => Err("the session is already stopped".to_string()),
            })
        }),
        Repair::DropWorktreeEntry { path, .. } => store.update_then(
            name,
            |s| {
                if path.exists() {
                    return Ok(Err(format!("{} exists again", path.display())));
                }
                if !still_gone(s) {
                    return Ok(Err(NOT_GONE.to_string()));
                }
                let before = s.worktrees.len();
                s.worktrees.retain(|w| &w.worktree_path != path);
                Ok(if s.worktrees.len() < before {
                    Ok(format!(
                        "dropped {} from the record and discovery file",
                        path.display()
                    ))
                } else {
                    Err("the entry is no longer recorded".to_string())
                })
            },
            |_| {
                if let Ok(Some(mut file)) = crate::session::read_repo_session_file(repo_root, name)
                {
                    let before = file.agents.len();
                    file.agents.retain(|a| &a.worktree_path != path);
                    if file.agents.len() < before {
                        let _ = crate::session::write_repo_session_file(repo_root, &file);
                    }
                }
            },
        ),
        Repair::PruneRegistrations => {
            let mut fresh = seen.obs.clone();
            fresh.prune_dry_run = crate::git::prune_dry_run(repo_root).ok().map(|list| {
                list.into_iter()
                    .map(|c| crate::session::reconcile::PruneCandidate {
                        id: c.id,
                        path: c.path,
                    })
                    .collect()
            });
            if let Some(reason) = crate::session::reconcile::prune_blocker(&seen.record, &fresh) {
                return Ok(Err(reason));
            }
            crate::git::prune_worktrees(repo_root)?;
            Ok(Ok(
                "pruned git-paw's stale worktree registrations".to_string()
            ))
        }
        Repair::RewriteDiscovery => rewrite_discovery(repo_root, store, seen),
        Repair::DeleteTempFile { path } => delete_temp_file(path),
    }
}

/// Rewrites the discovery file of a live session from a freshly read record
/// and the observed surfaces, under the session lock.
fn rewrite_discovery(
    repo_root: &Path,
    store: &crate::session::store::SessionStore,
    seen: &ObservedSession,
) -> Result<Result<String, String>, PawError> {
    let name = &seen.record.session_name;
    let _lock = store.lock(name)?;
    let Some(record) = crate::session::load_session_from(name, store.dir())? else {
        return Ok(Err("the session no longer exists".to_string()));
    };
    let surfaces = seen.obs.surfaces.as_deref().unwrap_or_default();
    let offset = record.agent_pane_offset();
    let agents = record
        .worktrees
        .iter()
        .enumerate()
        .map(|(idx, w)| {
            let owned = surfaces.iter().find(|s| {
                s.owner.as_ref().is_some_and(|o| {
                    crate::surface::resolve_agent(
                        o,
                        [(w.branch.as_str(), w.worktree_path.as_path())],
                    )
                    .is_some()
                })
            });
            crate::session::RepoAgentEntry {
                branch_id: crate::domain::BranchName::new(&w.branch)
                    .agent_id()
                    .into_string(),
                worktree_path: w.worktree_path.as_path().to_path_buf(),
                cli: w.cli.clone(),
                pane_index: owned.map_or(offset + idx, |s| s.position),
            }
        })
        .collect::<Vec<_>>();
    let count = agents.len();
    let orchestrator = crate::session::read_repo_session_file(repo_root, name)
        .ok()
        .flatten()
        .and_then(|f| f.orchestrator);
    crate::session::write_repo_session_file(
        repo_root,
        &crate::session::RepoSessionFile {
            schema_version: crate::session::REPO_SESSION_SCHEMA_VERSION,
            session_name: name.to_string(),
            agents,
            orchestrator,
        },
    )?;
    Ok(Ok(format!(
        "rewrote the discovery file with {count} agent(s)"
    )))
}

/// Deletes a session temp file when it is still a regular file at least
/// [`crate::session::reconcile::TEMP_FILE_MIN_AGE`] old.
fn delete_temp_file(path: &Path) -> Result<Result<String, String>, PawError> {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return Ok(Err("the file is already gone".to_string()));
    };
    let old_enough = meta
        .modified()
        .ok()
        .and_then(|t| std::time::SystemTime::now().duration_since(t).ok())
        .is_some_and(|age| age >= crate::session::reconcile::TEMP_FILE_MIN_AGE);
    if !meta.is_file() || !old_enough {
        return Ok(Err("the file is no longer a leftover temp file".to_string()));
    }
    std::fs::remove_file(path)
        .map_err(|e| PawError::SessionError(format!("cannot delete {}: {e}", path.display())))?;
    Ok(Ok("deleted".to_string()))
}

/// Replaces the Session group in `checks` with `session`, in place.
fn replace_session_group(checks: &mut Vec<CheckResult>, session: Vec<CheckResult>) {
    let at = checks
        .iter()
        .position(|c| c.group == GROUP_SESSION)
        .unwrap_or(checks.len());
    checks.retain(|c| c.group != GROUP_SESSION);
    checks.splice(at..at, session);
}

/// Runs `--fix` for `repo_root`: applies the repair plan of a freshly
/// observed session, then re-checks it. Returns the repairs and the
/// re-checked Session group.
fn fix_session(
    repo_root: &Path,
    sessions_dir: &Path,
    backend: &dyn crate::terminal::TerminalBackend,
) -> (Vec<RepairReport>, Vec<CheckResult>) {
    let store = crate::session::store::SessionStore::in_dir(sessions_dir);
    let repairs = match observe_session(repo_root, sessions_dir, backend) {
        SessionLookup::Found(seen) => apply_repairs(repo_root, &store, backend, &seen),
        _ => Vec::new(),
    };
    let recheck = check_session(&session_probe_of(&observe_session(
        repo_root,
        sessions_dir,
        backend,
    )));
    (repairs, recheck)
}

/// Runs the `selftest` session-lifecycle harness and maps its verdict onto a
/// [`LiveSmokeProbe`].
///
/// `quiet` is passed straight through, so a `--json` report keeps stdout free
/// of the harness's per-step progress lines.
fn probe_live_smoke(quiet: bool) -> LiveSmokeProbe {
    match crate::selftest::run_verdict(quiet) {
        crate::selftest::Verdict::Passed => LiveSmokeProbe::Passed,
        crate::selftest::Verdict::Skipped(reason) => LiveSmokeProbe::Skipped(reason),
        crate::selftest::Verdict::Failed(err) => LiveSmokeProbe::Failed(err.to_string()),
    }
}

/// Runs the per-CLI live smoke for each of `names`, one at a time, on a
/// private tmux server, with each throwaway tree under the repository's
/// `.git-paw/tmp/`. Outside a repository each name gets one ✗.
fn probe_and_check_live_clis(repo_root: Option<&Path>, names: &[String]) -> Vec<CheckResult> {
    if names.is_empty() {
        return Vec::new();
    }
    let Some(root) = repo_root else {
        return names
            .iter()
            .map(|name| {
                CheckResult::fail(
                    GROUP_LIVE_SMOKE,
                    format!("{name} launch"),
                    "not run: the per-CLI live smoke needs a git repository for its \
                     `.git-paw/tmp/` sandbox",
                    "run `git paw doctor --live --cli` from inside a repository",
                )
                .with_id(format!("live-smoke.cli-{}-launch", id_slug(name)))
            })
            .collect();
    };
    let clis = crate::config::load_config(root, None)
        .map(|loaded| loaded.discard_warnings().clis)
        .unwrap_or_default();
    let sandbox = root.join(".git-paw").join("tmp");
    let backend = crate::terminal::tmux::TmuxBackend::on_private_socket(&format!(
        "paw-live-cli-{}",
        std::process::id()
    ));
    let mut checks = Vec::new();
    for name in names {
        let probe = crate::live_cli::probe_live_cli(
            &backend,
            name,
            &clis,
            &sandbox,
            &|exe, args| {
                crate::live_cli::probe_version(exe, args, crate::live_cli::VERSION_DEADLINE)
            },
            &std::thread::sleep,
        );
        let row = crate::agent_cli::roster_entry(name).map(|e| e.support);
        checks.extend(crate::live_cli::check_live_cli(&probe, row.as_ref()));
    }
    backend.kill_server();
    checks
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

/// Runs `git paw doctor`.
///
/// Prints the grouped report (or the `--json` document when `json` is set) and
/// returns an error only when a check hard-failed, so the process exit code is
/// the worst check's severity. Without `fix`, nothing is written to disk.
///
/// `live` appends the Live-smoke group: the `selftest` session-lifecycle
/// harness runs against its own isolated throwaway repository and its verdict
/// becomes one more check. That arm creates files strictly inside its own
/// sandbox (`.git-paw/tmp/`), which it removes again on both the success and
/// failure paths.
///
/// `fix` applies the session-state repairs after every check has run, prints
/// each repair's outcome, re-runs the Session group, and reports and exits from
/// the re-checked results (`--json` adds the `repairs` array).
///
/// When the working directory is not inside a git repository, the repository
/// -scoped groups cannot be probed; the report then carries the Environment
/// and CLIs groups only, with the Environment group's ✗ naming the cause.
///
/// # Errors
///
/// Returns [`PawError::DoctorFailed`] when any check is ✗, or
/// [`PawError::SessionError`] when the current directory or the JSON document
/// cannot be read/serialised.
pub fn run(json: bool, live: bool, live_clis: &[String], fix: bool) -> Result<(), PawError> {
    let cwd = std::env::current_dir()
        .map_err(|e| PawError::SessionError(format!("cannot read current directory: {e}")))?;
    let repo_root = crate::git::validate_repo(&cwd).ok();

    let environment = EnvironmentProbe {
        git: probe_tool("git", "--version"),
        tmux: probe_tool("tmux", "-V"),
        in_repo: repo_root.is_some(),
    };

    let support;
    let mut checks = if let Some(root) = &repo_root {
        let (probes, config_warnings) = collect_probes(root, environment);
        for warning in &config_warnings {
            eprintln!("{warning}");
        }
        support = support_entries(&probes.clis);
        run_checks(&probes)
    } else {
        let mut checks = check_environment(&environment);
        checks.push(check_sandbox(&probe_sandbox()));
        let clis = probe_clis(&PawConfig::default());
        checks.extend(check_clis(&clis));
        checks.extend(check_support(&clis));
        support = support_entries(&clis);
        checks
    };

    if live {
        checks.extend(check_live_smoke(&probe_live_smoke(json)));
        checks.extend(probe_and_check_live_clis(repo_root.as_deref(), live_clis));
    }

    let repairs = match (&repo_root, fix) {
        (Some(root), true) => {
            let (repairs, recheck) = fix_session(
                root,
                &crate::session::sessions_dir()?,
                &crate::terminal::tmux::TmuxBackend::new(),
            );
            replace_session_group(&mut checks, recheck);
            Some(repairs)
        }
        (None, true) => Some(Vec::new()),
        (_, false) => None,
    };

    if json {
        println!("{}", render_json(&checks, repairs.as_deref(), &support)?);
    } else {
        if let Some(repairs) = &repairs {
            print!("{}", render_repairs(repairs));
        }
        print!("{}", render_human(&checks));
    }

    let failures = checks
        .iter()
        .filter(|c| c.status == CheckStatus::Fail)
        .count();
    if failures > 0 {
        return Err(PawError::DoctorFailed(failures));
    }
    Ok(())
}

#[cfg(test)]
#[path = "doctor_tests.rs"]
mod tests;
