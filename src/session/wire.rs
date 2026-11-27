//! The global session file format: serde types separate from the in-memory
//! [`Session`] model.
//!
//! [`SessionFile`] and [`WorktreeEntryFile`] mirror [`Session`] and
//! [`WorktreeEntry`] field for field and carry the serde attributes that
//! define the JSON layout. The enum values ([`SessionStatus`],
//! [`SessionMode`], [`PaneLayout`]) are shared: their serde spelling is the
//! value's own contract. The mappers build full struct literals, so a field
//! added on one side only fails to compile.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::{
    OrchestratorInvocation, PaneLayout, Session, SessionMode, SessionStatus, WorktreeEntry,
    format_iso8601, parse_iso8601,
};
use crate::domain::{SessionName, WorktreePath};
use crate::error::PawError;
use crate::surface::GridSettings;

/// The newest session-file schema this binary reads, and the one it writes.
pub const SCHEMA_VERSION: u32 = 1;

fn version_one() -> u32 {
    1
}

/// The global session file as written to disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionFile {
    /// Schema version; first so it sits at the top of the file. A file
    /// without it predates the field and is version 1.
    #[serde(default = "version_one")]
    schema_version: u32,
    session_name: String,
    repo_path: PathBuf,
    project_name: String,
    #[serde(
        serialize_with = "serialize_system_time",
        deserialize_with = "deserialize_system_time"
    )]
    created_at: SystemTime,
    status: SessionStatus,
    worktrees: Vec<WorktreeEntryFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    broker_port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    broker_bind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    broker_log_path: Option<PathBuf>,
    #[serde(default)]
    mode: SessionMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dashboard_pane: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    layout: Option<PaneLayout>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    broker_authority: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    grid: Option<GridSettingsFile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    orchestrator_invocations: Vec<OrchestratorInvocationFile>,
}

/// One headless orchestrator invocation recorded in the session file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrchestratorInvocationFile {
    cli: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cli_session_id: Option<String>,
}

impl From<&OrchestratorInvocation> for OrchestratorInvocationFile {
    fn from(i: &OrchestratorInvocation) -> Self {
        Self {
            cli: i.cli.clone(),
            cli_session_id: i.cli_session_id.clone(),
        }
    }
}

impl From<OrchestratorInvocationFile> for OrchestratorInvocation {
    fn from(f: OrchestratorInvocationFile) -> Self {
        Self {
            cli: f.cli,
            cli_session_id: f.cli_session_id,
        }
    }
}

/// The agent-grid settings recorded in the session file. A missing key reads
/// as its default, so a partial object still loads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct GridSettingsFile {
    #[serde(default = "default_max_agents")]
    max_agents: usize,
    #[serde(default = "default_agents_per_row")]
    agents_per_row: usize,
}

fn default_max_agents() -> usize {
    GridSettings::default().max_agents
}

fn default_agents_per_row() -> usize {
    GridSettings::default().agents_per_row
}

impl From<GridSettings> for GridSettingsFile {
    fn from(g: GridSettings) -> Self {
        Self {
            max_agents: g.max_agents,
            agents_per_row: g.agents_per_row,
        }
    }
}

impl From<GridSettingsFile> for GridSettings {
    /// Clamps each value to at least 1: a hand-edited `0` would otherwise
    /// refuse every `add` or leave rows of no panes.
    fn from(f: GridSettingsFile) -> Self {
        Self {
            max_agents: f.max_agents.max(1),
            agents_per_row: f.agents_per_row.max(1),
        }
    }
}

/// One worktree entry of the session file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeEntryFile {
    branch: String,
    worktree_path: PathBuf,
    cli: String,
    #[serde(default)]
    branch_created: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    base_branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pending_boot_prompt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pending_entry_point: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    runtime_slot: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    profile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cli_session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    conversation_started: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    spec_id: Option<String>,
}

impl From<&Session> for SessionFile {
    fn from(s: &Session) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            session_name: s.session_name.as_str().to_owned(),
            repo_path: s.repo_path.clone(),
            project_name: s.project_name.clone(),
            created_at: s.created_at,
            status: s.status.clone(),
            worktrees: s.worktrees.iter().map(WorktreeEntryFile::from).collect(),
            broker_port: s.broker_port,
            broker_bind: s.broker_bind.clone(),
            broker_log_path: s.broker_log_path.clone(),
            mode: s.mode,
            dashboard_pane: s.dashboard_pane,
            layout: s.layout,
            broker_authority: s.broker_authority.clone(),
            grid: s.grid.map(GridSettingsFile::from),
            orchestrator_invocations: s
                .orchestrator_invocations
                .iter()
                .map(OrchestratorInvocationFile::from)
                .collect(),
        }
    }
}

impl From<SessionFile> for Session {
    fn from(f: SessionFile) -> Self {
        Self {
            session_name: SessionName::from_recorded(f.session_name),
            repo_path: f.repo_path,
            project_name: f.project_name,
            created_at: f.created_at,
            status: f.status,
            worktrees: f.worktrees.into_iter().map(WorktreeEntry::from).collect(),
            broker_port: f.broker_port,
            broker_bind: f.broker_bind,
            broker_log_path: f.broker_log_path,
            mode: f.mode,
            dashboard_pane: f.dashboard_pane,
            layout: f.layout,
            broker_authority: f.broker_authority,
            grid: f.grid.map(GridSettings::from),
            orchestrator_invocations: f
                .orchestrator_invocations
                .into_iter()
                .map(OrchestratorInvocation::from)
                .collect(),
        }
    }
}

impl From<&WorktreeEntry> for WorktreeEntryFile {
    fn from(w: &WorktreeEntry) -> Self {
        Self {
            branch: w.branch.clone(),
            worktree_path: w.worktree_path.as_path().to_path_buf(),
            cli: w.cli.clone(),
            branch_created: w.branch_created,
            base_branch: w.base_branch.clone(),
            pending_boot_prompt: w.pending_boot_prompt.clone(),
            pending_entry_point: w.pending_entry_point.clone(),
            runtime_slot: w.runtime_slot,
            profile: w.profile.clone(),
            cli_session_id: w.cli_session_id.clone(),
            conversation_started: w.conversation_started,
            spec_id: w.spec_id.clone(),
        }
    }
}

impl From<WorktreeEntryFile> for WorktreeEntry {
    fn from(w: WorktreeEntryFile) -> Self {
        Self {
            branch: w.branch,
            worktree_path: WorktreePath::new(w.worktree_path),
            cli: w.cli,
            branch_created: w.branch_created,
            base_branch: w.base_branch,
            pending_boot_prompt: w.pending_boot_prompt,
            pending_entry_point: w.pending_entry_point,
            runtime_slot: w.runtime_slot,
            profile: w.profile,
            cli_session_id: w.cli_session_id,
            conversation_started: w.conversation_started,
            spec_id: w.spec_id,
        }
    }
}

/// Why a session file could not be decoded.
#[derive(Debug)]
pub enum DecodeError {
    /// The file is not a session document this binary can parse.
    Malformed(serde_json::Error),
    /// The file declares a schema newer than [`SCHEMA_VERSION`], or a
    /// `schema_version` that is not a version this binary can read.
    Newer {
        /// The declared `schema_version`, as written in the file.
        found: String,
    },
}

/// Encodes `session` as the pretty-printed session file.
pub fn encode(session: &Session) -> serde_json::Result<String> {
    serde_json::to_string_pretty(&SessionFile::from(session))
}

/// Decodes a session file's contents, refusing a newer schema rather than
/// reading fields whose meaning may have changed.
pub fn decode(contents: &str) -> Result<Session, DecodeError> {
    let value: serde_json::Value =
        serde_json::from_str(contents).map_err(DecodeError::Malformed)?;
    decode_value(value)
}

/// [`decode`] for a document already parsed as JSON.
pub fn decode_value(value: serde_json::Value) -> Result<Session, DecodeError> {
    if let Some(found) = unsupported_version(&value) {
        return Err(DecodeError::Newer { found });
    }
    serde_json::from_value::<SessionFile>(value)
        .map(Session::from)
        .map_err(DecodeError::Malformed)
}

/// The `schema_version` a parsed document declares, when it is a non-negative
/// integer. `None` when the key is absent (version 1) or not an integer.
#[must_use]
pub fn declared_version(value: &serde_json::Value) -> Option<u64> {
    value.get("schema_version")?.as_u64()
}

/// The `schema_version` a parsed document declares, as written, when this
/// binary cannot read it: a version above [`SCHEMA_VERSION`], or a value that
/// is not a `u32` at all (`"2"`, `2.0`, `-1`). An absent key is version 1 and
/// readable, so it yields `None`.
#[must_use]
pub fn unsupported_version(value: &serde_json::Value) -> Option<String> {
    let declared = value.get("schema_version")?;
    match declared.as_u64().and_then(|v| u32::try_from(v).ok()) {
        Some(v) if v <= SCHEMA_VERSION => None,
        _ => Some(declared.to_string()),
    }
}

/// The error for a session file written by a newer git-paw.
#[must_use]
pub fn newer_schema_error(path: &Path, found: &str) -> PawError {
    PawError::SessionError(format!(
        "session file '{}' declares schema_version {found}, but this git-paw supports \
         schema_version {SCHEMA_VERSION}; upgrade git-paw to use this session",
        path.display()
    ))
}

fn serialize_system_time<S: Serializer>(time: &SystemTime, ser: S) -> Result<S::Ok, S::Error> {
    let s = format_iso8601(*time).map_err(serde::ser::Error::custom)?;
    ser.serialize_str(&s)
}

fn deserialize_system_time<'de, D: Deserializer<'de>>(de: D) -> Result<SystemTime, D::Error> {
    let s: String = Deserialize::deserialize(de)?;
    parse_iso8601(&s).map_err(serde::de::Error::custom)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn declared_version_reads_only_an_integer() {
        for (doc, expected) in [
            (serde_json::json!({}), None),
            (serde_json::json!({"schema_version": 1}), Some(1)),
            (serde_json::json!({"schema_version": 7}), Some(7)),
            (serde_json::json!({"schema_version": "2"}), None),
            (serde_json::json!({"schema_version": -1}), None),
        ] {
            assert_eq!(declared_version(&doc), expected, "{doc}");
        }
    }

    #[test]
    fn only_an_absent_or_supported_integer_version_is_readable() {
        for (doc, expected) in [
            (serde_json::json!({}), None),
            (serde_json::json!({"schema_version": 1}), None),
            (serde_json::json!({"schema_version": 2}), Some("2")),
            (serde_json::json!({"schema_version": "2"}), Some("\"2\"")),
            (serde_json::json!({"schema_version": 2.0}), Some("2.0")),
            (serde_json::json!({"schema_version": -1}), Some("-1")),
            (serde_json::json!({"schema_version": null}), Some("null")),
            (
                serde_json::json!({"schema_version": 4_294_967_296_u64}),
                Some("4294967296"),
            ),
        ] {
            assert_eq!(unsupported_version(&doc).as_deref(), expected, "{doc}");
        }
    }

    /// A recorded grid object that is partial or holds a `0` still loads: a
    /// missing key reads as its default and a `0` as 1.
    #[test]
    fn a_partial_or_zero_grid_loads_with_usable_values() {
        let base = include_str!("../../tests/fixtures/wire/session/dashboard-pane.json");
        for (grid, max_agents, agents_per_row) in [
            (r#"{"agents_per_row": 3}"#, 25, 3),
            (r#"{"max_agents": 12}"#, 12, 5),
            ("{}", 25, 5),
            (r#"{"max_agents": 0, "agents_per_row": 0}"#, 1, 1),
        ] {
            let json = base.replace(
                "\"dashboard_pane\": 1",
                &format!("\"dashboard_pane\": 1,\n  \"grid\": {grid}"),
            );
            let session = decode(&json).unwrap_or_else(|e| panic!("{grid} loads: {e:?}"));
            let loaded = session.grid.expect("grid recorded");
            assert_eq!(
                (loaded.max_agents, loaded.agents_per_row),
                (max_agents, agents_per_row),
                "{grid}"
            );
        }
    }

    /// A session file with `mode` set to `mode`.
    fn session_file(mode: &str) -> String {
        include_str!("../../tests/fixtures/wire/session/dashboard-pane.json")
            .replace("\"mode\": \"supervisor\"", &format!("\"mode\": \"{mode}\""))
    }

    /// Scenario "Both spellings load as coordinated".
    #[test]
    fn both_mode_spellings_load_as_coordinated() {
        let old = decode(&session_file("supervisor")).expect("old spelling loads");
        let new = decode(&session_file("coordinated")).expect("new spelling loads");
        assert_eq!(old.mode, SessionMode::Coordinated);
        assert_eq!(old, new);
    }

    /// Scenario "A coordinated session is written with the compatible
    /// spelling".
    #[test]
    fn a_coordinated_session_is_written_as_supervisor() {
        let session = decode(&session_file("coordinated")).unwrap();
        let written = encode(&session).unwrap();
        assert!(written.contains("\"mode\": \"supervisor\""), "{written}");
        assert!(!written.contains("coordinated"), "{written}");
    }

    /// Scenario "Recovery is unaffected by the spelling": every layout fact
    /// recovery rebuilds from is identical for both spellings.
    #[test]
    fn recovery_layout_is_unaffected_by_the_spelling() {
        let old = decode(&session_file("supervisor")).unwrap();
        let new = decode(&session_file("coordinated")).unwrap();
        assert_eq!(
            crate::surface::SessionLayout::of(&old),
            crate::surface::SessionLayout::of(&new)
        );
    }
}
