//! `manifest.json`: what a session record holds and when each agent came and
//! went.
//!
//! This is a wire format of its own (`version` 1), mapped from the domain
//! [`Session`] and [`WorktreeEntry`] — never the session file's model — so the
//! record keeps its shape when the session file changes. Only the launcher
//! side writes it: launch, `add`, `remove`, `purge`, and recovery when it is
//! missing.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use super::private::{RecordWrite, write_private_atomic};
use crate::domain::BranchName;
use crate::error::PawError;
use crate::session::{Session, WorktreeEntry};

/// The manifest's file name inside a record.
pub const MANIFEST_FILE: &str = "manifest.json";
/// The manifest format version this build writes.
pub const MANIFEST_VERSION: u32 = 1;

/// A session record's `manifest.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    /// Format version ([`MANIFEST_VERSION`]).
    pub version: u32,
    /// The session name.
    pub session: String,
    /// The repository root.
    pub repo_path: PathBuf,
    /// When the session started.
    pub started_at: DateTime<Utc>,
    /// When the session was purged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<DateTime<Utc>>,
    /// One entry per coding agent, in attach order.
    #[serde(default)]
    pub agents: Vec<ManifestAgent>,
}

/// One coding agent in a [`Manifest`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManifestAgent {
    /// The agent's broker id.
    pub agent_id: String,
    /// The agent's branch.
    pub branch: String,
    /// The CLI the agent ran.
    pub cli: String,
    /// The CLI's own session id, the key to its transcript.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cli_session_id: Option<String>,
    /// The agent's worktree.
    pub worktree_path: PathBuf,
    /// The worktree's `HEAD` when the agent was attached; empty when it
    /// could not be read.
    #[serde(default)]
    pub start_commit: String,
    /// When the agent was attached.
    pub attached_at: DateTime<Utc>,
    /// When the agent was detached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detached_at: Option<DateTime<Utc>>,
    /// The branch tip when the agent was detached.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_commit: Option<String>,
}

impl ManifestAgent {
    /// The entry for `entry`, attached at `attached_at` with `start_commit`.
    #[must_use]
    pub fn new(entry: &WorktreeEntry, start_commit: String, attached_at: SystemTime) -> Self {
        Self {
            agent_id: BranchName::new(&entry.branch).agent_id().to_string(),
            branch: entry.branch.clone(),
            cli: entry.cli.clone(),
            cli_session_id: entry.cli_session_id.clone(),
            worktree_path: entry.worktree_path.as_path().to_path_buf(),
            start_commit,
            attached_at: attached_at.into(),
            detached_at: None,
            end_commit: None,
        }
    }
}

impl Manifest {
    /// An empty manifest for `session`, started at `started_at`.
    #[must_use]
    pub fn new(session: &Session, started_at: SystemTime) -> Self {
        Self {
            version: MANIFEST_VERSION,
            session: session.session_name.as_str().to_owned(),
            repo_path: session.repo_path.clone(),
            started_at: started_at.into(),
            ended_at: None,
            agents: Vec::new(),
        }
    }

    /// Adds `agent` unless an attached entry for its branch is already
    /// listed, so recording the same attach twice leaves one entry.
    pub fn attach(&mut self, agent: ManifestAgent) {
        if self.attached(&agent.branch).is_none() {
            self.agents.push(agent);
        }
    }

    fn attached(&mut self, branch: &str) -> Option<&mut ManifestAgent> {
        self.agents
            .iter_mut()
            .find(|a| a.branch == branch && a.detached_at.is_none())
    }

    /// Marks the attached entry for `branch` detached at `at` with
    /// `end_commit`. Returns whether such an entry was listed.
    pub fn detach(&mut self, branch: &str, end_commit: Option<String>, at: SystemTime) -> bool {
        match self.attached(branch) {
            Some(agent) => {
                agent.detached_at = Some(at.into());
                agent.end_commit = end_commit;
                true
            }
            None => false,
        }
    }

    /// Ends the record at `at`.
    pub fn end(&mut self, at: SystemTime) {
        self.ended_at = Some(at.into());
    }

    /// Loads the manifest in record `dir`, or `None` when it has none.
    ///
    /// # Errors
    /// Returns [`PawError::SessionError`] when the file exists but cannot be
    /// read or parsed.
    pub fn load(dir: &Path) -> Result<Option<Self>, PawError> {
        let path = dir.join(MANIFEST_FILE);
        let raw = match std::fs::read_to_string(&path) {
            Ok(raw) => raw,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => {
                return Err(PawError::SessionError(format!(
                    "failed to read {}: {e}",
                    path.display()
                )));
            }
        };
        serde_json::from_str(&raw)
            .map(Some)
            .map_err(|e| PawError::SessionError(format!("invalid {}: {e}", path.display())))
    }

    /// Replaces the manifest in record `dir` atomically.
    ///
    /// # Errors
    /// Returns [`PawError::SessionError`] when it cannot be written.
    pub fn save(&self, dir: &Path) -> Result<RecordWrite, PawError> {
        let json = serde_json::to_vec_pretty(self)
            .map_err(|e| PawError::SessionError(format!("failed to encode manifest: {e}")))?;
        write_private_atomic(&dir.join(MANIFEST_FILE), &json)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn manifest_with_absent_optional_fields_loads() {
        let tmp = TempDir::new().unwrap();
        std::fs::write(
            tmp.path().join(MANIFEST_FILE),
            r#"{
                "version": 1,
                "session": "paw-x",
                "repo_path": "/repo",
                "started_at": "2026-10-18T09:15:00Z",
                "future_field": {"ignored": true},
                "agents": [{
                    "agent_id": "feat-a",
                    "branch": "feat/a",
                    "cli": "claude",
                    "worktree_path": "/wt/a",
                    "start_commit": "abc",
                    "attached_at": "2026-10-18T09:15:01Z",
                    "unknown": 1
                }]
            }"#,
        )
        .unwrap();

        let manifest = Manifest::load(tmp.path()).unwrap().unwrap();
        assert_eq!(manifest.version, 1);
        assert_eq!(manifest.ended_at, None);
        let agent = &manifest.agents[0];
        assert_eq!(agent.branch, "feat/a");
        assert_eq!(
            (&agent.cli_session_id, &agent.detached_at, &agent.end_commit),
            (&None, &None, &None)
        );
    }

    #[test]
    fn missing_manifest_loads_as_none() {
        let tmp = TempDir::new().unwrap();
        assert_eq!(Manifest::load(tmp.path()).unwrap(), None);
    }

    #[test]
    fn attach_detach_and_end_round_trip_through_the_file() {
        let tmp = TempDir::new().unwrap();
        let t0 = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(100);
        let agent = |branch: &str| ManifestAgent {
            agent_id: BranchName::new(branch).agent_id().to_string(),
            branch: branch.into(),
            cli: "claude".into(),
            cli_session_id: None,
            worktree_path: PathBuf::from("/wt"),
            start_commit: "s".into(),
            attached_at: t0.into(),
            detached_at: None,
            end_commit: None,
        };
        let mut manifest = Manifest {
            version: MANIFEST_VERSION,
            session: "paw-x".into(),
            repo_path: PathBuf::from("/repo"),
            started_at: t0.into(),
            ended_at: None,
            agents: Vec::new(),
        };
        manifest.attach(agent("feat/a"));
        manifest.attach(agent("feat/a"));
        manifest.attach(agent("feat/b"));
        assert!(manifest.detach("feat/b", Some("e".into()), t0));
        assert!(!manifest.detach("feat/gone", None, t0));
        // A branch re-attached after its removal gets a new entry.
        manifest.attach(agent("feat/b"));
        manifest.end(t0);
        manifest.save(tmp.path()).unwrap();

        let loaded = Manifest::load(tmp.path()).unwrap().unwrap();
        assert_eq!(loaded, manifest);
        let branches: Vec<_> = loaded.agents.iter().map(|a| a.branch.as_str()).collect();
        assert_eq!(branches, ["feat/a", "feat/b", "feat/b"]);
        assert_eq!(loaded.agents[1].end_commit.as_deref(), Some("e"));
        assert!(loaded.ended_at.is_some());
    }
}
