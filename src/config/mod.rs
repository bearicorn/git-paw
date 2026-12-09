//! Configuration file support.
//!
//! Parses TOML configuration from global (`~/.config/git-paw/config.toml`)
//! and per-repo (`.git-paw/config.toml`) files. Supports custom CLI definitions,
//! presets, and programmatic add/remove of custom CLIs.

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::PawError;

mod broker;
mod cli;
mod dashboard;
mod finish;
mod layout;
pub mod migrate;
mod profiles;
mod prompt_profile;
mod specs;
mod supervisor;
pub mod validate;
pub(crate) mod wire;

#[cfg(test)]
mod approval_level_tests;
#[cfg(test)]
mod rewrite_tests;
#[cfg(test)]
mod tests;

pub use broker::{BrokerConfig, PortSource, WatcherConfig, client_host, derived_port};
pub use cli::{
    CustomCli, Preset, add_custom_cli, add_custom_cli_to, launch_command, remove_custom_cli,
    remove_custom_cli_from, resolve_headless_args, resolve_submit_delay_ms,
};
pub use dashboard::{BrokerLogConfig, DashboardConfig};
pub use finish::{FinishConfig, FinishStrategy};
pub use layout::LayoutConfig;
pub use profiles::{
    DEFAULT_DELEGATE_TIMEOUT_SECONDS, PROFILE_KEYS, ProfileEntry, ProfileKind, ProfileName,
};
pub use prompt_profile::{
    CliPromptProfile, CliPromptProfileOverride, CompiledPromptProfile, InvalidPattern,
    claude_prompt_profile, resolve_prompt_profile,
};
pub(crate) use prompt_profile::{default_compiled_prompt_profile, merge_prompt_profile};
pub use specs::{SpecsConfig, WaveMode};
pub use supervisor::{
    ApprovalLevel, ApprovalLevelPreset, BrokerPublish, BudgetCost, ConflictConfig,
    CorrectionConfig, DEFAULT_COMMITTED_IDLE_SECONDS, DEFAULT_WAKE_GAP_SECONDS, DefaultMode,
    EscalationConfig, LearningsConfig, OnExhausted, SESSION_ID_PLACEHOLDER, SupervisorConfig,
    TellConfig, TellMode, approval_flags, resolve_approval_flags, resolve_resume_args,
    resolve_session_id_args,
};

/// Governance document paths.
///
/// Each field is a pointer to a user-maintained document or directory that
/// describes some aspect of the project's governance (ADRs, test strategy,
/// security checklist, Definition of Done, project constitution).
///
/// All fields are optional and stored as raw [`PathBuf`] values. Relative
/// paths are resolved against the repository root at *use time* by
/// downstream consumers, not at config-load time. Absolute paths are
/// preserved as-is. No filesystem existence check is performed during
/// config-load — pointing at a path that doesn't exist is a runtime
/// concern, not a parse error.
///
/// This struct is storage-only: nothing in `git_paw::config` reads the
/// referenced documents or enforces any rubric against them. The runtime
/// consumer lives in the parallel `governance-context` capability.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GovernanceConfig {
    /// Directory containing ADR files. Project chooses the convention
    /// (Nygard, MADR, `adr-tools`, custom). git-paw does not dictate one.
    pub adr: Option<PathBuf>,
    /// Single Markdown file describing the project's test strategy.
    pub test_strategy: Option<PathBuf>,
    /// Single Markdown file containing the project's security checklist.
    pub security: Option<PathBuf>,
    /// Single Markdown file containing the project's Definition of Done.
    pub dod: Option<PathBuf>,
    /// Single Markdown file containing the project's constitution
    /// (`Spec Kit`'s `constitution.md` or any project's equivalent). May
    /// be auto-populated from `.specify/memory/constitution.md` when the
    /// `SpecKit` backend is active and the user has not set this field
    /// explicitly.
    pub constitution: Option<PathBuf>,
    /// Path to the repository README (e.g. `README.md`). Bring-your-own
    /// pointer surfaced by the MCP documentation tools; `None` by default,
    /// degrading the `get_readme` tool to a null result.
    pub readme: Option<PathBuf>,
    /// Path to the documentation root directory (e.g. `docs/src`).
    /// Bring-your-own pointer surfaced by the MCP documentation tools
    /// (`list_docs`/`get_doc`); `None` by default, degrading those tools to
    /// empty results.
    pub docs: Option<PathBuf>,
}

/// MCP server configuration.
///
/// Carries settings specific to the `git paw mcp` server: an optional `name`
/// that overrides the identity the server advertises in the `initialize`
/// handshake's `serverInfo.name`, and the repository's `allow_repo_writes`
/// consent for the MCP tools that write spec files.
///
/// Embedded as a plain (non-`Option`) field on [`PawConfig`] that the file
/// format defaults, so a config with no `[mcp]` section loads
/// [`McpConfig::default`] (`name: None`, `allow_repo_writes: false`) and
/// pre-existing configs round-trip
/// identically.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct McpConfig {
    /// Per-repo override for the MCP server's advertised identity
    /// (`serverInfo.name`). When `Some`, the server advertises this name in
    /// the `initialize` handshake; when `None` (the default), it advertises
    /// `"git-paw"`. This is independent of the client-side `mcpServers` key the
    /// user controls in their MCP client config — it lets multi-repo setups
    /// distinguish instances by the server's own identity.
    pub name: Option<String>,
    /// Repository consent for MCP tools that write file content into the
    /// working tree (the spec-authoring tools). Defaults to `false`. Honoured
    /// only from the repository's own `.git-paw/config.toml`:
    /// [`PawConfig::merged_with`] takes the repository value alone, so a
    /// user-level value never applies. The MCP server reads it once at
    /// startup.
    pub allow_repo_writes: bool,
}

/// Enforcement mode for the opsx role-gating guard.
///
/// Governs how the broker reacts when a non-supervisor agent commits an
/// `OpenSpec` archive operation (see the `opsx-role-gating` capability). The
/// serde wire values are the lowercase strings `"warn"`, `"block"`, and
/// `"off"`; an absent `[opsx].role_gating` resolves to [`Self::Warn`].
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum RoleGatingMode {
    /// Publish an `agent.feedback` to the offending agent and record an
    /// `agent.learning` with category `permission_pattern`. The default.
    #[default]
    Warn,
    /// Warn behaviour PLUS publish an `agent.feedback` targeted at the
    /// supervisor requesting it revert the offending commit via its
    /// merge-orchestration skill.
    Block,
    /// Disable the guard entirely — no classification, feedback, or learning.
    Off,
}

/// opsx (`OpenSpec`) integration configuration.
///
/// Currently carries the single `role_gating` knob. Embedded as
/// `Option<OpsxConfig>` on [`PawConfig`] so configs without an `[opsx]`
/// section round-trip identically.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpsxConfig {
    /// Enforcement mode for the role-gating guard. `None` (the absent
    /// default) resolves to [`RoleGatingMode::Warn`] via
    /// [`OpsxConfig::role_gating_mode`].
    pub role_gating: Option<RoleGatingMode>,
}

impl OpsxConfig {
    /// Resolves the effective role-gating mode, defaulting to
    /// [`RoleGatingMode::Warn`] when the field is absent.
    #[must_use]
    pub fn role_gating_mode(&self) -> RoleGatingMode {
        self.role_gating.unwrap_or_default()
    }
}

/// Session logging configuration.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoggingConfig {
    /// Whether session logging is enabled.
    pub enabled: bool,
    /// Whether each coding agent's terminal output is captured into the
    /// session record. `None` means on; read through
    /// [`LoggingConfig::captures_terminal`].
    pub capture_terminal: Option<bool>,
    /// How many session records to keep under `.git-paw/logs/`; a fresh
    /// launch prunes the oldest beyond it. `None` keeps every record.
    pub retain_sessions: Option<std::num::NonZeroU32>,
}

impl LoggingConfig {
    /// Whether terminal capture is on, defaulting to `true` when unset.
    #[must_use]
    pub fn captures_terminal(&self) -> bool {
        self.capture_terminal.unwrap_or(true)
    }
}

/// Placement of agent worktrees relative to the repository.
///
/// Selects where [`crate::git::create_worktree`] creates a worktree:
///
/// - `Sibling` — the v0.7.0 layout: `<repo_parent>/<project>-<branch-slug>`,
///   beside the repository in its parent directory. This is the
///   default-on-absent value so pre-existing configs (and sessions created
///   before this field existed) behave identically to v0.7.0.
/// - `Child` — the contained layout: `<repo_root>/.git-paw/worktrees/<branch-slug>`,
///   inside the repository. New repos opt into this via `git paw init`,
///   enabling a project-scoped permission model (one grant for
///   `.git-paw/worktrees/` instead of scattered sibling directories).
///
/// The serde wire values are the lowercase strings `"child"` and `"sibling"`.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum WorktreePlacement {
    /// Create worktrees beside the repository at
    /// `<repo_parent>/<project>-<branch-slug>` (the v0.7.0 layout). The
    /// default when `worktree_placement` is absent.
    #[default]
    Sibling,
    /// Create worktrees inside the repository at
    /// `<repo_root>/.git-paw/worktrees/<branch-slug>`.
    Child,
}

/// Env-file provisioning for agent worktrees (`[worktree.env]`).
///
/// `copy` names files, relative to the repository root, that git-paw copies
/// verbatim into each new worktree after the worktree is created and before the
/// agent CLI launches. The propagated file is an independent copy, never a
/// symlink, so a worktree's edits never reach the source or a sibling worktree.
///
/// git-paw supplies no default filename — an absent table (or an empty `copy`)
/// copies nothing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorktreeEnvConfig {
    /// Repository-root-relative paths to copy into each new worktree.
    ///
    /// An entry with no matching source file is skipped with a warning; the
    /// worktree creation still succeeds. Absolute paths and paths escaping the
    /// repository root (`..`) are rejected with a warning.
    pub copy: Vec<String>,
}

/// Per-worktree port allocation (`[worktree.ports]`).
///
/// Each worktree is assigned a port *block* derived from its runtime slot:
/// `base + slot * stride`. The Nth entry of `vars` receives
/// `base + slot * stride + N`, written into the worktree's generated
/// `.env.local`.
///
/// Assignment is deterministic, not probed — git-paw does not scan the host for
/// free ports, so an allocated port can still be occupied by an unrelated
/// process. Resolve that by changing `base` or `stride`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorktreePortsConfig {
    /// First port of the first worktree's block.
    pub base: u16,
    /// Block size per worktree. SHOULD be at least `vars.len()`, otherwise
    /// adjacent worktrees' blocks would overlap; see
    /// [`WorktreePortsConfig::effective_stride`].
    pub stride: u16,
    /// Environment-variable names that receive sequential ports within the
    /// block. Empty (the default) writes no port lines — git-paw supplies no
    /// default port variables.
    pub vars: Vec<String>,
}

impl WorktreePortsConfig {
    /// Returns the stride actually used for block arithmetic: the configured
    /// `stride` clamped up to `vars.len()`.
    ///
    /// A `stride` smaller than the number of `vars` would make adjacent
    /// worktrees' blocks overlap, handing two live agents the same port.
    /// Clamping up keeps blocks disjoint; [`Self::stride_warning`] surfaces the
    /// misconfiguration to the operator.
    #[must_use]
    pub fn effective_stride(&self) -> u16 {
        let needed = u16::try_from(self.vars.len()).unwrap_or(u16::MAX);
        self.stride.max(needed)
    }

    /// Returns a human-readable warning when `stride` is smaller than the
    /// number of `vars` (blocks would overlap), otherwise `None`.
    #[must_use]
    pub fn stride_warning(&self) -> Option<String> {
        let needed = u16::try_from(self.vars.len()).unwrap_or(u16::MAX);
        (self.stride < needed).then(|| {
            format!(
                "[worktree.ports] stride = {} is smaller than the {} declared vars; \
                 adjacent worktree port blocks would overlap. Using stride = {needed}.",
                self.stride,
                self.vars.len()
            )
        })
    }
}

/// Per-worktree lifecycle hooks (`[worktree.hooks]`).
///
/// Both commands are consumer-authored and optional. `on_create` runs after the
/// env copies and port allocation, before the agent's CLI launches; `on_remove`
/// runs when the worktree is removed or purged, before the directory is deleted.
/// Each is executed with the worktree as its working directory, and
/// `{worktree_id}` / `{worktree_path}` are substituted first.
///
/// The hooks exist because the remaining runtime collision — a shared database,
/// container, or tenant — is irreducibly stack-specific. git-paw ships the
/// mechanism (run a command, capture its `KEY=value` stdout, substitute the
/// worktree's identity) and never a driver or a policy: no database, stack, or
/// default command is assumed.
///
/// The commands run with the operator's own privileges, exactly like
/// [`CustomCli::command`] and the `[supervisor]` commands. git-paw never builds a
/// hook command from broker, network, or agent input — only from this config.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorktreeHooksConfig {
    /// Command run in a freshly provisioned worktree, before the agent starts.
    ///
    /// Its stdout is parsed as `KEY=value` lines and merged into the same
    /// `.env.local` managed block port allocation writes, so a hook that
    /// provisions an isolated resource can hand its connection details to the
    /// agent. A non-zero exit fails that worktree's provisioning.
    pub on_create: Option<String>,
    /// Command run at `git paw remove` / `git paw purge`, before the worktree
    /// directory is deleted, so per-worktree resources are torn down.
    ///
    /// A non-zero exit is surfaced as a warning and does NOT block removal — a
    /// failed teardown must never strand a worktree.
    pub on_remove: Option<String>,
}

/// Repo-local download caches shared into each worktree
/// (`[worktree.shared_deps]`).
///
/// Each `links` entry is a repository-relative, gitignored directory that every
/// worktree reaches through a symlink to the same path in the main working
/// tree, so a cache the operator already populated is not re-downloaded per
/// worktree. Only the listed entries are shared — no entry is derived from a
/// stack or enabled by default. Build and install output is always refused (see
/// [`crate::worktree_provision::FORBIDDEN_OUTPUTS`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorktreeSharedDepsConfig {
    /// Repository-relative cache directories to share. Empty shares nothing.
    pub links: Vec<String>,
}

/// Per-worktree runtime provisioning (`[worktree]`).
///
/// Every sub-table is optional and opt-in: with none present git-paw creates
/// worktrees exactly as it did before this table existed — copying no files,
/// generating no `.env.local`, linking no cache, and running no hook.
///
/// This table is independent of the top-level `worktree_placement` field, which
/// is deliberately left where it is so pre-existing configs keep parsing
/// unchanged.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorktreeConfig {
    /// Env files copied into each new worktree.
    pub env: Option<WorktreeEnvConfig>,
    /// Per-worktree port block allocation.
    pub ports: Option<WorktreePortsConfig>,
    /// Consumer commands run at worktree create and remove.
    pub hooks: Option<WorktreeHooksConfig>,
    /// Repo-local caches shared into each worktree by symlink.
    pub shared_deps: Option<WorktreeSharedDepsConfig>,
}

impl WorktreeConfig {
    /// Returns `true` when no sub-table is configured, i.e. provisioning is a
    /// no-op and worktree creation behaves exactly as in prior versions.
    #[must_use]
    pub fn is_inert(&self) -> bool {
        self.env.is_none()
            && self.ports.is_none()
            && self.hooks.is_none()
            && self.shared_deps.is_none()
    }

    /// Returns the declared shared-cache entries, empty when
    /// `[worktree.shared_deps]` is absent or lists no `links`.
    #[must_use]
    pub fn shared_links(&self) -> &[String] {
        self.shared_deps
            .as_ref()
            .map_or(&[], |s| s.links.as_slice())
    }

    /// Returns the configured `on_create` command, or `None` when no hook is
    /// declared.
    #[must_use]
    pub fn on_create_hook(&self) -> Option<&str> {
        self.hooks.as_ref()?.on_create.as_deref()
    }

    /// Returns the configured `on_remove` command, or `None` when no hook is
    /// declared.
    #[must_use]
    pub fn on_remove_hook(&self) -> Option<&str> {
        self.hooks.as_ref()?.on_remove.as_deref()
    }
}

/// Top-level git-paw configuration.
///
/// All fields are optional — absent config files produce empty defaults.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PawConfig {
    /// Default CLI to use when none is specified.
    pub default_cli: Option<String>,

    /// Default CLI for `--from-specs` (bypasses picker when set).
    pub default_spec_cli: Option<String>,

    /// The start mode used when no mode flag is given; `None` prompts.
    pub default_mode: Option<DefaultMode>,

    /// Default worker profile: pre-selected in the picker ahead of
    /// `default_cli`, and the session-wide fallback before `default_cli`.
    pub default_profile: Option<ProfileName>,

    /// Prefix for spec-derived branch names (default: `"spec/"`).
    pub branch_prefix: Option<String>,

    /// Whether to enable tmux mouse mode for sessions.
    pub mouse: Option<bool>,

    /// Custom CLI definitions keyed by name.
    pub clis: HashMap<String, CustomCli>,

    /// Named presets keyed by name.
    pub presets: HashMap<String, Preset>,

    /// Agent profiles keyed by name (`[profiles.<name>]`), validated at load.
    pub profiles: BTreeMap<ProfileName, ProfileEntry>,

    /// Spec scanning configuration.
    pub specs: Option<SpecsConfig>,

    /// Session logging configuration.
    pub logging: Option<LoggingConfig>,

    /// Dashboard configuration.
    pub dashboard: Option<DashboardConfig>,

    /// HTTP broker configuration.
    pub broker: BrokerConfig,

    /// The coordination group: the `[orchestrator]`, `[workers]` and
    /// `[drive]` tables, held as one unit so they merge as one. `None` when
    /// the file sets none of them.
    pub supervisor: Option<SupervisorConfig>,

    /// Governance document path pointers.
    ///
    /// All sub-fields are optional. Absence is equivalent to an empty
    /// `[governance]` section; v0.4 configs (no `[governance]` at all) load
    /// with `GovernanceConfig::default()` here.
    pub governance: GovernanceConfig,

    /// Layout configuration for git-paw-managed tmux sessions.
    ///
    /// Absent `[layout]` (v0.5.0 and earlier configs) loads as `None`, which
    /// [`PawConfig::border_affordances_enabled`] resolves to the default
    /// (affordances on).
    pub layout: Option<LayoutConfig>,

    /// opsx (`OpenSpec`) integration configuration.
    ///
    /// Absent `[opsx]` (v0.5.0 and earlier configs) loads as `None`, which
    /// [`PawConfig::role_gating_mode`] resolves to the default
    /// ([`RoleGatingMode::Warn`]).
    pub opsx: Option<OpsxConfig>,

    /// MCP server configuration.
    ///
    /// Absent `[mcp]` (v0.6.0 and earlier configs) loads as
    /// [`McpConfig::default`] (`name: None`), so the MCP server advertises the
    /// default `"git-paw"` identity and pre-existing configs round-trip
    /// unchanged.
    pub mcp: McpConfig,

    /// Placement of agent worktrees relative to the repository
    /// (`"child"` or `"sibling"`).
    ///
    /// Absent (every v0.7.0 and earlier config) resolves to
    /// [`WorktreePlacement::Sibling`] via [`PawConfig::worktree_placement`],
    /// preserving the v0.7.0 sibling layout exactly. `git paw init` writes
    /// `"child"` for new repos. Serialised with `skip_serializing_if` so a
    /// default value never appears in round-tripped configs, keeping
    /// pre-existing configs byte-stable.
    pub worktree_placement: Option<WorktreePlacement>,

    /// Base URL of the documentation site the bundled `docs-fetch` helper
    /// targets for discovery (`llms.txt`) and page retrieval.
    ///
    /// Absent (every config without the field) resolves to
    /// [`DEFAULT_DOCS_BASE_URL`] via [`PawConfig::docs_base_url`] — git-paw's
    /// published documentation site. A fork or mirror sets this to retarget
    /// the helper. Serialised with `skip_serializing_if` so the default never
    /// appears in round-tripped configs, keeping pre-existing configs
    /// byte-stable.
    pub docs_base_url: Option<String>,

    /// `git paw finish` merge policy (`[finish]`).
    ///
    /// Absent (every config written before this table existed) loads as
    /// `None`, which [`PawConfig::finish_strategy`] resolves to
    /// [`FinishStrategy::FfOnly`].
    pub finish: Option<FinishConfig>,

    /// Per-worktree runtime provisioning (`[worktree.env]` /
    /// `[worktree.ports]`).
    ///
    /// Absent (every config written before this table existed) loads as `None`,
    /// which [`PawConfig::worktree_runtime`] resolves to an inert
    /// [`WorktreeConfig::default`] — no files copied, no `.env.local`
    /// generated. Declared last in the struct so the TOML serializer emits this
    /// table after every scalar key.
    pub worktree: Option<WorktreeConfig>,
}

/// Default documentation site the `docs-fetch` helper targets when
/// `docs_base_url` is unset. Kept in sync with the fallback baked into
/// `assets/agent-skills/docs-fetch/scripts/docs-fetch.sh`.
pub const DEFAULT_DOCS_BASE_URL: &str = "https://bearicorn.github.io/git-paw";

impl PawConfig {
    /// Returns a new config that merges `overlay` on top of `self`.
    ///
    /// Scalar fields from `overlay` take precedence when present.
    /// Map fields are merged with `overlay` entries winning on key collisions.
    #[must_use]
    pub fn merged_with(&self, overlay: &Self) -> Self {
        let mut clis = self.clis.clone();
        for (k, v) in &overlay.clis {
            clis.insert(k.clone(), v.clone());
        }

        let mut presets = self.presets.clone();
        for (k, v) in &overlay.presets {
            presets.insert(k.clone(), v.clone());
        }

        let mut profiles = self.profiles.clone();
        for (k, v) in &overlay.profiles {
            profiles.insert(k.clone(), v.clone());
        }

        Self {
            default_cli: overlay
                .default_cli
                .clone()
                .or_else(|| self.default_cli.clone()),
            default_spec_cli: overlay
                .default_spec_cli
                .clone()
                .or_else(|| self.default_spec_cli.clone()),
            default_mode: overlay.default_mode.or(self.default_mode),
            default_profile: overlay
                .default_profile
                .clone()
                .or_else(|| self.default_profile.clone()),
            branch_prefix: overlay
                .branch_prefix
                .clone()
                .or_else(|| self.branch_prefix.clone()),
            mouse: overlay.mouse.or(self.mouse),
            clis,
            presets,
            profiles,
            specs: overlay.specs.clone().or_else(|| self.specs.clone()),
            logging: overlay.logging.clone().or_else(|| self.logging.clone()),
            dashboard: overlay.dashboard.clone().or_else(|| self.dashboard.clone()),
            // Whole section, except `port`: a repo `[broker]` that does not pin
            // one keeps the global file's pin.
            broker: if overlay.broker == BrokerConfig::default() {
                self.broker.clone()
            } else {
                BrokerConfig {
                    port: overlay.broker.port.or(self.broker.port),
                    ..overlay.broker.clone()
                }
            },
            supervisor: merge_coordination(self.supervisor.as_ref(), overlay.supervisor.as_ref()),
            governance: GovernanceConfig {
                adr: overlay
                    .governance
                    .adr
                    .clone()
                    .or_else(|| self.governance.adr.clone()),
                test_strategy: overlay
                    .governance
                    .test_strategy
                    .clone()
                    .or_else(|| self.governance.test_strategy.clone()),
                security: overlay
                    .governance
                    .security
                    .clone()
                    .or_else(|| self.governance.security.clone()),
                dod: overlay
                    .governance
                    .dod
                    .clone()
                    .or_else(|| self.governance.dod.clone()),
                constitution: overlay
                    .governance
                    .constitution
                    .clone()
                    .or_else(|| self.governance.constitution.clone()),
                readme: overlay
                    .governance
                    .readme
                    .clone()
                    .or_else(|| self.governance.readme.clone()),
                docs: overlay
                    .governance
                    .docs
                    .clone()
                    .or_else(|| self.governance.docs.clone()),
            },
            layout: overlay.layout.clone().or_else(|| self.layout.clone()),
            opsx: overlay.opsx.clone().or_else(|| self.opsx.clone()),
            mcp: McpConfig {
                name: overlay.mcp.name.clone().or_else(|| self.mcp.name.clone()),
                // Repository consent only: the user-level value never applies.
                allow_repo_writes: overlay.mcp.allow_repo_writes,
            },
            worktree_placement: overlay.worktree_placement.or(self.worktree_placement),
            docs_base_url: overlay
                .docs_base_url
                .clone()
                .or_else(|| self.docs_base_url.clone()),
            finish: overlay.finish.clone().or_else(|| self.finish.clone()),
            worktree: overlay.worktree.clone().or_else(|| self.worktree.clone()),
        }
    }

    /// Resolves the effective per-worktree runtime provisioning config,
    /// returning an inert [`WorktreeConfig::default`] when `[worktree]` is
    /// absent.
    #[must_use]
    pub fn worktree_runtime(&self) -> WorktreeConfig {
        self.worktree.clone().unwrap_or_default()
    }

    /// Resolves the effective docs base URL for the `docs-fetch` helper,
    /// defaulting to [`DEFAULT_DOCS_BASE_URL`] when `docs_base_url` is absent.
    #[must_use]
    pub fn docs_base_url(&self) -> &str {
        self.docs_base_url
            .as_deref()
            .unwrap_or(DEFAULT_DOCS_BASE_URL)
    }

    /// Resolves the effective worktree placement for this config, defaulting
    /// to [`WorktreePlacement::Sibling`] when `worktree_placement` is absent.
    #[must_use]
    pub fn worktree_placement(&self) -> WorktreePlacement {
        self.worktree_placement.unwrap_or_default()
    }

    /// Resolves the `git paw finish` merge policy, defaulting to
    /// [`FinishStrategy::FfOnly`] when `[finish]` or its `strategy` is absent.
    #[must_use]
    pub fn finish_strategy(&self) -> FinishStrategy {
        self.finish
            .as_ref()
            .and_then(|f| f.strategy)
            .unwrap_or_default()
    }

    /// Resolves the effective opsx role-gating mode for this config,
    /// defaulting to [`RoleGatingMode::Warn`] when `[opsx]` or its
    /// `role_gating` field is absent.
    #[must_use]
    pub fn role_gating_mode(&self) -> RoleGatingMode {
        self.opsx
            .as_ref()
            .map(OpsxConfig::role_gating_mode)
            .unwrap_or_default()
    }

    /// Resolve whether the border affordances should be applied, defaulting to
    /// `true` when the `[layout]` section or its `border_affordances` field is
    /// absent.
    #[must_use]
    pub fn border_affordances_enabled(&self) -> bool {
        self.layout
            .as_ref()
            .is_none_or(LayoutConfig::border_affordances_enabled)
    }

    /// The agent-grid settings for one launch: `max_agents` from
    /// `max_agents_flag` (`git paw start --max-agents`), else
    /// `[layout] max_agents`, else the default; `agents_per_row` from
    /// `[layout] agents_per_row`, else the default.
    #[must_use]
    pub fn grid_settings(&self, max_agents_flag: Option<usize>) -> crate::surface::GridSettings {
        let defaults = crate::surface::GridSettings::default();
        let layout = self.layout.as_ref();
        crate::surface::GridSettings {
            max_agents: max_agents_flag
                .or_else(|| layout.and_then(|l| l.max_agents))
                .unwrap_or(defaults.max_agents),
            agents_per_row: layout
                .and_then(|l| l.agents_per_row)
                .unwrap_or(defaults.agents_per_row),
        }
    }

    /// Resolves the effective MCP server identity advertised in the
    /// `initialize` handshake's `serverInfo.name`.
    ///
    /// Returns the configured `[mcp].name` when set, otherwise the default
    /// `"git-paw"`.
    #[must_use]
    pub fn mcp_server_name(&self) -> String {
        self.mcp
            .name
            .clone()
            .unwrap_or_else(|| "git-paw".to_string())
    }

    /// Returns the profile named `name`, if one is configured.
    #[must_use]
    pub fn profile(&self, name: &str) -> Option<&ProfileEntry> {
        self.profiles
            .iter()
            .find(|(k, _)| k.as_str() == name)
            .map(|(_, v)| v)
    }

    /// Worker profiles in name order.
    pub fn worker_profiles(&self) -> impl Iterator<Item = (&ProfileName, &ProfileEntry)> {
        self.profiles
            .iter()
            .filter(|(_, p)| p.kind == ProfileKind::Worker)
    }

    /// Delegate profiles in name order.
    pub fn delegate_profiles(&self) -> impl Iterator<Item = (&ProfileName, &ProfileEntry)> {
        self.profiles
            .iter()
            .filter(|(_, p)| p.kind == ProfileKind::Delegate)
    }

    /// Returns a preset by name, if it exists.
    pub fn get_preset(&self, name: &str) -> Option<&Preset> {
        self.presets.get(name)
    }

    /// Returns the dashboard configuration, if it exists.
    pub fn get_dashboard(&self) -> Option<&DashboardConfig> {
        self.dashboard.as_ref()
    }
}

/// Merges the coordination group: `overlay`'s group replaces `base`'s as one
/// unit, except the worker and orchestrator approvals, which merge per value
/// so an unset approval never overrides a set one.
fn merge_coordination(
    base: Option<&SupervisorConfig>,
    overlay: Option<&SupervisorConfig>,
) -> Option<SupervisorConfig> {
    match (base, overlay) {
        (Some(base), Some(overlay)) => Some(SupervisorConfig {
            agent_approval: overlay.agent_approval.or(base.agent_approval),
            approval: overlay.approval.or(base.approval),
            ..overlay.clone()
        }),
        (base, overlay) => overlay.or(base).cloned(),
    }
}

/// Returns the path to the global config file (`~/.config/git-paw/config.toml`).
pub fn global_config_path() -> Result<PathBuf, PawError> {
    crate::dirs::config_dir()
        .map(|d| d.join("git-paw").join("config.toml"))
        .ok_or_else(|| PawError::ConfigError("could not determine config directory".into()))
}

/// Returns the path to a repo-level config file (`.git-paw/config.toml`).
pub fn repo_config_path(repo_root: &Path) -> PathBuf {
    repo_root.join(".git-paw").join("config.toml")
}

/// One warning loading a config file produced: a migration note, a
/// worktree-runtime warning or a deprecated key or table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigWarning {
    /// The file the warning is about.
    pub path: PathBuf,
    /// The line to show the user, prefix (`note:` / `warning:`) and path
    /// included.
    pub line: String,
}

impl std::fmt::Display for ConfigWarning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.line)
    }
}

/// A loaded configuration and the warnings the load found.
///
/// Loading never prints. The command that loaded the configuration emits the
/// warnings once through its output sink ([`Loaded::emit`]); a repeated load
/// in the same command drops them with [`Loaded::discard_warnings`].
#[must_use = "a loaded config carries warnings: emit them or discard them explicitly"]
#[derive(Debug, Clone, Default)]
pub struct Loaded {
    /// The configuration.
    pub config: PawConfig,
    /// The warnings, in the order the files produced them.
    pub warnings: Vec<ConfigWarning>,
}

impl Loaded {
    /// Writes each warning to `out` and returns the configuration.
    pub fn emit(self, out: &mut dyn crate::commands::Output) -> PawConfig {
        for warning in &self.warnings {
            out.warn(&warning.line);
        }
        self.config
    }

    /// Returns the configuration, dropping the warnings: for a load whose
    /// command already emitted them, or a caller with no user to show them to.
    #[must_use]
    pub fn discard_warnings(self) -> PawConfig {
        self.config
    }
}

/// Loads a [`PawConfig`] from a TOML file with the warnings it produces,
/// returning `Ok(None)` if the file does not exist. Writes nothing to stderr.
pub(crate) fn load_config_file(path: &Path) -> Result<Option<Loaded>, PawError> {
    match fs::read_to_string(path) {
        Ok(contents) => {
            let parsed = parse_config_str(&contents)
                .map_err(|e| PawError::ConfigError(format!("{}: {e}", path.display())))?;
            let context = path.display().to_string();
            let notes: Vec<String> = parsed
                .notes
                .iter()
                .map(|note| format!("note: {context}: {note}"))
                .collect();
            if let Some(rejection) = load_rejections(&parsed.config).into_iter().next() {
                return Err(with_notes(rejection.into_error(path), &notes));
            }
            let mut lines = notes;
            lines.extend(
                worktree_runtime_warnings(&parsed.config)
                    .into_iter()
                    .map(|warning| format!("warning: {context}: {warning}")),
            );
            lines.extend(
                version1_warning_groups(&parsed.version1_paths)
                    .iter()
                    .map(|deps| crate::deprecation::notice_for(deps, Some(&context))),
            );
            if !parsed.v1_auto_paths.is_empty() {
                lines.push(crate::deprecation::notice_at(
                    &crate::deprecation::V1_AUTO_APPROVAL,
                    &parsed.v1_auto_paths,
                    Some(&context),
                    &migrate::v1_auto_detail(&parsed.v1_auto_paths),
                ));
            }
            let warnings = lines
                .into_iter()
                .map(|line| ConfigWarning {
                    path: path.to_path_buf(),
                    line,
                })
                .collect();
            Ok(Some(Loaded {
                config: parsed.config,
                warnings,
            }))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(PawError::ConfigError(format!("{}: {e}", path.display()))),
    }
}

/// A rejected load's error with the file's migration notes after the
/// reason. The loader does not print, and there is no config to return the
/// notes with; keeping the reason as the error's first line means the notes
/// add to it rather than bury it.
fn with_notes(error: PawError, notes: &[String]) -> PawError {
    match error {
        PawError::ConfigError(message) if !notes.is_empty() => {
            PawError::ConfigError(format!("{message}\n{}", notes.join("\n")))
        }
        other => other,
    }
}

/// Groups the registry entries of `version1_paths` into warning lines: one
/// per version-2 family, in first-seen order, and one for the dropped
/// auto-approval tables, which belong to no family.
#[must_use]
pub fn version1_warning_groups(
    version1_paths: &[&'static migrate::KeyMove],
) -> Vec<Vec<&'static crate::deprecation::Deprecation>> {
    let mut groups: Vec<(Option<&str>, Vec<&'static crate::deprecation::Deprecation>)> = Vec::new();
    for m in version1_paths {
        let Some(dep) = crate::deprecation::lookup(&m.from.to_string()) else {
            continue;
        };
        let family = m.family();
        match groups.iter_mut().find(|(f, _)| *f == family) {
            Some((_, deps)) => deps.push(dep),
            None => groups.push((family, vec![dep])),
        }
    }
    groups.into_iter().map(|(_, deps)| deps).collect()
}

/// The deprecation lines loading `raw` from `path` returns, in order.
#[must_use]
pub fn version1_warnings(path: &Path, raw: &str) -> Vec<String> {
    let Ok(table) = toml::from_str::<toml::Table>(raw) else {
        return Vec::new();
    };
    let doc = toml::Value::Table(table);
    if migrate::declared_version(&doc) != Ok(1) {
        return Vec::new();
    }
    let context = path.display().to_string();
    let mut lines: Vec<String> = version1_warning_groups(&migrate::v1_paths_in(&doc))
        .iter()
        .map(|deps| crate::deprecation::notice_for(deps, Some(&context)))
        .collect();
    let auto_paths = migrate::v1_auto_paths(&doc);
    if !auto_paths.is_empty() {
        lines.push(crate::deprecation::notice_at(
            &crate::deprecation::V1_AUTO_APPROVAL,
            &auto_paths,
            Some(&context),
            &migrate::v1_auto_detail(&auto_paths),
        ));
    }
    lines
}

/// A config document after the load pipeline.
struct ParsedConfig {
    config: PawConfig,
    notes: Vec<migrate::MigrationNote>,
    /// The version-1 locations the document set, in mapping order.
    version1_paths: Vec<&'static migrate::KeyMove>,
    /// The dotted version-1 approval locations that wrote `"auto"`.
    v1_auto_paths: Vec<String>,
}

/// Parses config text through the load pipeline: generic TOML document,
/// declared version, layout checks, in-memory migration to
/// [`migrate::CURRENT_CONFIG_VERSION`], then the typed deserialize into
/// [`wire::ConfigFile`] and the mapping to the model.
///
/// When the document has no `[supervisor]` table the typed deserialize reads
/// the original text, so parse errors keep their line and column.
fn parse_config_str(contents: &str) -> Result<ParsedConfig, String> {
    let doc =
        toml::Value::Table(toml::from_str::<toml::Table>(contents).map_err(|e| e.to_string())?);
    let from = migrate::declared_version(&doc).map_err(|e| e.to_string())?;
    if let Some(error) = migrate::layout_errors(&doc, from).into_iter().next() {
        return Err(error.to_string());
    }
    let (version1_paths, v1_auto_paths) = if from == 1 {
        (migrate::v1_paths_in(&doc), migrate::v1_auto_paths(&doc))
    } else {
        (Vec::new(), Vec::new())
    };
    let implies_dashboard = from == 1 && migrate::v1_implies_dashboard(&doc);
    if doc.get("supervisor").is_none() && v1_auto_paths.is_empty() && !implies_dashboard {
        let file = toml::from_str::<wire::ConfigFile>(contents).map_err(|e| e.to_string())?;
        return Ok(ParsedConfig {
            config: file.into(),
            notes: Vec::new(),
            version1_paths,
            v1_auto_paths,
        });
    }
    check_dropped_tables(&doc)?;
    let (doc, notes) = migrate::to_current(doc, from, migrate::STEPS);
    let file = doc
        .try_into::<wire::ConfigFile>()
        .map_err(|e| e.to_string())?;
    Ok(ParsedConfig {
        config: file.into(),
        notes,
        version1_paths,
        v1_auto_paths,
    })
}

/// Type-checks the version-1 auto-approval tables the migration is about to
/// drop, so a malformed one still fails loading as it did before.
fn check_dropped_tables(doc: &toml::Value) -> Result<(), String> {
    let supervisor = doc.get("supervisor");
    if let Some(table) = supervisor.and_then(|s| s.get("auto_approve")) {
        table
            .clone()
            .try_into::<wire::AutoApproveConfig>()
            .map_err(|e| format!("[supervisor.auto_approve]: {e}"))?;
    }
    if let Some(table) = supervisor.and_then(|s| s.get("common_dev_allowlist")) {
        table
            .clone()
            .try_into::<wire::CommonDevAllowlistConfig>()
            .map_err(|e| format!("[supervisor.common_dev_allowlist]: {e}"))?;
    }
    Ok(())
}

impl std::str::FromStr for PawConfig {
    type Err = PawError;

    /// Parses `config.toml` text exactly as loading a file does — version
    /// check, migration and the typed deserialize — without the
    /// cross-field validation [`load_repo_config`] adds.
    fn from_str(contents: &str) -> Result<Self, Self::Err> {
        parse_config_str(contents)
            .map(|parsed| parsed.config)
            .map_err(PawError::ConfigError)
    }
}

impl PawConfig {
    /// Whether the merged configuration starts in coordinated mode when no
    /// mode flag is given (`default_mode = "coordinated"`).
    #[must_use]
    pub fn coordinated_by_default(&self) -> bool {
        self.default_mode == Some(DefaultMode::Coordinated)
    }

    /// The coordination group when the configuration starts in coordinated
    /// mode by default: the configured tables, or their defaults.
    #[must_use]
    pub fn coordination_when_coordinated(&self) -> Option<SupervisorConfig> {
        self.coordinated_by_default()
            .then(|| self.supervisor.clone().unwrap_or_default())
    }

    /// Serializes this configuration in the `config.toml` format git-paw
    /// writes.
    pub fn to_toml(&self) -> Result<String, PawError> {
        toml::to_string_pretty(&wire::ConfigFile::from(self))
            .map_err(|e| PawError::ConfigError(e.to_string()))
    }
}

/// A value git-paw refuses to load: the dotted key it concerns and why.
///
/// [`load_rejections`] collects every one of them, so `git paw config check`
/// can list them all; loading fails on the first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadRejection {
    /// Dotted key path, for example `clis.x.approval_args`.
    pub key_path: String,
    /// The reason, without the file path.
    pub message: String,
}

impl LoadRejection {
    fn new(key_path: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            key_path: key_path.into(),
            message: message.into(),
        }
    }

    fn into_error(self, path: &Path) -> PawError {
        PawError::ConfigError(format!("{}: {}", path.display(), self.message))
    }
}

/// Every value in `config` that loading rejects, in the order loading checks
/// them. Pure.
#[must_use]
pub fn load_rejections(config: &PawConfig) -> Vec<LoadRejection> {
    let mut out = cli_command_rejections(config);
    out.extend(approval_args_rejections(config));
    out.extend(session_template_rejections(config));
    out.extend(headless_args_rejections(config));
    out.extend(cli_family_rejections(config));
    out.extend(prompt_profile_pattern_rejections(config));
    out.extend(cli_sandbox_rejections(config));
    out.extend(delegate_args_rejections(config));
    out.extend(layout_grid_rejections(config));
    out
}

/// Rejects a `[layout] max_agents` or `agents_per_row` of `0`.
///
/// A grid of no agents, or rows of no panes, cannot be built; failing the
/// load names the key instead of failing later at launch.
fn layout_grid_rejections(config: &PawConfig) -> Vec<LoadRejection> {
    let Some(layout) = &config.layout else {
        return Vec::new();
    };
    [
        ("max_agents", layout.max_agents),
        ("agents_per_row", layout.agents_per_row),
    ]
    .into_iter()
    .filter(|(_, value)| *value == Some(0))
    .map(|(key, _)| {
        LoadRejection::new(
            format!("layout.{key}"),
            format!("[layout] {key} must be at least 1, got 0"),
        )
    })
    .collect()
}

/// `config`'s `[clis]` entries sorted by name, so findings come out in a
/// stable order.
fn sorted_clis(config: &PawConfig) -> Vec<(&String, &CustomCli)> {
    let mut clis: Vec<_> = config.clis.iter().collect();
    clis.sort_by_key(|(name, _)| *name);
    clis
}

/// Rejects a `[clis.<name>].command` that is empty or only whitespace.
///
/// [`launch_command`] substitutes `command` into the pane's launch line, so
/// a blank one quotes to an empty shell word and the pane fails with a bare
/// "command not found" naming nothing. Failing the load instead names the
/// entry the operator has to fix.
fn cli_command_rejections(config: &PawConfig) -> Vec<LoadRejection> {
    sorted_clis(config)
        .into_iter()
        .filter(|(_, cli)| cli.command.trim().is_empty())
        .map(|(name, _)| {
            LoadRejection::new(
                format!("clis.{name}.command"),
                format!(
                    "[clis.{name}] command is empty; set it to the binary or \
                     path the pane should launch"
                ),
            )
        })
        .collect()
}

/// Rejects `[clis.<name>].approval_args` maps whose keys are not one of the
/// four kebab-case approval-level names.
///
/// A typo'd level key would otherwise be silently ignored at flag
/// resolution, downgrading the security posture the operator explicitly
/// requested — so an unknown key fails the load, naming the bad key.
fn approval_args_rejections(config: &PawConfig) -> Vec<LoadRejection> {
    let mut out = Vec::new();
    for (name, cli) in sorted_clis(config) {
        let mut keys: Vec<_> = cli.approval_args.keys().collect();
        keys.sort();
        for key in keys {
            if !ApprovalLevel::KEBAB_NAMES.contains(&key.as_str()) {
                out.push(LoadRejection::new(
                    format!("clis.{name}.approval_args"),
                    format!(
                        "[clis.{name}] approval_args has invalid level key '{key}' \
                         (expected one of: \"manual\", \"accept-edits\", \"auto\", \"full-auto\")"
                    ),
                ));
            }
        }
    }
    out
}

/// Rejects `[clis.<name>].session_id_args` / `.resume_args` templates that
/// omit the `{{SESSION_ID}}` placeholder.
///
/// A template without the placeholder would still launch the CLI, silently
/// missing the substitution the whole feature depends on — so a typo'd or
/// hand-written template fails the load, naming the bad key (design D2).
fn session_template_rejections(config: &PawConfig) -> Vec<LoadRejection> {
    let mut out = Vec::new();
    for (name, cli) in sorted_clis(config) {
        for (key, template) in [
            ("session_id_args", &cli.session_id_args),
            ("resume_args", &cli.resume_args),
        ] {
            if let Some(template) = template
                && !template.contains(supervisor::SESSION_ID_PLACEHOLDER)
            {
                out.push(LoadRejection::new(
                    format!("clis.{name}.{key}"),
                    format!("[clis.{name}] {key} is missing the {{{{SESSION_ID}}}} placeholder"),
                ));
            }
        }
    }
    out
}

/// Rejects an empty `[clis.<name>].headless_args`.
///
/// An empty override would resolve to a headless form with no arguments and
/// spawn the CLI interactively with nobody at its terminal, so it fails the
/// load, naming the key. Omit the key to fall back to the built-in table.
fn headless_args_rejections(config: &PawConfig) -> Vec<LoadRejection> {
    sorted_clis(config)
        .into_iter()
        .filter(|(_, cli)| {
            cli.headless_args
                .as_deref()
                .is_some_and(|a| a.trim().is_empty())
        })
        .map(|(name, _)| {
            LoadRejection::new(
                format!("clis.{name}.headless_args"),
                format!(
                    "[clis.{name}] headless_args is empty; omit it to use the built-in \
                     headless form, or set the arguments that run one non-interactive turn"
                ),
            )
        })
        .collect()
}

/// Rejects a `[clis.<name>].family` that names no in-tree provider family.
///
/// A typo'd family would otherwise resolve `generic` and silently drop the
/// native flags, templates and MCP form the operator asked for, so it fails
/// the load, naming the key and the accepted values.
fn cli_family_rejections(config: &PawConfig) -> Vec<LoadRejection> {
    let mut out = Vec::new();
    for (name, cli) in sorted_clis(config) {
        if let Some(family) = cli.family.as_deref()
            && family.parse::<crate::agent_cli::CliFamily>().is_err()
        {
            out.push(LoadRejection::new(
                format!("clis.{name}.family"),
                format!(
                    "[clis.{name}] family has unknown value '{family}' (expected one of: {})",
                    crate::agent_cli::CliFamily::accepted_names()
                ),
            ));
        }
    }
    out
}

/// Rejects a `[clis.<name>].prompt_profile` pattern field that is not a valid
/// regular expression, naming `[clis.<name>].prompt_profile.<field>`.
///
/// Detectors then never see an invalid pattern, so they cannot panic on one
/// or skip it.
fn prompt_profile_pattern_rejections(config: &PawConfig) -> Vec<LoadRejection> {
    let mut out = Vec::new();
    for (name, cli) in sorted_clis(config) {
        if let Some(override_) = &cli.prompt_profile
            && let Err(e) = prompt_profile::validate_override_patterns(name, override_)
        {
            out.push(LoadRejection::new(format!("clis.{name}.prompt_profile"), e));
        }
    }
    out
}

/// Rejects a `[clis.<name>].sandbox` that is not `native` or `wrapper`, and a
/// `native` declaration for which no sandbox arguments resolve.
///
/// A `native` CLI with nothing to pass would launch unsandboxed while its
/// config claims otherwise, so it fails the load, naming both keys.
fn cli_sandbox_rejections(config: &PawConfig) -> Vec<LoadRejection> {
    use crate::agent_cli::{CliProfile, SandboxMode};
    let mut out = Vec::new();
    for (name, cli) in sorted_clis(config) {
        let Some(value) = cli.sandbox.as_deref() else {
            continue;
        };
        let key_path = format!("clis.{name}.sandbox");
        let Ok(mode) = value.parse::<SandboxMode>() else {
            out.push(LoadRejection::new(
                key_path,
                format!(
                    "[clis.{name}] sandbox has unknown value '{value}' (expected one of: {})",
                    SandboxMode::accepted_names()
                ),
            ));
            continue;
        };
        if mode == SandboxMode::Native
            && CliProfile::resolve(name, &config.clis)
                .native_sandbox_args()
                .is_none()
        {
            out.push(LoadRejection::new(
                key_path,
                format!(
                    "[clis.{name}] sandbox = \"native\" but no native sandbox arguments \
                     resolve for this CLI; set [clis.{name}] sandbox_args, or declare \
                     sandbox = \"wrapper\" if `command` is a sandbox wrapper"
                ),
            ));
        }
    }
    out
}

/// Rejects a delegate profile whose `args` carry a word that widens its CLI's
/// permissions ([`crate::agent_cli::CliProfile::widening_arg`]): a delegate's
/// level comes from `approval` alone, which refuses `full-auto` and makes an
/// `auto` run exclusive, so neither may be smuggled in through `args` — an
/// editing run would otherwise count as read-only.
fn delegate_args_rejections(config: &PawConfig) -> Vec<LoadRejection> {
    let mut out = Vec::new();
    for (name, entry) in config.delegate_profiles() {
        let Some(args) = entry.args.as_deref() else {
            continue;
        };
        if let Some(word) =
            crate::agent_cli::CliProfile::resolve(&entry.cli, &config.clis).widening_arg(args)
        {
            out.push(LoadRejection::new(
                format!("profiles.{name}.args"),
                format!(
                    "profiles.{name}: args carries `{word}`, which widens `{}`'s permissions; \
                     a delegate's level comes from approval alone (manual or auto)",
                    entry.cli
                ),
            ));
        }
    }
    out
}

/// Collects non-fatal warnings about the `[worktree]` runtime-provisioning
/// tables.
///
/// A misconfiguration here degrades gracefully (see
/// [`WorktreePortsConfig::effective_stride`]) rather than failing the load, so
/// these are surfaced as warnings on the config-validation path instead of
/// errors — a stale `stride` should never stop a session from starting.
#[must_use]
pub fn worktree_runtime_warnings(config: &PawConfig) -> Vec<String> {
    config
        .worktree
        .as_ref()
        .and_then(|w| w.ports.as_ref())
        .and_then(WorktreePortsConfig::stride_warning)
        .into_iter()
        .collect()
}

/// Loads only the repo-level configuration (`.git-paw/config.toml`).
///
/// Returns defaults if the file does not exist. Useful when you need to
/// update and save repo-level settings without clobbering global values.
///
/// Applies post-deserialise auto-wiring for governance documents (see
/// [`auto_wire_governance`]).
pub fn load_repo_config(repo_root: &Path) -> Result<Loaded, PawError> {
    let mut loaded = load_config_file(&repo_config_path(repo_root))?.unwrap_or_default();
    auto_wire_governance(&mut loaded.config, repo_root);
    Ok(loaded)
}

/// Populates `config.governance.constitution` from the configured spec
/// format's [`SpecBackend::constitution`](crate::specs::SpecBackend::constitution)
/// discovery when:
///
/// 1. The user has not set `governance.constitution` explicitly
///    (i.e. it is `None` after TOML deserialisation), AND
/// 2. A `[specs]` section with a known `type` is present, AND
/// 3. That format discovers a constitution (only Spec Kit does).
///
/// Explicit user values always win — even if the explicit value points
/// at a path that does not exist. The check is `is_some()`, not
/// `is_some_and(|p| p.exists())`, so an empty-string or invalid path
/// still suppresses auto-wiring. This lets users disable the auto-wiring
/// without deleting the constitution slot.
///
/// An untyped or unknown `[specs] type` never auto-wires.
fn auto_wire_governance(config: &mut PawConfig, repo_root: &Path) {
    if config.governance.constitution.is_some() {
        return;
    }
    let Some(specs_cfg) = config.specs.as_ref() else {
        return;
    };
    let Some(Ok(kind)) = specs_cfg
        .spec_type
        .as_deref()
        .map(str::parse::<crate::specs::SpecBackendKind>)
    else {
        return;
    };
    let Ok(Some(resolved)) = crate::specs::resolve_specs_dir(config, None, repo_root) else {
        return;
    };
    let specs_dir = repo_root.join(&resolved.dir);
    if let Some(detected) = kind.backend().constitution(&specs_dir) {
        config.governance.constitution = Some(detected);
    }
}

/// Loads the merged configuration for a repository.
///
/// Reads the user-level (global) config and the per-repo config, merging
/// them with repo settings taking precedence. Returns defaults if neither
/// file exists.
///
/// # Parameters
///
/// - `repo_root` — the repository root whose `.git-paw/config.toml` is the
///   repo-level config.
/// - `user_config_path` — controls which file is read as the user-level
///   (global) config:
///   - `None` resolves the user-level path via [`global_config_path`]
///     (platform default: `crate::dirs::config_dir().join("git-paw/config.toml")`).
///     This preserves v0.4 production behaviour and is what every internal
///     caller passes.
///   - `Some(p)` pins the user-level read to `p`. If `p` does not exist on
///     disk, the user-level side of the merge is the default `PawConfig`,
///     exactly as if no file existed at the platform-default path. This is
///     the discoverable test-isolation hook — pass an unused `TempDir`-rooted
///     path so the dev machine's real user-level config cannot leak into
///     the merged result.
///
/// See [`load_config_from`] for the lower-level primitive that takes both
/// paths explicitly (without the `Option` ergonomics).
pub fn load_config(repo_root: &Path, user_config_path: Option<&Path>) -> Result<Loaded, PawError> {
    let global_path = match user_config_path {
        Some(p) => p.to_path_buf(),
        None => global_config_path()?,
    };
    load_config_from(&global_path, repo_root)
}

/// Loads merged config from an explicit global path and repo root.
///
/// Applies post-merge auto-wiring for governance documents (see
/// [`auto_wire_governance`]).
pub fn load_config_from(global_path: &Path, repo_root: &Path) -> Result<Loaded, PawError> {
    let global = load_config_file(global_path)?.unwrap_or_default();
    let repo = load_config_file(&repo_config_path(repo_root))?.unwrap_or_default();
    let mut warnings = global.warnings;
    for warning in repo.warnings {
        if !warnings.contains(&warning) {
            warnings.push(warning);
        }
    }
    let mut merged = global.config.merged_with(&repo.config);
    // A profile in one file may name a CLI declared in the other.
    if let Some(rejection) = delegate_args_rejections(&merged).into_iter().next() {
        return Err(rejection.into_error(&repo_config_path(repo_root)));
    }
    auto_wire_governance(&mut merged, repo_root);
    Ok(Loaded {
        config: merged,
        warnings,
    })
}

/// Saves a [`PawConfig`] to the repo-level config file (`.git-paw/config.toml`).
pub fn save_repo_config(repo_root: &Path, config: &PawConfig) -> Result<(), PawError> {
    save_config_to(&repo_config_path(repo_root), config)
}

/// Writes a [`PawConfig`] to a TOML file atomically (temp file + rename).
pub(crate) fn save_config_to(path: &Path, config: &PawConfig) -> Result<(), PawError> {
    let dir = path
        .parent()
        .ok_or_else(|| PawError::ConfigError("invalid config path".into()))?;
    fs::create_dir_all(dir)
        .map_err(|e| PawError::ConfigError(format!("create config dir: {e}")))?;

    let contents = config.to_toml()?;

    // Atomic write: temp file + rename
    let tmp = path.with_extension("toml.tmp");
    fs::write(&tmp, &contents)
        .map_err(|e| PawError::ConfigError(format!("write temp config: {e}")))?;
    fs::rename(&tmp, path).map_err(|e| PawError::ConfigError(format!("rename config: {e}")))?;

    Ok(())
}

/// Returns a default `config.toml` string with sensible defaults and
/// commented-out v0.2.0 fields for discoverability.
#[allow(clippy::too_many_lines)] // single big string literal of example config
pub fn generate_default_config() -> String {
    r#"# git-paw configuration
# See https://github.com/bearicorn/git-paw for documentation.

# Schema version of this file's layout. git-paw reads older versions and
# refuses newer ones; leave it as written.
version = 2

# Pre-select a CLI in the interactive picker (user can still change).
# Omit to show the full picker with no default.
# default_cli = ""

# Pre-select a worker profile ([profiles.<name>] below) in the interactive
# picker, ahead of default_cli; also the fallback when no picker is shown.
# default_profile = "routine"

# Enable tmux mouse mode for sessions (default: true).
# mouse = true

# Bypass the CLI picker entirely for --from-specs mode.
# Omit to prompt or use per-spec paw_cli fields.
# default_spec_cli = ""

# Prefix for spec-derived branch names (default: "spec/" ).
# branch_prefix = "spec/"

# Documentation site the bundled docs-fetch helper consults on demand.
# Defaults to git-paw's published docs; set this to point a fork or mirror
# at its own site.
# docs_base_url = "https://bearicorn.github.io/git-paw"

# Where agent worktrees are created relative to the repository.
#   "child"   — inside the repo at .git-paw/worktrees/<branch-slug> (contained
#               layout; enables a project-scoped permission grant). New repos
#               default to this. Requires .git-paw/worktrees/ in .gitignore
#               (git paw init seeds it).
#   "sibling" — beside the repo at ../<project>-<branch-slug> (v0.7.0 layout).
# Omit the field to default to "sibling".
worktree_placement = "child"

# Per-worktree runtime isolation. Every table is opt-in: omit them and worktree
# creation copies nothing, generates no .env.local, and runs no command.
#
# [worktree.env] copy — files copied verbatim from the repo root into each new
# worktree, after it is created and before the agent CLI starts. The copy is
# independent (never a symlink), so one agent's edits never reach the source or
# a sibling worktree. A declared file that does not exist is skipped with a
# warning.
# [worktree.env]
# copy = [".env", ".env.development"]
#
# [worktree.ports] — each worktree gets its own port block starting at
# base + slot * stride; the Nth listed var receives base + slot * stride + N.
# The assignments are written into a git-paw-managed block in the worktree's
# .env.local, so a copied .env is never modified. Keep stride >= the number of
# vars or adjacent worktrees' blocks would overlap. Ports are deterministic,
# not probed: git-paw does not scan for free ports, so change base/stride if a
# block clashes with something else on the host.
# [worktree.ports]
# base   = 3000
# stride = 10
# vars   = ["PORT", "VITE_PORT"]
#
# [worktree.hooks] — your own commands, run per worktree, for the isolation
# git-paw cannot do generically (a database branch, a container, a tenant).
# Each runs through /bin/sh with the worktree as its working directory, with
# {worktree_id} (the branch-derived slug) and {worktree_path} (absolute)
# substituted. on_create runs after the copies and ports above and before the
# agent CLI starts; every KEY=value line it prints on stdout is merged into the
# same managed block of .env.local, so a script that provisions a database can
# hand back its DATABASE_URL. Other output is ignored. on_remove runs at
# `git paw remove` / `git paw purge` before the worktree is deleted.
# A non-zero on_create fails that worktree; a non-zero on_remove only warns and
# the removal continues, so write teardown to be idempotent.
# These run arbitrary commands with your privileges — same trust model as
# [clis.*].command.
# [worktree.hooks]
# on_create = "scripts/paw-db-branch.sh {worktree_id}"
# on_remove = "scripts/paw-db-drop.sh {worktree_id}"
#
# [worktree.shared_deps] links — repo-local download caches shared by every
# worktree. Each entry is a gitignored directory, relative to the repo root;
# each new worktree gets a symlink to the same directory in the main checkout
# (created empty if missing), made before on_create runs and removed before the
# worktree is deleted. Only the listed entries are shared. Most toolchains
# keep their download cache outside the repo, where every worktree already
# shares it, so you only need this for a cache your project keeps in the repo.
# Build and install output (target, node_modules, .venv, venv) is always
# refused, as is anything tracked, not ignored, or already in the worktree.
# [worktree.shared_deps]
# links = [".yarn/cache"]          # Yarn offline cache
# or: links = [".pip-wheels"]      # pip wheelhouse
# or: links = [".cache/downloads"] # any tool you point at an in-repo cache

# Dashboard pane: a usage-and-events view at pane 0. Needs the broker;
# `git paw start --dashboard` turns it on for one launch.
# [dashboard]
# enabled = true
#
# Broker log panel — a scrolling, type-filterable view of recent broker
# messages. An absent table loads these defaults.
# [dashboard.broker_log]
# max_messages = 500
# default_visible = true
# height_lines = 20

# Pane affordances for git-paw-managed (paw-*) sessions: heavy pane borders,
# a per-pane label strip, and dim-inactive / cyan-bold-active borders.
# Set false to inherit your own tmux styling (default: true).
# [layout]
# border_affordances = true
#
# Agent grid: the most coding agents one session may hold (default 25;
# `git paw start --max-agents <N>` overrides it for one launch), and the most
# agent panes per row (default 5). Each pane gets about
# window width / agents_per_row columns. Both must be at least 1.
# max_agents = 25
# agents_per_row = 5

# How `git paw finish` integrates a branch the target cannot fast-forward to:
# "ff-only" refuses it (default), "merge-commit" creates a merge commit.
# --ff-only / --merge-commit override this for one invocation.
# [finish]
# strategy = "ff-only"

# Spec scanning configuration.
# [specs]
# dir = "specs"
#
# OpenSpec format (directory-based, default):
# type = "openspec"
#
# Markdown format (frontmatter-based):
# type = "markdown"
# Each .md file uses YAML frontmatter fields:
#   paw_status  — "pending" | "done" | "in-progress" (required)
#   paw_branch  — branch name suffix (optional, falls back to filename)
#   paw_cli     — CLI override for this spec (optional)
#
# Spec Kit only: how many features `--from-all-specs` launches at once.
# "feature" (default) takes the first feature with an open task and names the
# rest as held; "all-features" takes the current phase of every feature.
# wave = "feature"

# Session logging configuration. Each run is recorded under
# .git-paw/logs/<session>-<started>/ (owner-only; may contain secrets).
# [logging]
# enabled = false
# Set false to keep the manifest and broker events but skip terminal output.
# capture_terminal = true
# Keep only the newest N session records; unset keeps them all.
# retain_sessions = 10

# HTTP broker for agent coordination.
# [broker]
# enabled = true
# Unset, each repository gets its own port in 9120-9919, derived from its
# path; set it to pin one.
# port = 9200
# bind = "127.0.0.1"
#
# Minutes without wave progress — a branch tip moving or a wave phase
# advancing — after which `/status`, `git paw status` and the dashboard
# report the wave as stalled. 0 disables the flag and still reports the
# idle time (default: 30).
# wave_stall_minutes = 30
#
# Filesystem watcher. After a `committed` event, a file write within this
# TTL re-publishes `working` so the dashboard reflects continued activity.
# 0 disables; non-zero values below 5 clamp to 5 (default: 60).
# [broker.watcher]
# republish_working_ttl_seconds = 60

# Coordinated mode — the broker, agent boot prompts and the dashboard, with
# your own agent session as the orchestrator. `default_mode` is the start mode
# when neither --coordinated nor --bare is given; omit it to be asked.
# default_mode = "coordinated"  # or "bare"
#
# How git-paw invokes and nudges the orchestrator.
# [orchestrator]
# cli = "claude"
# approval = "manual"  # level of the drive loop's headless orchestrator invocations (default: [workers] approval); changes no pane command
# verify_on_commit_nudge = true  # broker nudges the orchestrator to verify each commit promptly (default true)
# auto_revert = false            # revert an opsx role-gating violation without asking (default false)
#
# Gate command templates feed the orchestrator skill's five gates: gate 1
# Testing (fmt_check / lint / build / test), gate 3 Spec audit
# (spec_validate), gate 4 Doc audit (doc_build), gate 5 Security audit
# (security_audit). When a key is omitted, the matching placeholder
# renders as `(not configured)` in the orchestrator skill and the agent
# skips that tooling step (the gate's manual review still applies).
# `{{CHANGE_ID}}` inside spec_validate_command is substituted by the
# orchestrator at verification time with the change name.
# [orchestrator.gates]
# test_command = "just check"                                  # or: "cargo test", "npm test", "pytest"
# lint_command = "cargo clippy -- -D warnings"                 # or: "npm run lint", "ruff check .", "golangci-lint run"
# build_command = "cargo build"                                # or: "npm run build", "mvn package", "go build ./..."
# fmt_check_command = "cargo fmt --check"                      # or: "prettier --check .", "gofmt -l ."
# doc_build_command = "mdbook build docs/"                     # or: "sphinx-build", "mkdocs build"
# doc_tool_command = "cargo doc --no-deps"                     # or: "sphinx-build -W docs docs/_build", "javadoc", "npx typedoc"
# spec_validate_command = "openspec validate {{CHANGE_ID}} --strict"  # OpenSpec only
# security_audit_command = "cargo audit"                       # or: "npm audit", "bandit -r ."
#
# Headless orchestrator hand-off. The --unattended drive loop hands each
# judgment call it cannot make (an ambiguous question, a merge decision, a
# correction-exhausted branch) to a one-shot, non-interactive run of the
# orchestrator CLI ([orchestrator] cli, else default_cli), at its `approval`
# level. Permission prompts are never handed off. One run at a time; a run
# still going after timeout_seconds is killed. Set enabled = false while you
# drive the session by hand.
# [orchestrator.escalation]
# enabled = true
# timeout_seconds = 1800

# Policy applied to worker panes and branches.
# [workers]
# approval = "auto"            # one of: "manual", "accept-edits", "auto" (default), "full-auto"
#                              # Claude: "accept-edits" launches --permission-mode acceptEdits
#                              # (edits without a prompt); "auto" launches --permission-mode auto
#                              # (Claude decides each action itself; wider, and not a sandbox)
# strict_branch_guard = true   # the pre-commit hook refuses commits to another branch (default true)
# resume_nudge = true          # after a recovery or a host sleep, tell resumed and idle workers to carry on (default true)
# resume_message = "..."       # the text a resumed worker receives (default: a bundled message)
#
# Routing through the orchestrator (the /tell and /agents commands). The user
# types them in the orchestrator's own agent session and the orchestrator
# routes the prompt to the named agent. `mode` selects the default delivery channel:
#   "feedback"  (default) — queue an agent.feedback; the agent picks it up on
#                           its next inbox poll. Safe for mixed-mode sessions.
#   "send-keys"           — inject the prompt directly into the target pane;
#                           used only when the target is in accept-edits mode,
#                           otherwise /tell falls back to feedback.
# `inventory_max_age_seconds` is how stale the cached /agents inventory may be
# before /tell or /agents re-polls the broker (default 60).
# [workers.tell]
# mode = "feedback"
# inventory_max_age_seconds = 60

# git-paw's own coordination machinery.
# [drive]
# manual_approvals_log = true   # record manual approvals for `git paw approvals` (default true)
# branch_refresh = false        # rebase idle, clean worker branches after a merge (default false)
# wake_gap_seconds = 120        # --unattended: a wall-clock jump beyond this many seconds is a host sleep (0 turns it off)
# committed_idle_seconds = 300  # --unattended: nudge a worker committed, clean and idle this long to publish done (0 turns it off)
#
# Stuck/bloat detection thresholds, read by .git-paw/skills/orchestrator/scripts/sweep.sh. Each is
# optional; omit to use the documented default shown.
# no_progress_window_seconds = 1500              # flag no-progress after ~25 min with no checkbox/commit movement
# context_bloat_threshold_k = 250                # flag context-bloat when the CLI hints at clearing >= this many k tokens
# blocked_on_orchestrator_window_seconds = 900   # flag an orchestrator-targeted block unanswered past ~15 min
#
# Budget caps for the --unattended drive loop, over the usage of the sessions
# git-paw launched (never your own session). On a breach the loop escalates
# once and stops the work it starts itself (correction, hand-offs, branch refreshes); it
# never stops a worker. The cost cap needs an agent CLI that reports cost.
# Omit for no cap. Cache reads dominate real usage: one worker's task can read
# tens of millions of cached tokens.
# budget_max_tokens = 300000000  # input + output + cache-read + cache-write tokens
# budget_max_cost = 25.0         # in the currency the agent CLI reports
# budget_on_exhausted = "escalate"  # or "abandon": end the run on a breach
#
# Correction loop. When a gate fails, the --unattended drive loop re-engages
# that worker's pane with the gate's feedback instead of parking it in an
# inbox the blocked worker is not polling. Recommended for unattended runs —
# but `auto_loopback` defaults to FALSE so an existing setup keeps its
# behaviour after an upgrade; set it true to opt in. Cycles are bounded by
# max_cycles, after which on_exhausted applies ("escalate" flags the branch as
# unrecoverable, "abandon" marks it failed); escalate_after_cycles emits one
# early heads-up before the budget is spent (no early flag when it is >=
# max_cycles).
# [drive.correction]
# auto_loopback = true
# max_cycles = 5
# on_exhausted = "escalate"  # one of: "escalate", "abandon"
# escalate_after_cycles = 3
#
# Conflict detector tuning. Active only in coordinated mode.
# [drive.conflict]
# window_seconds = 120          # escalate unresolved in-flight conflicts after this many seconds
# warn_on_intent_overlap = true # emit feedback when two agent.intent declarations overlap
# escalate_on_violation = true  # also publish agent.question to the orchestrator on ownership violations
#
# Learnings subsystem. Set broker_publish = "force_off" to keep file-only
# output even when the broker is running ("auto" follows [broker] enabled).
# [drive.learnings]
# enabled = false
# flush_interval_seconds = 60
# broker_publish = "auto"

# opsx (OpenSpec) role gating. When the session's spec engine is OpenSpec,
# git-paw's post-commit guard detects archive activity (`/opsx:archive` /
# `openspec archive`) by a worker and reacts per this mode:
#   "warn"  (default) — feedback to the offending agent + a permission_pattern
#                       learning the user sees in learnings.
#   "block"           — warn behaviour PLUS a feedback to the orchestrator
#                       requesting it revert the offending commit.
#   "off"             — guard disabled entirely.
# The guard is inert under non-OpenSpec engines (speckit, markdown).
# [opsx]
# role_gating = "warn"

# Pointers to your project's existing governance docs so the orchestrator can
# read them as context. All fields optional — list only the docs you have.
# [governance]
# adr = "docs/adr"                                  # directory of ADR files
# test_strategy = "docs/test-strategy.md"           # single Markdown file
# security = "docs/security-checklist.md"           # single Markdown file
# dod = "docs/definition-of-done.md"                # single Markdown file
# constitution = ".specify/memory/constitution.md"  # single Markdown file
# readme = "README.md"                              # repository README
# docs = "docs/src"                                 # documentation root directory

# MCP server identity for `git paw mcp` (advertised as serverInfo.name in the
# initialize handshake). Set to distinguish multiple repos each running a
# server; defaults to "git-paw".
# [mcp]
# name = "git-paw"
# Let MCP tools write spec files into this repository (root session only;
# honoured from this file alone; restart the MCP server after changing it).
# allow_repo_writes = false

# Custom CLI definitions. The pane launches `command` (an executable on PATH
# or a path, e.g. a wrapper script); a CLI with no entry launches by its name.
# [clis.my-agent]
# command = "/usr/local/bin/my-agent"
# display_name = "My Agent"
#
# Arguments appended to every launch of this CLI, before the approval flags.
# For per-worker models, give each worker profile ([profiles.*]) its own args.
# Put permission flags in approval_args, not here.
# args = "--model sonnet"
#
# The provider family this CLI is a variant of: "claude", "codex", "agy",
# "qwen", "cursor-agent" or "generic". It supplies that CLI's native approval
# flags, session templates and MCP default. Unset, a known CLI name keeps its
# own family and any other name is "generic".
# family = "claude"
#
# Templates for assigning/resuming this CLI's own session id at launch and
# recovery. Each MUST contain {{SESSION_ID}}; omit both to launch unchanged
# (git-paw's built-in table already covers "claude").
# session_id_args = "--session-id {{SESSION_ID}}"
# resume_args = "--resume {{SESSION_ID}}"
#
# Arguments that run one non-interactive turn reading the prompt from stdin,
# for the headless orchestrator hand-off (built in: claude "-p", codex "exec").
# headless_args = "--batch"
#
# Sandbox mode: "wrapper" or "native". Unset means no sandbox.
# sandbox = "wrapper"
# sandbox_args = "--sandbox workspace-write"

# Agent profiles: what an agent is for. A worker profile launches a coding
# agent (pane, branch, worktree) with its CLI plus the profile's own args,
# approval level and optional role skill; select it with --profile, a spec's
# paw_profile, the picker, or default_profile. A delegate profile runs one
# headless agent at the repository root through `git paw delegate <name>`
# (approval "manual" unless set; "full-auto" is refused; timeout_seconds
# defaults to 600) and prints its standard output as the result.
# [profiles.routine]
# kind = "worker"
# description = "Routine implementation"
# cli = "my-agent"
# args = "--model <model>"
# approval = "auto"
# skill = "<role-skill>"
#
# [profiles.explorer]
# kind = "delegate"
# description = "Read-only codebase sweep that returns a map"
# cli = "my-agent"
# args = "--model <model>"
# skill = "explorer"
#
# [profiles.spec-audit]
# kind = "delegate"
# description = "Runs the spec audit gate and returns a compressed verdict"
# cli = "my-agent"
# args = "--model <model>"
# skill = "spec-auditor"
#
# [profiles.doc-audit]
# kind = "delegate"
# description = "Runs the doc audit gate and returns a compressed verdict"
# cli = "my-agent"
# args = "--model <model>"
# skill = "doc-auditor"
#
# [profiles.security-audit]
# kind = "delegate"
# description = "Runs the security audit gate and returns a compressed verdict"
# cli = "my-agent"
# args = "--model <model>"
# skill = "security-auditor"

# Named presets for quick launches.
# [presets.my-preset]
# branches = ["feat/api", "fix/db"]
# cli = ""
"#
    .to_string()
}
