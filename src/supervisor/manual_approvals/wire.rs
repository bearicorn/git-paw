//! Wire form of one manual-decision log line.
//!
//! [`ApprovalLogLine`] alone defines the JSONL bytes; [`ManualApproval`] is
//! the in-memory model and carries no serde derive.

use serde::{Deserialize, Serialize};

use super::ManualApproval;

/// The newest log-line schema this binary reads and the one it writes.
pub const SCHEMA_VERSION: u32 = 1;

fn version_one() -> u32 {
    1
}

/// One manual-decision log line as written to disk. A line without
/// `schema_version` predates the field and is version 1.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalLogLine {
    /// Schema version of this line.
    #[serde(default = "version_one")]
    pub schema_version: u32,
    /// ISO-8601 UTC timestamp of the approval.
    pub timestamp: String,
    /// Agent whose pane surfaced the prompt.
    pub agent_id: String,
    /// The approved command pattern.
    pub pattern: String,
    /// `true` the first time this pattern is approved this session.
    pub first_seen: bool,
}

impl From<&ManualApproval> for ApprovalLogLine {
    fn from(a: &ManualApproval) -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            timestamp: a.timestamp.clone(),
            agent_id: a.agent_id.clone(),
            pattern: a.pattern.clone(),
            first_seen: a.first_seen,
        }
    }
}

impl From<ApprovalLogLine> for ManualApproval {
    fn from(l: ApprovalLogLine) -> Self {
        Self {
            timestamp: l.timestamp,
            agent_id: l.agent_id,
            pattern: l.pattern,
            first_seen: l.first_seen,
        }
    }
}

/// What one decoded log line holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decoded {
    /// A line this binary understands.
    Approval(ManualApproval),
    /// A line declaring a schema newer than [`SCHEMA_VERSION`].
    Newer(u32),
}

/// Encodes `approval` as one JSON line, without the trailing newline.
pub fn encode(approval: &ManualApproval) -> serde_json::Result<String> {
    serde_json::to_string(&ApprovalLogLine::from(approval))
}

/// Decodes one JSON line. A newer-schema line is reported rather than read,
/// since its fields may no longer mean what this binary expects.
pub fn decode(line: &str) -> serde_json::Result<Decoded> {
    #[derive(Deserialize)]
    struct Version {
        #[serde(default = "version_one")]
        schema_version: u32,
    }
    let version = serde_json::from_str::<Version>(line)?.schema_version;
    if version > SCHEMA_VERSION {
        return Ok(Decoded::Newer(version));
    }
    serde_json::from_str::<ApprovalLogLine>(line).map(|l| Decoded::Approval(l.into()))
}
