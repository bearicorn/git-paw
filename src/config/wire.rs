//! The `config.toml` file format: serde types separate from the in-memory
//! model.
//!
//! Every struct here mirrors one section type of [`PawConfig`] field for
//! field, carrying the serde attributes that define the TOML layout (key
//! names, defaults, omission rules, the `[specs]` `type` key). The model types
//! carry no serde derives, so an internal rename never changes the file
//! format. Enum and newtype values (`ApprovalLevel`, `BudgetCost`,
//! `ProfileName`, …) are shared: their serde spelling is the value's own
//! contract.
//!
//! The mappers are total. A field added on one side only fails to compile,
//! because every mapper builds its target with a full struct literal.

use std::collections::{BTreeMap, HashMap};
use std::hash::Hash;
use std::path::PathBuf;

use serde::{Deserialize, Deserializer, Serialize};

use super::profiles::{self, ProfileKind, ProfileName};
use super::{
    ApprovalLevel, ApprovalLevelPreset, BrokerPublish, BudgetCost, DefaultMode, FinishStrategy,
    OnExhausted, PawConfig, RoleGatingMode, TellMode, WaveMode, WorktreePlacement, migrate,
};

/// Model → wire conversion of one field value.
pub(crate) trait ToWire {
    type Wire;
    fn to_wire(&self) -> Self::Wire;
}

/// Wire → model conversion of one field value.
pub(crate) trait ToModel {
    type Model;
    fn to_model(self) -> Self::Model;
}

/// Values whose serde form is their own: shared unchanged by both sides.
macro_rules! shared {
    ($($t:ty),* $(,)?) => {$(
        impl ToWire for $t {
            type Wire = $t;
            fn to_wire(&self) -> $t { self.clone() }
        }
        impl ToModel for $t {
            type Model = $t;
            fn to_model(self) -> $t { self }
        }
    )*};
}

shared!(
    String,
    bool,
    u16,
    u32,
    u64,
    usize,
    std::num::NonZeroU32,
    PathBuf,
    ApprovalLevel,
    ApprovalLevelPreset,
    BrokerPublish,
    DefaultMode,
    BudgetCost,
    FinishStrategy,
    OnExhausted,
    ProfileKind,
    ProfileName,
    RoleGatingMode,
    WaveMode,
    TellMode,
    WorktreePlacement,
);

impl<T: ToWire> ToWire for Option<T> {
    type Wire = Option<T::Wire>;
    fn to_wire(&self) -> Self::Wire {
        self.as_ref().map(ToWire::to_wire)
    }
}

impl<T: ToModel> ToModel for Option<T> {
    type Model = Option<T::Model>;
    fn to_model(self) -> Self::Model {
        self.map(ToModel::to_model)
    }
}

impl<T: ToWire> ToWire for Vec<T> {
    type Wire = Vec<T::Wire>;
    fn to_wire(&self) -> Self::Wire {
        self.iter().map(ToWire::to_wire).collect()
    }
}

impl<T: ToModel> ToModel for Vec<T> {
    type Model = Vec<T::Model>;
    fn to_model(self) -> Self::Model {
        self.into_iter().map(ToModel::to_model).collect()
    }
}

impl<K: Clone + Eq + Hash, T: ToWire> ToWire for HashMap<K, T> {
    type Wire = HashMap<K, T::Wire>;
    fn to_wire(&self) -> Self::Wire {
        self.iter().map(|(k, v)| (k.clone(), v.to_wire())).collect()
    }
}

impl<K: Eq + Hash, T: ToModel> ToModel for HashMap<K, T> {
    type Model = HashMap<K, T::Model>;
    fn to_model(self) -> Self::Model {
        self.into_iter().map(|(k, v)| (k, v.to_model())).collect()
    }
}

impl<K: Clone + Ord, T: ToWire> ToWire for BTreeMap<K, T> {
    type Wire = BTreeMap<K, T::Wire>;
    fn to_wire(&self) -> Self::Wire {
        self.iter().map(|(k, v)| (k.clone(), v.to_wire())).collect()
    }
}

impl<K: Ord, T: ToModel> ToModel for BTreeMap<K, T> {
    type Model = BTreeMap<K, T::Model>;
    fn to_model(self) -> Self::Model {
        self.into_iter().map(|(k, v)| (k, v.to_model())).collect()
    }
}

/// Declares the total mappers between a wire struct and its model struct.
/// `default` also derives the wire `Default` from the model's, so a defaulted
/// section deserializes to exactly the model default.
macro_rules! mirror {
    ($wire:ident <=> $model:path { $($field:ident),* $(,)? }) => {
        impl From<$wire> for $model {
            fn from(w: $wire) -> Self {
                Self { $($field: w.$field.to_model()),* }
            }
        }
        impl From<&$model> for $wire {
            fn from(m: &$model) -> Self {
                Self { $($field: m.$field.to_wire()),* }
            }
        }
        impl ToWire for $model {
            type Wire = $wire;
            fn to_wire(&self) -> $wire { self.into() }
        }
        impl ToModel for $wire {
            type Model = $model;
            fn to_model(self) -> $model { self.into() }
        }
    };
    ($wire:ident <=> $model:path { $($field:ident),* $(,)? } default) => {
        mirror!($wire <=> $model { $($field),* });
        impl Default for $wire {
            fn default() -> Self {
                (&<$model>::default()).into()
            }
        }
    };
}

/// The whole `config.toml` document.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConfigFile {
    /// Schema version of the layout. First, so it is written as the file's
    /// first key. Absent means 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_cli: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_spec_cli: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_mode: Option<DefaultMode>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "profiles::deserialize_default_profile"
    )]
    pub default_profile: Option<ProfileName>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch_prefix: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mouse: Option<bool>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub clis: HashMap<String, CustomCli>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub presets: HashMap<String, Preset>,
    #[serde(
        default,
        skip_serializing_if = "BTreeMap::is_empty",
        deserialize_with = "deserialize_profiles"
    )]
    pub profiles: BTreeMap<ProfileName, ProfileEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub specs: Option<SpecsConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logging: Option<LoggingConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dashboard: Option<DashboardConfig>,
    #[serde(default)]
    pub broker: BrokerConfig,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orchestrator: Option<OrchestratorTable>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workers: Option<WorkersTable>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub drive: Option<DriveTable>,
    #[serde(default)]
    pub governance: GovernanceConfig,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<LayoutConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opsx: Option<OpsxConfig>,
    #[serde(default)]
    pub mcp: McpConfig,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree_placement: Option<WorktreePlacement>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub docs_base_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finish: Option<FinishConfig>,
    // Last, so the serializer emits this table after every scalar key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<WorktreeConfig>,
}

/// Maps the whole document. `version` is not part of the model: the load
/// pipeline has already migrated the document to the current version, and a
/// written file always declares [`migrate::CURRENT_CONFIG_VERSION`].
macro_rules! config_file_mapping {
    ($($field:ident),* $(,)?) => {
        impl From<ConfigFile> for PawConfig {
            fn from(w: ConfigFile) -> Self {
                Self {
                    supervisor: coordination_to_model(w.orchestrator, w.workers, w.drive),
                    $($field: w.$field.to_model()),*
                }
            }
        }
        impl From<&PawConfig> for ConfigFile {
            fn from(m: &PawConfig) -> Self {
                let (orchestrator, workers, drive) =
                    coordination_to_wire(m.supervisor.as_ref());
                Self {
                    version: Some(migrate::CURRENT_CONFIG_VERSION),
                    orchestrator,
                    workers,
                    drive,
                    $($field: m.$field.to_wire()),*
                }
            }
        }
        impl ToWire for PawConfig {
            type Wire = ConfigFile;
            fn to_wire(&self) -> ConfigFile { self.into() }
        }
        impl ToModel for ConfigFile {
            type Model = PawConfig;
            fn to_model(self) -> PawConfig { self.into() }
        }
    };
}

config_file_mapping!(
    default_cli,
    default_spec_cli,
    default_mode,
    default_profile,
    branch_prefix,
    mouse,
    clis,
    presets,
    profiles,
    specs,
    logging,
    dashboard,
    broker,
    governance,
    layout,
    opsx,
    mcp,
    worktree_placement,
    docs_base_url,
    finish,
    worktree,
);

/// `[profiles.<name>]`: validated on deserialize by the model's rules.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct ProfileEntry {
    pub kind: ProfileKind,
    pub description: String,
    pub cli: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub args: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skill: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub approval: Option<ApprovalLevel>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout_seconds: Option<u64>,
}

mirror!(ProfileEntry <=> profiles::ProfileEntry {
    kind, description, cli, args, skill, approval, timeout_seconds,
});

fn deserialize_profiles<'de, D>(
    deserializer: D,
) -> Result<BTreeMap<ProfileName, ProfileEntry>, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(profiles::deserialize_profiles(deserializer)?.to_wire())
}

/// `[clis.<name>]`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CustomCli {
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub submit_delay_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings_path: Option<String>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub approval_args: HashMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_profile: Option<CliPromptProfileOverride>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id_args: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_args: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mcp: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub headless_args: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub family: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandbox_args: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub inherit_operator_config: bool,
}

mirror!(CustomCli <=> super::CustomCli {
    command, display_name, submit_delay_ms, settings_path, approval_args, prompt_profile,
    session_id_args, resume_args, mcp, headless_args, family, args, sandbox, sandbox_args,
    inherit_operator_config,
} default);

/// `[clis.<name>.prompt_profile]`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CliPromptProfileOverride {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub readiness_markers: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_markers: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_prompt_markers: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mid_response_markers: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt_boilerplate_markers: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command_header_markers: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_prompt_pattern: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub option_line_pattern: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub broad_grant_marker: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_sigils: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode_accept_edits_markers: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode_interactive_markers: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream_error_markers: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_bloat_pattern: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paste_buffer_pattern: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cli_unavailable_markers: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub menu_cursor_glyphs: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub menu_footer_markers: Option<Vec<String>>,
}

mirror!(CliPromptProfileOverride <=> super::CliPromptProfileOverride {
    readiness_markers, approval_markers, live_prompt_markers, mid_response_markers,
    prompt_boilerplate_markers, command_header_markers, file_prompt_pattern,
    option_line_pattern, broad_grant_marker, input_sigils, mode_accept_edits_markers,
    mode_interactive_markers, stream_error_markers, context_bloat_pattern,
    paste_buffer_pattern, cli_unavailable_markers, menu_cursor_glyphs, menu_footer_markers,
} default);

/// `[presets.<name>]`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Preset {
    pub branches: Vec<String>,
    pub cli: String,
}

mirror!(Preset <=> super::Preset { branches, cli });

/// `[specs]`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SpecsConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none", rename = "type")]
    pub spec_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wave: Option<WaveMode>,
}

mirror!(SpecsConfig <=> super::SpecsConfig { dir, spec_type, wave } default);

/// `[logging]`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LoggingConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capture_terminal: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retain_sessions: Option<std::num::NonZeroU32>,
}

mirror!(LoggingConfig <=> super::LoggingConfig { enabled, capture_terminal, retain_sessions } default);

/// `[dashboard]`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DashboardConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub show_message_log: bool,
    #[serde(default)]
    pub broker_log: BrokerLogConfig,
}

mirror!(DashboardConfig <=> super::DashboardConfig { enabled, show_message_log, broker_log } default);

/// `[dashboard.broker_log]`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BrokerLogConfig {
    #[serde(default = "BrokerLogConfig::default_max_messages")]
    pub max_messages: usize,
    #[serde(default = "BrokerLogConfig::default_visible")]
    pub default_visible: bool,
    #[serde(default = "BrokerLogConfig::default_height_lines")]
    pub height_lines: u16,
}

impl BrokerLogConfig {
    fn default_max_messages() -> usize {
        Self::default().max_messages
    }
    fn default_visible() -> bool {
        Self::default().default_visible
    }
    fn default_height_lines() -> u16 {
        Self::default().height_lines
    }
}

mirror!(BrokerLogConfig <=> super::BrokerLogConfig {
    max_messages, default_visible, height_lines,
} default);

/// `[broker]`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BrokerConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    #[serde(default = "BrokerConfig::default_bind")]
    pub bind: String,
    #[serde(default)]
    pub watcher: WatcherConfig,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wave_stall_minutes: Option<u64>,
}

impl BrokerConfig {
    fn default_bind() -> String {
        Self::default().bind
    }
}

mirror!(BrokerConfig <=> super::BrokerConfig {
    enabled, port, bind, watcher, wave_stall_minutes,
} default);

/// `[broker.watcher]`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WatcherConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub republish_working_ttl_seconds: Option<u64>,
}

mirror!(WatcherConfig <=> super::WatcherConfig { republish_working_ttl_seconds } default);

/// `[orchestrator]`: how git-paw invokes and nudges the orchestrator.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct OrchestratorTable {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cli: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<ApprovalLevel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verify_on_commit_nudge: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_revert: Option<bool>,
    #[serde(default, skip_serializing_if = "is_default")]
    pub gates: GatesTable,
    #[serde(default, skip_serializing_if = "EscalationConfig::is_default")]
    pub escalation: EscalationConfig,
}

/// `[orchestrator.gates]`: the verification gate commands.
#[allow(clippy::struct_field_names)] // the keys are the file format
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct GatesTable {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lint_command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doc_build_command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doc_tool_command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spec_validate_command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fmt_check_command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub security_audit_command: Option<String>,
}

/// `[workers]`: policy applied to worker panes and branches.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkersTable {
    /// `None` when the file sets none, so a rewrite leaves it unset and a
    /// merge never lets it override a set value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<ApprovalLevel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strict_branch_guard: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_nudge: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_message: Option<String>,
    #[serde(default, skip_serializing_if = "TellConfig::is_default")]
    pub tell: TellConfig,
}

/// `[drive]`: git-paw's own coordination machinery.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct DriveTable {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manual_approvals_log: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch_refresh: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_progress_window_seconds: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_bloat_threshold_k: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocked_on_orchestrator_window_seconds: Option<u64>,
    #[serde(
        default,
        deserialize_with = "deserialize_budget_tokens",
        skip_serializing_if = "Option::is_none"
    )]
    pub budget_max_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_max_cost: Option<BudgetCost>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_on_exhausted: Option<OnExhausted>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake_gap_seconds: Option<u64>,
    #[serde(
        default,
        deserialize_with = "deserialize_committed_idle_seconds",
        skip_serializing_if = "Option::is_none"
    )]
    pub committed_idle_seconds: Option<u64>,
    #[serde(default, skip_serializing_if = "is_default")]
    pub correction: CorrectionConfig,
    #[serde(default, skip_serializing_if = "is_default")]
    pub conflict: ConflictConfig,
    #[serde(default, skip_serializing_if = "is_default")]
    pub learnings: DriveLearnings,
}

/// `[drive.learnings]`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DriveLearnings {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "LearningsConfig::default_flush_interval_seconds")]
    pub flush_interval_seconds: u64,
    #[serde(default)]
    pub broker_publish: BrokerPublish,
}

impl Default for DriveLearnings {
    fn default() -> Self {
        let tuning = LearningsConfig::default();
        Self {
            enabled: false,
            flush_interval_seconds: tuning.flush_interval_seconds,
            broker_publish: tuning.broker_publish,
        }
    }
}

fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

/// The model's coordination group, built from the three version-2 tables.
/// `None` when the file sets none of them, so the merge can treat them as
/// one unit.
fn coordination_to_model(
    orchestrator: Option<OrchestratorTable>,
    workers: Option<WorkersTable>,
    drive: Option<DriveTable>,
) -> Option<super::SupervisorConfig> {
    if orchestrator.is_none() && workers.is_none() && drive.is_none() {
        return None;
    }
    let o = orchestrator.unwrap_or_default();
    let w = workers.unwrap_or_default();
    let d = drive.unwrap_or_default();
    Some(super::SupervisorConfig {
        cli: o.cli,
        approval: o.approval,
        verify_on_commit_nudge: o.verify_on_commit_nudge,
        auto_revert: o.auto_revert,
        escalation: o.escalation.to_model(),
        test_command: o.gates.test_command,
        lint_command: o.gates.lint_command,
        build_command: o.gates.build_command,
        doc_build_command: o.gates.doc_build_command,
        doc_tool_command: o.gates.doc_tool_command,
        spec_validate_command: o.gates.spec_validate_command,
        fmt_check_command: o.gates.fmt_check_command,
        security_audit_command: o.gates.security_audit_command,
        agent_approval: w.approval,
        strict_branch_guard: w.strict_branch_guard,
        resume_nudge: w.resume_nudge,
        resume_message: w.resume_message,
        tell: w.tell.to_model(),
        manual_approvals_log: d.manual_approvals_log,
        branch_refresh: d.branch_refresh,
        no_progress_window_seconds: d.no_progress_window_seconds,
        context_bloat_threshold_k: d.context_bloat_threshold_k,
        blocked_on_supervisor_window_seconds: d.blocked_on_orchestrator_window_seconds,
        budget_max_tokens: d.budget_max_tokens,
        budget_max_cost: d.budget_max_cost,
        budget_on_exhausted: d.budget_on_exhausted,
        wake_gap_seconds: d.wake_gap_seconds,
        committed_idle_seconds: d.committed_idle_seconds,
        correction: d.correction.to_model(),
        conflict: d.conflict.to_model(),
        learnings: d.learnings.enabled,
        learnings_config: super::LearningsConfig {
            flush_interval_seconds: d.learnings.flush_interval_seconds,
            broker_publish: d.learnings.broker_publish,
        },
    })
}

/// The three version-2 tables for the model's coordination group. A present
/// group always writes `[orchestrator]`, so it reloads as present.
#[allow(clippy::type_complexity)]
fn coordination_to_wire(
    group: Option<&super::SupervisorConfig>,
) -> (
    Option<OrchestratorTable>,
    Option<WorkersTable>,
    Option<DriveTable>,
) {
    let Some(m) = group else {
        return (None, None, None);
    };
    let orchestrator = OrchestratorTable {
        cli: m.cli.clone(),
        approval: m.approval,
        verify_on_commit_nudge: m.verify_on_commit_nudge,
        auto_revert: m.auto_revert,
        gates: GatesTable {
            test_command: m.test_command.clone(),
            lint_command: m.lint_command.clone(),
            build_command: m.build_command.clone(),
            doc_build_command: m.doc_build_command.clone(),
            doc_tool_command: m.doc_tool_command.clone(),
            spec_validate_command: m.spec_validate_command.clone(),
            fmt_check_command: m.fmt_check_command.clone(),
            security_audit_command: m.security_audit_command.clone(),
        },
        escalation: m.escalation.to_wire(),
    };
    let workers = WorkersTable {
        approval: m.agent_approval,
        strict_branch_guard: m.strict_branch_guard,
        resume_nudge: m.resume_nudge,
        resume_message: m.resume_message.clone(),
        tell: m.tell.to_wire(),
    };
    let drive = DriveTable {
        manual_approvals_log: m.manual_approvals_log,
        branch_refresh: m.branch_refresh,
        no_progress_window_seconds: m.no_progress_window_seconds,
        context_bloat_threshold_k: m.context_bloat_threshold_k,
        blocked_on_orchestrator_window_seconds: m.blocked_on_supervisor_window_seconds,
        budget_max_tokens: m.budget_max_tokens,
        budget_max_cost: m.budget_max_cost,
        budget_on_exhausted: m.budget_on_exhausted,
        wake_gap_seconds: m.wake_gap_seconds,
        committed_idle_seconds: m.committed_idle_seconds,
        correction: m.correction.to_wire(),
        conflict: m.conflict.to_wire(),
        learnings: DriveLearnings {
            enabled: m.learnings,
            flush_interval_seconds: m.learnings_config.flush_interval_seconds,
            broker_publish: m.learnings_config.broker_publish,
        },
    };
    (
        Some(orchestrator),
        (!is_default(&workers)).then_some(workers),
        (!is_default(&drive)).then_some(drive),
    )
}

/// `deserialize_with` shim for `[drive] budget_max_tokens`: rejects `0`,
/// naming the field.
fn deserialize_budget_tokens<'de, D>(deserializer: D) -> Result<Option<u64>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = i64::deserialize(deserializer)?;
    u64::try_from(value)
        .ok()
        .filter(|v| *v > 0)
        .map(Some)
        .ok_or_else(|| {
            serde::de::Error::custom(format!(
                "[drive] budget_max_tokens must be a positive integer, got {value}"
            ))
        })
}

/// `[drive] committed_idle_seconds`: a non-negative integer, so a negative
/// value fails the load with an error naming the key.
fn deserialize_committed_idle_seconds<'de, D>(deserializer: D) -> Result<Option<u64>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = i64::deserialize(deserializer)?;
    u64::try_from(value).map(Some).map_err(|_| {
        serde::de::Error::custom(format!(
            "[drive] committed_idle_seconds must be a non-negative integer, got {value}"
        ))
    })
}

/// `[orchestrator.escalation]`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct EscalationConfig {
    pub enabled: bool,
    #[serde(deserialize_with = "deserialize_timeout_seconds")]
    pub timeout_seconds: u64,
}

impl EscalationConfig {
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

mirror!(EscalationConfig <=> super::EscalationConfig { enabled, timeout_seconds } default);

/// `deserialize_with` shim for `[orchestrator.escalation] timeout_seconds`:
/// rejects `0`, which would kill every invocation before it could act.
fn deserialize_timeout_seconds<'de, D>(deserializer: D) -> Result<u64, D::Error>
where
    D: Deserializer<'de>,
{
    let value = u64::deserialize(deserializer)?;
    if value == 0 {
        return Err(serde::de::Error::custom(
            "[orchestrator.escalation] timeout_seconds must be a positive integer (1 or greater), \
             got 0; to turn the headless hand-off off set enabled = false",
        ));
    }
    Ok(value)
}

/// `[drive.correction]`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct CorrectionConfig {
    pub auto_loopback: bool,
    #[serde(deserialize_with = "deserialize_max_cycles")]
    pub max_cycles: u32,
    pub on_exhausted: OnExhausted,
    #[serde(deserialize_with = "deserialize_escalate_after_cycles")]
    pub escalate_after_cycles: u32,
    #[serde(deserialize_with = "deserialize_gate_tags")]
    pub gate_tags: Vec<String>,
}

mirror!(CorrectionConfig <=> super::CorrectionConfig {
    auto_loopback, max_cycles, on_exhausted, escalate_after_cycles, gate_tags,
} default);

/// Rejects a zero cycle count with an actionable message naming the field and
/// the fix.
fn positive_cycles<'de, D>(deserializer: D, field: &str, remedy: &str) -> Result<u32, D::Error>
where
    D: Deserializer<'de>,
{
    let value = u32::deserialize(deserializer)?;
    if value == 0 {
        return Err(serde::de::Error::custom(format!(
            "[drive.correction] {field} must be a positive integer (1 or greater), got 0; \
             {remedy}"
        )));
    }
    Ok(value)
}

fn deserialize_max_cycles<'de, D>(deserializer: D) -> Result<u32, D::Error>
where
    D: Deserializer<'de>,
{
    positive_cycles(
        deserializer,
        "max_cycles",
        "to turn the correction loop off set auto_loopback = false",
    )
}

fn deserialize_escalate_after_cycles<'de, D>(deserializer: D) -> Result<u32, D::Error>
where
    D: Deserializer<'de>,
{
    positive_cycles(
        deserializer,
        "escalate_after_cycles",
        "to suppress the early heads-up set it to max_cycles or higher",
    )
}

/// Rejects an empty `gate_tags` list: it would silently disable the
/// correction loop even with `auto_loopback = true`.
fn deserialize_gate_tags<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: Deserializer<'de>,
{
    let tags = Vec::<String>::deserialize(deserializer)?;
    if tags.is_empty() {
        return Err(serde::de::Error::custom(
            "[drive.correction] gate_tags must not be empty; it would silently disable the \
             correction loop even with auto_loopback = true; to turn the loop off set \
             auto_loopback = false instead",
        ));
    }
    Ok(tags)
}

/// `[workers.tell]`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TellConfig {
    #[serde(default)]
    pub mode: TellMode,
    #[serde(default = "TellConfig::default_inventory_max_age_seconds")]
    pub inventory_max_age_seconds: u64,
}

impl TellConfig {
    fn default_inventory_max_age_seconds() -> u64 {
        Self::default().inventory_max_age_seconds
    }
    fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

mirror!(TellConfig <=> super::TellConfig { mode, inventory_max_age_seconds } default);

/// Version-1 `[supervisor.common_dev_allowlist]` (deprecated 0.17.0, no
/// effect): parsed only to type-check a version-1 file before the migration
/// drops it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CommonDevAllowlistConfig {
    #[serde(default = "CommonDevAllowlistConfig::default_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub stacks: Vec<String>,
    #[serde(default)]
    pub extra: Vec<String>,
}

impl CommonDevAllowlistConfig {
    fn default_enabled() -> bool {
        true
    }
}

/// The aggregator tuning half of `[drive.learnings]`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LearningsConfig {
    #[serde(default = "LearningsConfig::default_flush_interval_seconds")]
    pub flush_interval_seconds: u64,
    #[serde(default)]
    pub broker_publish: BrokerPublish,
}

impl LearningsConfig {
    fn default_flush_interval_seconds() -> u64 {
        Self::default().flush_interval_seconds
    }
}

mirror!(LearningsConfig <=> super::LearningsConfig {
    flush_interval_seconds, broker_publish,
} default);

/// `[drive.conflict]`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConflictConfig {
    #[serde(default = "ConflictConfig::default_window_seconds")]
    pub window_seconds: u64,
    #[serde(default = "ConflictConfig::default_true")]
    pub warn_on_intent_overlap: bool,
    #[serde(default = "ConflictConfig::default_true")]
    pub escalate_on_violation: bool,
}

impl ConflictConfig {
    fn default_window_seconds() -> u64 {
        Self::default().window_seconds
    }
    fn default_true() -> bool {
        true
    }
}

mirror!(ConflictConfig <=> super::ConflictConfig {
    window_seconds, warn_on_intent_overlap, escalate_on_violation,
} default);

/// Version-1 `[supervisor.auto_approve]` (deprecated 0.17.0, no effect):
/// parsed only to type-check a version-1 file before the migration drops it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AutoApproveConfig {
    #[serde(default = "AutoApproveConfig::default_enabled")]
    pub enabled: bool,
    #[serde(default)]
    pub safe_commands: Vec<String>,
    #[serde(default = "AutoApproveConfig::default_stall_threshold_seconds")]
    pub stall_threshold_seconds: u64,
    #[serde(default)]
    pub approval_level: ApprovalLevelPreset,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approve_worktree_writes: Option<bool>,
}

impl AutoApproveConfig {
    fn default_enabled() -> bool {
        true
    }
    fn default_stall_threshold_seconds() -> u64 {
        30
    }
}

/// `[governance]`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GovernanceConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub adr: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_strategy: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub security: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dod: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub constitution: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub readme: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub docs: Option<PathBuf>,
}

mirror!(GovernanceConfig <=> super::GovernanceConfig {
    adr, test_strategy, security, dod, constitution, readme, docs,
} default);

/// `[layout]`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LayoutConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub border_affordances: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_agents: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agents_per_row: Option<usize>,
}

mirror!(LayoutConfig <=> super::LayoutConfig {
    border_affordances, max_agents, agents_per_row,
} default);

/// `[finish]`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FinishConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strategy: Option<FinishStrategy>,
}

mirror!(FinishConfig <=> super::FinishConfig { strategy } default);

/// `[opsx]`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OpsxConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role_gating: Option<RoleGatingMode>,
}

mirror!(OpsxConfig <=> super::OpsxConfig { role_gating } default);

/// `[mcp]`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct McpConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub allow_repo_writes: bool,
}

mirror!(McpConfig <=> super::McpConfig { name, allow_repo_writes } default);

/// `[worktree]`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorktreeConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<WorktreeEnvConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ports: Option<WorktreePortsConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hooks: Option<WorktreeHooksConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_deps: Option<WorktreeSharedDepsConfig>,
}

mirror!(WorktreeConfig <=> super::WorktreeConfig { env, ports, hooks, shared_deps } default);

/// `[worktree.env]`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorktreeEnvConfig {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub copy: Vec<String>,
}

mirror!(WorktreeEnvConfig <=> super::WorktreeEnvConfig { copy } default);

/// `[worktree.ports]`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorktreePortsConfig {
    #[serde(default)]
    pub base: u16,
    #[serde(default)]
    pub stride: u16,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub vars: Vec<String>,
}

mirror!(WorktreePortsConfig <=> super::WorktreePortsConfig { base, stride, vars } default);

/// `[worktree.hooks]`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorktreeHooksConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_create: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_remove: Option<String>,
}

mirror!(WorktreeHooksConfig <=> super::WorktreeHooksConfig { on_create, on_remove } default);

/// `[worktree.shared_deps]`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorktreeSharedDepsConfig {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<String>,
}

mirror!(WorktreeSharedDepsConfig <=> super::WorktreeSharedDepsConfig { links } default);

/// Test helpers: serialize or parse a model value through its wire form, the
/// way `toml::to_string` / `toml::from_str` worked on the model before the
/// split.
#[cfg(test)]
pub(crate) mod test_support {
    use serde::Serialize;
    use serde::de::DeserializeOwned;

    use super::{ToModel, ToWire};

    pub(crate) fn from_toml<M: ToWire>(text: &str) -> Result<M, toml::de::Error>
    where
        M::Wire: DeserializeOwned + ToModel<Model = M>,
    {
        toml::from_str::<M::Wire>(text).map(ToModel::to_model)
    }

    /// Parses config text through the whole load pipeline, migration
    /// included, as loading a file does.
    pub(crate) fn parse_config(
        text: &str,
    ) -> Result<crate::config::PawConfig, crate::error::PawError> {
        text.parse()
    }

    pub(crate) fn to_toml<M: ToWire>(model: &M) -> Result<String, toml::ser::Error>
    where
        M::Wire: Serialize,
    {
        toml::to_string(&model.to_wire())
    }

    pub(crate) fn to_toml_pretty<M: ToWire>(model: &M) -> Result<String, toml::ser::Error>
    where
        M::Wire: Serialize,
    {
        toml::to_string_pretty(&model.to_wire())
    }

    pub(crate) fn to_value<M: ToWire>(model: &M) -> Result<toml::Value, toml::ser::Error>
    where
        M::Wire: Serialize,
    {
        toml::Value::try_from(model.to_wire())
    }
}
