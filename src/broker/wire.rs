//! The broker's wire formats: serde types separate from the in-memory model.
//!
//! [`WireMessage`] and its payload structs alone define the JSON of a broker
//! message. They carry the serde attributes the envelope has always had —
//! `tag = "type"`, the variant renames, `AdvancedMain`'s `flatten`,
//! `FileIntent`'s `untagged`, `Region`'s `tag = "kind"`, and every default
//! and omission rule — so the bytes on the wire are unchanged.
//! [`BrokerMessage`] and its payloads carry no serde derive.
//!
//! The mappers are total: each direction is one exhaustive match building
//! full struct literals, so a variant or field added on one side only fails
//! to compile. Adding a `BrokerMessage` variant therefore ripples here.
//!
//! The broker's HTTP request and response bodies ([`StatusResponse`],
//! [`AgentStatus`], [`LogResponse`], [`LogEntry`], [`PollResponse`],
//! [`ErrorBody`]) are defined here once: the server encodes them and every
//! in-tree client decodes them.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use super::messages as m;
use super::messages::BrokerMessage;
use super::{AgentStatusEntry, WaveStatus};

/// One broker message on the wire.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub(crate) enum WireMessage {
    #[serde(rename = "agent.status")]
    Status {
        agent_id: String,
        payload: StatusPayload,
    },
    #[serde(rename = "agent.artifact")]
    Artifact {
        agent_id: String,
        payload: ArtifactPayload,
    },
    #[serde(rename = "agent.blocked")]
    Blocked {
        agent_id: String,
        payload: BlockedPayload,
    },
    #[serde(rename = "agent.verified")]
    Verified {
        agent_id: String,
        payload: VerifiedPayload,
    },
    #[serde(rename = "agent.feedback")]
    Feedback {
        agent_id: String,
        payload: FeedbackPayload,
    },
    #[serde(rename = "agent.answer")]
    Answer {
        agent_id: String,
        payload: AnswerPayload,
    },
    #[serde(rename = "agent.question")]
    Question {
        agent_id: String,
        payload: QuestionPayload,
    },
    #[serde(rename = "agent.intent")]
    Intent {
        agent_id: String,
        payload: IntentPayload,
    },
    #[serde(rename = "agent.advanced-main")]
    AdvancedMain {
        #[serde(flatten)]
        payload: AdvancedMainPayload,
    },
    #[serde(rename = "agent.learning")]
    Learning { payload: LearningPayload },
    #[serde(rename = "orchestrator.verify-now")]
    VerifyNow {
        branch_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        trigger: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sha: Option<String>,
    },
    /// The deprecated spelling of `orchestrator.verify-now`: decoded (with a
    /// deprecation warning), never encoded.
    #[serde(rename = "supervisor.verify-now")]
    LegacyVerifyNow {
        branch_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        trigger: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sha: Option<String>,
    },
    #[serde(rename = "orchestrator.freeze")]
    Freeze { agent_id: String, sha: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct StatusPayload {
    status: String,
    #[serde(default)]
    modified_files: Vec<String>,
    message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cli: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    phase: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    detail: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    activity: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct ArtifactPayload {
    status: String,
    #[serde(default)]
    exports: Vec<String>,
    #[serde(default)]
    modified_files: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sha: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct BlockedPayload {
    needs: String,
    from: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct VerifiedPayload {
    verified_by: String,
    message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sha: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct QuestionPayload {
    question: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub(crate) enum Region {
    Function { name: String },
    Class { name: String },
    Block { anchor: String },
    Range { start_line: u32, end_line: u32 },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub(crate) enum FileIntent {
    Path(String),
    Detailed {
        path: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        regions: Vec<Region>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct IntentPayload {
    files: Vec<FileIntent>,
    summary: String,
    valid_for_seconds: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct FeedbackPayload {
    from: String,
    errors: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct AnswerPayload {
    from: String,
    answer: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    re: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct AdvancedMainPayload {
    from: String,
    merged_branch: String,
    new_main_sha: String,
    base: String,
    merged_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    merged_sha: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct LearningPayload {
    id: String,
    agent_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    branch_id: Option<String>,
    category: String,
    title: String,
    body: serde_json::Value,
    timestamp: String,
}

// ---------------------------------------------------------------------------
// Encode / decode
// ---------------------------------------------------------------------------

/// Encodes `msg` as compact JSON — the bytes the broker and every publisher
/// exchange.
pub fn encode(msg: &BrokerMessage) -> serde_json::Result<String> {
    serde_json::to_string(&WireMessage::from(msg))
}

/// Encodes `msg` as pretty-printed JSON, for display.
pub fn encode_pretty(msg: &BrokerMessage) -> serde_json::Result<String> {
    serde_json::to_string_pretty(&WireMessage::from(msg))
}

/// Encodes `msg` as a JSON value.
pub fn to_value(msg: &BrokerMessage) -> serde_json::Result<serde_json::Value> {
    serde_json::to_value(WireMessage::from(msg))
}

/// Decodes one broker message from JSON text. Does not validate; see
/// [`BrokerMessage::from_json`] for decode-and-validate.
pub fn decode(json: &str) -> serde_json::Result<BrokerMessage> {
    serde_json::from_str::<WireMessage>(json).map(BrokerMessage::from)
}

/// Decodes one broker message from a JSON value. Does not validate.
pub fn from_value(value: serde_json::Value) -> serde_json::Result<BrokerMessage> {
    serde_json::from_value::<WireMessage>(value).map(BrokerMessage::from)
}

/// `serialize_with` adapter for a [`BrokerMessage`] field inside another
/// serialized type.
fn serialize_message<S: Serializer>(msg: &BrokerMessage, ser: S) -> Result<S::Ok, S::Error> {
    WireMessage::from(msg).serialize(ser)
}

/// `serialize_with` adapter for a `Vec<BrokerMessage>` field inside another
/// serialized type.
fn serialize_messages<S: Serializer>(msgs: &[BrokerMessage], ser: S) -> Result<S::Ok, S::Error> {
    ser.collect_seq(msgs.iter().map(WireMessage::from))
}

// ---------------------------------------------------------------------------
// HTTP request and response bodies
// ---------------------------------------------------------------------------

/// The broker HTTP protocol version reported as `schema_version` by
/// `GET /status`, `GET /log` and `GET /messages/:agent_id`. Distinct from the
/// `/status` `version` key, which is the git-paw package version.
pub const SCHEMA_VERSION: u32 = 1;

fn version_one() -> u32 {
    1
}

/// The `GET /status` response. Decoding is tolerant: every field defaults
/// when absent, so a body that is not a git-paw broker's decodes with
/// `git_paw == false`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusResponse {
    /// The git-paw broker marker; always `true` from a broker.
    #[serde(default)]
    pub git_paw: bool,
    /// The serving broker's git-paw package version.
    #[serde(default)]
    pub version: String,
    /// The broker HTTP protocol version ([`SCHEMA_VERSION`]).
    #[serde(default = "version_one")]
    pub schema_version: u32,
    /// Seconds since this broker host started. A value lower than one seen
    /// earlier means the host restarted.
    #[serde(default)]
    pub uptime_seconds: u64,
    /// Every agent the broker knows.
    #[serde(default)]
    pub agents: Vec<AgentStatus>,
    /// The repository the broker serves; empty when it declares none.
    #[serde(default)]
    pub repo_root: String,
    /// Wave progress; absent from a broker predating the field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wave: Option<WaveStatus>,
    /// The last verified tip per agent, from `agent.verified` `sha`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub verified_shas: BTreeMap<String, String>,
    /// Agents frozen for verification, mapped to the frozen tip.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub frozen: BTreeMap<String, String>,
}

/// One agent row of a `GET /status` response.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentStatus {
    /// Agent identifier (slugified branch name).
    pub agent_id: String,
    /// CLI running in this agent's pane; empty when the broker does not know it.
    #[serde(default)]
    pub cli: String,
    /// Current status label (e.g. `"working"`, `"done"`).
    #[serde(default)]
    pub status: String,
    /// Seconds since the agent was last seen.
    #[serde(default)]
    pub last_seen_seconds: u64,
    /// Most recently published `payload.phase` on an `agent.status`, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase: Option<String>,
    /// The agent's most recently reported modified files.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub modified_files: Vec<String>,
    /// The agent's read cursor: the highest `since` it has polled its inbox
    /// with. Every message at or below it has been read.
    #[serde(default)]
    pub read_through: u64,
    /// Orchestrator messages in the agent's inbox above its read cursor.
    #[serde(default)]
    pub unread: UnreadSummary,
    /// Orchestrator instructions above the read cursor that were typed into
    /// the agent's pane and reported delivered, ascending. Not in `unread`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pane_delivered: Vec<u64>,
}

/// The orchestrator messages an agent has not read yet.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnreadSummary {
    /// How many there are.
    #[serde(default)]
    pub count: u64,
    /// The oldest one's sequence number, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oldest_seq: Option<u64>,
    /// Seconds since the oldest one was logged, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oldest_age_seconds: Option<u64>,
    /// Each one, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub messages: Vec<UnreadMessage>,
}

/// One unread orchestrator message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnreadMessage {
    /// Its sequence number.
    pub seq: u64,
    /// Seconds since it was logged.
    pub age_seconds: u64,
}

impl UnreadSummary {
    /// Summarises unread `(seq, logged_at)` pairs, oldest first, aged from `now`.
    #[must_use]
    pub fn from_unread(
        unread: &[(u64, std::time::SystemTime)],
        now: std::time::SystemTime,
    ) -> Self {
        let messages: Vec<UnreadMessage> = unread
            .iter()
            .map(|(seq, at)| UnreadMessage {
                seq: *seq,
                age_seconds: now.duration_since(*at).map_or(0, |d| d.as_secs()),
            })
            .collect();
        let oldest = messages.first();
        Self {
            count: messages.len() as u64,
            oldest_seq: oldest.map(|m| m.seq),
            oldest_age_seconds: oldest.map(|m| m.age_seconds),
            messages,
        }
    }
}

/// The `202` body of an accepted `POST /publish`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishResponse {
    /// The sequence number the message was logged under.
    pub seq: u64,
}

impl AgentStatus {
    /// The row as the dashboard's in-memory snapshot entry, aged from `now`.
    #[must_use]
    pub fn into_entry(self, now: std::time::Instant) -> AgentStatusEntry {
        let last_seen = now
            .checked_sub(std::time::Duration::from_secs(self.last_seen_seconds))
            .unwrap_or(now);
        AgentStatusEntry {
            agent_id: self.agent_id,
            cli: self.cli,
            status: self.status,
            last_seen_seconds: self.last_seen_seconds,
            last_seen,
            phase: self.phase,
            modified_files: self.modified_files,
        }
    }
}

impl From<&AgentStatusEntry> for AgentStatus {
    fn from(e: &AgentStatusEntry) -> Self {
        Self {
            agent_id: e.agent_id.clone(),
            cli: e.cli.clone(),
            status: e.status.clone(),
            last_seen_seconds: e.last_seen_seconds,
            phase: e.phase.clone(),
            modified_files: e.modified_files.clone(),
            read_through: 0,
            unread: UnreadSummary::default(),
            pane_delivered: Vec::new(),
        }
    }
}

/// The `GET /log` response.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LogResponse {
    /// The broker HTTP protocol version ([`SCHEMA_VERSION`]).
    pub schema_version: u32,
    /// Entries with `seq > since`, oldest first.
    pub entries: Vec<LogEntry>,
    /// Highest sequence number in the result, or the request's `since` when
    /// the result is empty — a reader's cursor must never rewind.
    pub last_seq: u64,
    /// The running broker instance's epoch (its start time, Unix seconds).
    /// Sequence numbers restart at zero on every broker start, so a reader
    /// whose recorded epoch differs must reset its cursor to `0`.
    pub epoch: u64,
}

impl LogResponse {
    /// Decodes a `GET /log` body, skipping any entry whose message does not
    /// decode while keeping the others. Fails only when the body is not JSON
    /// or carries no `entries` array. A broker predating `epoch` or
    /// `schema_version` reports `0` and `1`.
    pub fn decode_lenient(body: &str) -> Result<Self, String> {
        let parsed: serde_json::Value =
            serde_json::from_str(body).map_err(|e| format!("invalid JSON: {e}"))?;
        let entries = parsed
            .get("entries")
            .and_then(serde_json::Value::as_array)
            .ok_or_else(|| "missing entries array".to_string())?
            .iter()
            .filter_map(|entry| serde_json::from_value::<LogEntry>(entry.clone()).ok())
            .collect();
        let field = |key: &str| parsed.get(key).and_then(serde_json::Value::as_u64);
        Ok(Self {
            schema_version: field("schema_version")
                .and_then(|v| u32::try_from(v).ok())
                .unwrap_or(1),
            entries,
            last_seq: field("last_seq").unwrap_or(0),
            epoch: field("epoch").unwrap_or(0),
        })
    }
}

/// One `GET /log` entry: a broker message with its sequence number and
/// publish time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LogEntry {
    /// Sequence number assigned at publish time.
    #[serde(default)]
    pub seq: u64,
    /// Wall-clock seconds since the Unix epoch when the message was published.
    #[serde(default)]
    pub timestamp_unix_secs: u64,
    /// The original broker message.
    #[serde(
        serialize_with = "serialize_message",
        deserialize_with = "deserialize_message"
    )]
    pub message: BrokerMessage,
}

/// The `GET /messages/:agent_id` response.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PollResponse {
    /// The broker HTTP protocol version ([`SCHEMA_VERSION`]).
    #[serde(default = "version_one")]
    pub schema_version: u32,
    /// Messages newer than the requested cursor.
    #[serde(
        serialize_with = "serialize_messages",
        deserialize_with = "deserialize_messages"
    )]
    pub messages: Vec<BrokerMessage>,
    /// Highest sequence number in the result (0 if empty).
    pub last_seq: u64,
}

/// The JSON body of every broker error response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ErrorBody {
    /// What went wrong.
    pub error: String,
    /// The payload field the error is about, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    /// The offending value, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// How to fix it, when there is a hint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl ErrorBody {
    /// An error body carrying only the message.
    #[must_use]
    pub fn new(error: impl Into<String>) -> Self {
        Self {
            error: error.into(),
            field: None,
            value: None,
            detail: None,
        }
    }
}

fn deserialize_message<'de, D: Deserializer<'de>>(de: D) -> Result<BrokerMessage, D::Error> {
    WireMessage::deserialize(de).map(BrokerMessage::from)
}

/// Decodes a poll's `messages` array, skipping any entry that does not decode
/// (a message type this build does not know, from a newer broker) while
/// keeping the rest, as [`LogResponse::decode_lenient`] does for the log.
fn deserialize_messages<'de, D: Deserializer<'de>>(de: D) -> Result<Vec<BrokerMessage>, D::Error> {
    Vec::<serde_json::Value>::deserialize(de).map(|v| {
        v.into_iter()
            .filter_map(|value| serde_json::from_value::<WireMessage>(value).ok())
            .map(BrokerMessage::from)
            .collect()
    })
}

// ---------------------------------------------------------------------------
// Model -> wire
// ---------------------------------------------------------------------------

impl From<&BrokerMessage> for WireMessage {
    fn from(msg: &BrokerMessage) -> Self {
        match msg {
            BrokerMessage::Status { agent_id, payload } => Self::Status {
                agent_id: agent_id.clone(),
                payload: payload.into(),
            },
            BrokerMessage::Artifact { agent_id, payload } => Self::Artifact {
                agent_id: agent_id.clone(),
                payload: payload.into(),
            },
            BrokerMessage::Blocked { agent_id, payload } => Self::Blocked {
                agent_id: agent_id.clone(),
                payload: payload.into(),
            },
            BrokerMessage::Verified { agent_id, payload } => Self::Verified {
                agent_id: agent_id.clone(),
                payload: payload.into(),
            },
            BrokerMessage::Feedback { agent_id, payload } => Self::Feedback {
                agent_id: agent_id.clone(),
                payload: payload.into(),
            },
            BrokerMessage::Answer { agent_id, payload } => Self::Answer {
                agent_id: agent_id.clone(),
                payload: payload.into(),
            },
            BrokerMessage::Question { agent_id, payload } => Self::Question {
                agent_id: agent_id.clone(),
                payload: payload.into(),
            },
            BrokerMessage::Intent { agent_id, payload } => Self::Intent {
                agent_id: agent_id.clone(),
                payload: payload.into(),
            },
            BrokerMessage::AdvancedMain { payload } => Self::AdvancedMain {
                payload: payload.into(),
            },
            BrokerMessage::Learning { payload } => Self::Learning {
                payload: payload.into(),
            },
            BrokerMessage::VerifyNow {
                branch_id,
                trigger,
                sha,
            } => Self::VerifyNow {
                branch_id: branch_id.clone(),
                trigger: trigger.clone(),
                sha: sha.clone(),
            },
            BrokerMessage::Freeze { agent_id, sha } => Self::Freeze {
                agent_id: agent_id.clone(),
                sha: sha.clone(),
            },
        }
    }
}

impl From<&m::StatusPayload> for StatusPayload {
    fn from(p: &m::StatusPayload) -> Self {
        Self {
            status: p.status.clone(),
            modified_files: p.modified_files.clone(),
            message: p.message.clone(),
            cli: p.cli.clone(),
            phase: p.phase.clone(),
            detail: p.detail.clone(),
            activity: p.activity.clone(),
        }
    }
}

impl From<&m::ArtifactPayload> for ArtifactPayload {
    fn from(p: &m::ArtifactPayload) -> Self {
        Self {
            status: p.status.clone(),
            exports: p.exports.clone(),
            modified_files: p.modified_files.clone(),
            sha: p.sha.clone(),
        }
    }
}

impl From<&m::BlockedPayload> for BlockedPayload {
    fn from(p: &m::BlockedPayload) -> Self {
        Self {
            needs: p.needs.clone(),
            from: p.from.clone(),
        }
    }
}

impl From<&m::VerifiedPayload> for VerifiedPayload {
    fn from(p: &m::VerifiedPayload) -> Self {
        Self {
            verified_by: p.verified_by.clone(),
            message: p.message.clone(),
            sha: p.sha.clone(),
        }
    }
}

impl From<&m::QuestionPayload> for QuestionPayload {
    fn from(p: &m::QuestionPayload) -> Self {
        Self {
            question: p.question.clone(),
        }
    }
}

impl From<&m::Region> for Region {
    fn from(r: &m::Region) -> Self {
        match r {
            m::Region::Function { name } => Self::Function { name: name.clone() },
            m::Region::Class { name } => Self::Class { name: name.clone() },
            m::Region::Block { anchor } => Self::Block {
                anchor: anchor.clone(),
            },
            m::Region::Range {
                start_line,
                end_line,
            } => Self::Range {
                start_line: *start_line,
                end_line: *end_line,
            },
        }
    }
}

impl From<&m::FileIntent> for FileIntent {
    fn from(f: &m::FileIntent) -> Self {
        match f {
            m::FileIntent::Path(p) => Self::Path(p.clone()),
            m::FileIntent::Detailed { path, regions } => Self::Detailed {
                path: path.clone(),
                regions: regions.iter().map(Region::from).collect(),
            },
        }
    }
}

impl From<&m::IntentPayload> for IntentPayload {
    fn from(p: &m::IntentPayload) -> Self {
        Self {
            files: p.files.iter().map(FileIntent::from).collect(),
            summary: p.summary.clone(),
            valid_for_seconds: p.valid_for_seconds,
        }
    }
}

impl From<&m::FeedbackPayload> for FeedbackPayload {
    fn from(p: &m::FeedbackPayload) -> Self {
        Self {
            from: p.from.clone(),
            errors: p.errors.clone(),
        }
    }
}

impl From<&m::AnswerPayload> for AnswerPayload {
    fn from(p: &m::AnswerPayload) -> Self {
        Self {
            from: p.from.clone(),
            answer: p.answer.clone(),
            re: p.re.clone(),
        }
    }
}

impl From<&m::AdvancedMainPayload> for AdvancedMainPayload {
    fn from(p: &m::AdvancedMainPayload) -> Self {
        Self {
            from: p.from.clone(),
            merged_branch: p.merged_branch.clone(),
            new_main_sha: p.new_main_sha.clone(),
            base: p.base.clone(),
            merged_at: p.merged_at,
            summary: p.summary.clone(),
            merged_sha: p.merged_sha.clone(),
        }
    }
}

impl From<&m::LearningPayload> for LearningPayload {
    fn from(p: &m::LearningPayload) -> Self {
        Self {
            id: p.id.clone(),
            agent_id: p.agent_id.clone(),
            branch_id: p.branch_id.clone(),
            category: p.category.clone(),
            title: p.title.clone(),
            body: p.body.clone(),
            timestamp: p.timestamp.clone(),
        }
    }
}

// ---------------------------------------------------------------------------
// Wire -> model
// ---------------------------------------------------------------------------

/// Rewrites the deprecated root identity `supervisor` to `orchestrator`,
/// warning once per process. Every identity field a request carries passes
/// through here when it is decoded, so validation, the verdict-authority
/// check, routing, the correction loop and the log only ever see the
/// current spelling.
#[must_use]
pub fn normalize_root_identity(id: String) -> String {
    if id == crate::surface::DEPRECATED_ROOT_AGENT_ID {
        crate::deprecation::warn(&crate::deprecation::ROOT_IDENTITY, None);
        return crate::surface::ROOT_AGENT_ID.to_string();
    }
    id
}

/// Rewrites the deprecated root spelling in every identity field a decoded
/// message carries (see [`normalize_root_identity`]).
fn normalize_root_fields(msg: WireMessage) -> WireMessage {
    match msg {
        WireMessage::Status { agent_id, payload } => WireMessage::Status {
            agent_id: normalize_root_identity(agent_id),
            payload,
        },
        WireMessage::Artifact { agent_id, payload } => WireMessage::Artifact {
            agent_id: normalize_root_identity(agent_id),
            payload,
        },
        WireMessage::Blocked {
            agent_id,
            mut payload,
        } => {
            payload.from = normalize_root_identity(payload.from);
            WireMessage::Blocked {
                agent_id: normalize_root_identity(agent_id),
                payload,
            }
        }
        WireMessage::Verified {
            agent_id,
            mut payload,
        } => {
            payload.verified_by = normalize_root_identity(payload.verified_by);
            WireMessage::Verified {
                agent_id: normalize_root_identity(agent_id),
                payload,
            }
        }
        WireMessage::Feedback {
            agent_id,
            mut payload,
        } => {
            payload.from = normalize_root_identity(payload.from);
            WireMessage::Feedback {
                agent_id: normalize_root_identity(agent_id),
                payload,
            }
        }
        WireMessage::Answer {
            agent_id,
            mut payload,
        } => {
            payload.from = normalize_root_identity(payload.from);
            WireMessage::Answer {
                agent_id: normalize_root_identity(agent_id),
                payload,
            }
        }
        WireMessage::Question { agent_id, payload } => WireMessage::Question {
            agent_id: normalize_root_identity(agent_id),
            payload,
        },
        WireMessage::Intent { agent_id, payload } => WireMessage::Intent {
            agent_id: normalize_root_identity(agent_id),
            payload,
        },
        WireMessage::AdvancedMain { mut payload } => {
            payload.from = normalize_root_identity(payload.from);
            WireMessage::AdvancedMain { payload }
        }
        WireMessage::Learning { mut payload } => {
            payload.agent_id = normalize_root_identity(payload.agent_id);
            WireMessage::Learning { payload }
        }
        WireMessage::LegacyVerifyNow {
            branch_id,
            trigger,
            sha,
        } => {
            crate::deprecation::warn(&crate::deprecation::VERIFY_NOW_TYPE, None);
            WireMessage::VerifyNow {
                branch_id,
                trigger,
                sha,
            }
        }
        other @ WireMessage::VerifyNow { .. } => other,
        WireMessage::Freeze { agent_id, sha } => WireMessage::Freeze {
            agent_id: normalize_root_identity(agent_id),
            sha,
        },
    }
}

impl From<WireMessage> for BrokerMessage {
    fn from(msg: WireMessage) -> Self {
        match normalize_root_fields(msg) {
            WireMessage::Status { agent_id, payload } => Self::Status {
                agent_id,
                payload: payload.into(),
            },
            WireMessage::Artifact { agent_id, payload } => Self::Artifact {
                agent_id,
                payload: payload.into(),
            },
            WireMessage::Blocked { agent_id, payload } => Self::Blocked {
                agent_id,
                payload: payload.into(),
            },
            WireMessage::Verified { agent_id, payload } => Self::Verified {
                agent_id,
                payload: payload.into(),
            },
            WireMessage::Feedback { agent_id, payload } => Self::Feedback {
                agent_id,
                payload: payload.into(),
            },
            WireMessage::Answer { agent_id, payload } => Self::Answer {
                agent_id,
                payload: payload.into(),
            },
            WireMessage::Question { agent_id, payload } => Self::Question {
                agent_id,
                payload: payload.into(),
            },
            WireMessage::Intent { agent_id, payload } => Self::Intent {
                agent_id,
                payload: payload.into(),
            },
            WireMessage::AdvancedMain { payload } => Self::AdvancedMain {
                payload: payload.into(),
            },
            WireMessage::Learning { payload } => Self::Learning {
                payload: payload.into(),
            },
            WireMessage::VerifyNow {
                branch_id,
                trigger,
                sha,
            }
            | WireMessage::LegacyVerifyNow {
                branch_id,
                trigger,
                sha,
            } => Self::VerifyNow {
                branch_id,
                trigger,
                sha,
            },
            WireMessage::Freeze { agent_id, sha } => Self::Freeze { agent_id, sha },
        }
    }
}

impl From<StatusPayload> for m::StatusPayload {
    fn from(p: StatusPayload) -> Self {
        Self {
            status: p.status,
            modified_files: p.modified_files,
            message: p.message,
            cli: p.cli,
            phase: p.phase,
            detail: p.detail,
            activity: p.activity,
        }
    }
}

impl From<ArtifactPayload> for m::ArtifactPayload {
    fn from(p: ArtifactPayload) -> Self {
        Self {
            status: p.status,
            exports: p.exports,
            modified_files: p.modified_files,
            sha: p.sha,
        }
    }
}

impl From<BlockedPayload> for m::BlockedPayload {
    fn from(p: BlockedPayload) -> Self {
        Self {
            needs: p.needs,
            from: p.from,
        }
    }
}

impl From<VerifiedPayload> for m::VerifiedPayload {
    fn from(p: VerifiedPayload) -> Self {
        Self {
            verified_by: p.verified_by,
            message: p.message,
            sha: p.sha,
        }
    }
}

impl From<QuestionPayload> for m::QuestionPayload {
    fn from(p: QuestionPayload) -> Self {
        Self {
            question: p.question,
        }
    }
}

impl From<Region> for m::Region {
    fn from(r: Region) -> Self {
        match r {
            Region::Function { name } => Self::Function { name },
            Region::Class { name } => Self::Class { name },
            Region::Block { anchor } => Self::Block { anchor },
            Region::Range {
                start_line,
                end_line,
            } => Self::Range {
                start_line,
                end_line,
            },
        }
    }
}

impl From<FileIntent> for m::FileIntent {
    fn from(f: FileIntent) -> Self {
        match f {
            FileIntent::Path(p) => Self::Path(p),
            FileIntent::Detailed { path, regions } => Self::Detailed {
                path,
                regions: regions.into_iter().map(m::Region::from).collect(),
            },
        }
    }
}

impl From<IntentPayload> for m::IntentPayload {
    fn from(p: IntentPayload) -> Self {
        Self {
            files: p.files.into_iter().map(m::FileIntent::from).collect(),
            summary: p.summary,
            valid_for_seconds: p.valid_for_seconds,
        }
    }
}

impl From<FeedbackPayload> for m::FeedbackPayload {
    fn from(p: FeedbackPayload) -> Self {
        Self {
            from: p.from,
            errors: p.errors,
        }
    }
}

impl From<AnswerPayload> for m::AnswerPayload {
    fn from(p: AnswerPayload) -> Self {
        Self {
            from: p.from,
            answer: p.answer,
            re: p.re,
        }
    }
}

impl From<AdvancedMainPayload> for m::AdvancedMainPayload {
    fn from(p: AdvancedMainPayload) -> Self {
        Self {
            from: p.from,
            merged_branch: p.merged_branch,
            new_main_sha: p.new_main_sha,
            base: p.base,
            merged_at: p.merged_at,
            summary: p.summary,
            merged_sha: p.merged_sha,
        }
    }
}

impl From<LearningPayload> for m::LearningPayload {
    fn from(p: LearningPayload) -> Self {
        Self {
            id: p.id,
            agent_id: p.agent_id,
            branch_id: p.branch_id,
            category: p.category,
            title: p.title,
            body: p.body,
            timestamp: p.timestamp,
        }
    }
}

#[cfg(test)]
mod poll_response_tests {
    use super::*;

    /// A poll carrying a message type this build does not know keeps the
    /// messages it does know.
    #[test]
    fn a_poll_skips_an_unknown_message_type() {
        let body = r#"{"schema_version":1,"last_seq":2,"messages":[
            {"type":"agent.future-thing","agent_id":"feat-x"},
            {"type":"orchestrator.freeze","agent_id":"feat-x","sha":"abc123"}]}"#;
        let poll: PollResponse = serde_json::from_str(body).expect("decodes");
        assert_eq!(
            poll.messages,
            vec![BrokerMessage::Freeze {
                agent_id: "feat-x".to_string(),
                sha: "abc123".to_string()
            }]
        );
    }
}

/// Test-only access to the wire form of any model type this module maps, so
/// unit tests elsewhere can pin bytes without the model deriving serde.
#[cfg(test)]
pub(crate) mod test_support {
    use serde::Serialize;
    use serde::de::DeserializeOwned;

    use super::m;

    /// A model type with a wire counterpart.
    pub(crate) trait WireForm: Sized {
        type Wire: Serialize + DeserializeOwned + Into<Self>;
        fn to_wire(&self) -> Self::Wire;
    }

    macro_rules! wire_form {
        ($($model:ty => $wire:ty),* $(,)?) => {$(
            impl WireForm for $model {
                type Wire = $wire;
                fn to_wire(&self) -> $wire { <$wire>::from(self) }
            }
        )*};
    }

    wire_form!(
        m::BrokerMessage => super::WireMessage,
        m::StatusPayload => super::StatusPayload,
        m::ArtifactPayload => super::ArtifactPayload,
        m::BlockedPayload => super::BlockedPayload,
        m::VerifiedPayload => super::VerifiedPayload,
        m::QuestionPayload => super::QuestionPayload,
        m::Region => super::Region,
        m::FileIntent => super::FileIntent,
        m::IntentPayload => super::IntentPayload,
        m::FeedbackPayload => super::FeedbackPayload,
        m::AnswerPayload => super::AnswerPayload,
        m::AdvancedMainPayload => super::AdvancedMainPayload,
        m::LearningPayload => super::LearningPayload,
    );

    /// Encodes `v` through its wire type as compact JSON.
    pub(crate) fn wire_json<T: WireForm>(v: &T) -> serde_json::Result<String> {
        serde_json::to_string(&v.to_wire())
    }

    /// Encodes `v` through its wire type as a JSON value.
    pub(crate) fn wire_value<T: WireForm>(v: &T) -> serde_json::Result<serde_json::Value> {
        serde_json::to_value(v.to_wire())
    }

    /// Decodes JSON text through `T`'s wire type.
    pub(crate) fn wire_from_str<T: WireForm>(s: &str) -> serde_json::Result<T> {
        serde_json::from_str::<T::Wire>(s).map(Into::into)
    }

    /// Decodes a JSON value through `T`'s wire type.
    pub(crate) fn wire_from_value<T: WireForm>(v: serde_json::Value) -> serde_json::Result<T> {
        serde_json::from_value::<T::Wire>(v).map(Into::into)
    }
}
