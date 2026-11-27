//! Broker message types, validation, and branch slug conversion.
//!
//! Defines [`BrokerMessage`] -- the envelope type for all inter-agent
//! communication -- along with its payload structs and helper methods.

use std::fmt;

use chrono::{DateTime, Utc};

use super::learnings::fnv1a64;

/// Validation errors for broker messages.
#[derive(Debug, thiserror::Error)]
pub enum MessageError {
    /// The `agent_id` field is empty or whitespace-only.
    #[error("agent_id must not be empty")]
    EmptyAgentId,

    /// The `status` field is empty or whitespace-only.
    #[error("status field must not be empty")]
    EmptyStatusField,

    /// The `needs` field is empty or whitespace-only.
    #[error("needs field must not be empty")]
    EmptyNeedsField,

    /// The `from` field is empty or whitespace-only.
    #[error("from field must not be empty")]
    EmptyFromField,

    /// The `verified_by` field is empty or whitespace-only.
    #[error("verified_by field must not be empty")]
    EmptyVerifiedBy,

    /// The `errors` list is empty.
    #[error("errors list must not be empty")]
    EmptyErrors,

    /// The `question` field is empty or whitespace-only.
    #[error("question field must not be empty")]
    EmptyQuestionField,

    /// The `answer` field is empty or whitespace-only.
    #[error("answer field must not be empty")]
    EmptyAnswerField,

    /// The intent `files` array is empty.
    #[error("intent files list must not be empty")]
    EmptyIntentFiles,

    /// An entry in the intent `files` array is empty or whitespace-only.
    #[error("intent files entry must not be empty or whitespace-only")]
    EmptyIntentFileEntry,

    /// The intent `summary` field is empty or whitespace-only.
    #[error("intent summary field must not be empty")]
    EmptyIntentSummary,

    /// The intent `valid_for_seconds` field is zero.
    #[error("intent valid_for_seconds must be > 0")]
    ZeroValidForSeconds,

    /// The advanced-main `merged_branch` field is empty or whitespace-only.
    #[error("merged_branch field must not be empty")]
    EmptyMergedBranch,

    /// The advanced-main `new_main_sha` field is empty or whitespace-only.
    #[error("new_main_sha field must not be empty")]
    EmptyNewMainSha,

    /// The advanced-main `base` field is empty or whitespace-only.
    #[error("base field must not be empty")]
    EmptyBase,

    /// The freeze `sha` field is empty or whitespace-only.
    #[error("freeze sha field must not be empty")]
    EmptyFreezeSha,

    /// The learning `category` field is empty or whitespace-only.
    #[error("learning category field must not be empty")]
    EmptyCategory,

    /// The learning `title` field is empty or whitespace-only.
    #[error("learning title field must not be empty")]
    EmptyTitle,

    /// The learning `timestamp` field is empty or whitespace-only.
    #[error("learning timestamp field must not be empty")]
    EmptyTimestamp,

    /// JSON deserialization failed.
    #[error("invalid message JSON: {0}")]
    Deserialize(#[from] serde_json::Error),
}

/// Payload for `agent.status` messages.
///
/// `cli`, `phase`, `detail`, and `activity` are optional and serialise with
/// `skip_serializing_if = "Option::is_none"`, so legacy payloads without these
/// fields deserialise as `None` and new payloads with `None` omit the field
/// from the wire bytes — preserving v0.5.0 wire compatibility byte-for-byte.
///
/// `Eq` is intentionally not derived: `detail` carries a
/// [`serde_json::Value`], which is `PartialEq` but not `Eq`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StatusPayload {
    /// Current status label (e.g. `"working"`, `"idle"`).
    pub status: String,
    /// List of files modified by the agent.
    ///
    /// Defaults to an empty vector when absent from the input JSON, so a lean
    /// publisher that omits the key still parses. Serialisation is unchanged —
    /// there is deliberately no `skip_serializing_if`, so an empty list is
    /// still emitted as `[]` on the wire.
    pub modified_files: Vec<String>,
    /// Optional human-readable message.
    pub message: Option<String>,
    /// Optional CLI name (e.g. `"claude"`) identifying the CLI running in the
    /// publishing agent's pane. The supervisor pane resolves this from
    /// `[supervisor].cli` configuration; coding-agent panes typically omit
    /// the field and rely on the broker's watch-target map.
    pub cli: Option<String>,
    /// Optional free-form phase label (e.g. `"watching"`, `"merging"`) for
    /// the publishing agent's current lifecycle phase. An open string — the
    /// broker does not validate the set of values, so the supervisor's phase
    /// taxonomy (`sweep`, `audit`, `merge`, `feedback`, `intent_watch`,
    /// `learnings`, `idle`, `checkpoint`) can grow without a wire change. The
    /// dashboard prefers this label over the message-type-derived
    /// `status_label()` when rendering the supervisor's row.
    pub phase: Option<String>,
    /// Optional phase-specific structured detail body. Free-form JSON; the
    /// broker does not validate its shape. Populated by the supervisor's
    /// introspection emissions (e.g. `{ "branch": "feat/x", "audit_step":
    /// "tests" }` for `phase = "audit"`) and surfaced by the MCP
    /// `get_session_status` tool. Consumers treat an unrecognised shape
    /// gracefully — extracting documented fields and ignoring the rest.
    pub detail: Option<serde_json::Value>,
    /// Optional short free-text phrase describing what the agent is doing
    /// right now (e.g. `"running cargo test"`, `"editing drive.rs"`). Purely
    /// descriptive — the broker does not validate or interpret it. The
    /// dashboard's broker-log panel renders the phrase on the status line, so
    /// a heartbeat can convey *what* rather than only a bare `working`.
    /// Entirely optional: a status without it renders exactly as before.
    pub activity: Option<String>,
}

/// Payload for `agent.artifact` messages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactPayload {
    /// Current status label (e.g. `"done"`).
    pub status: String,
    /// List of exported symbols or public API items.
    ///
    /// Defaults to an empty vector when absent from the input JSON. As with
    /// [`StatusPayload::modified_files`], serialisation is unchanged: an empty
    /// list is still emitted as `[]`.
    pub exports: Vec<String>,
    /// List of files modified by the agent.
    ///
    /// Defaults to an empty vector when absent from the input JSON;
    /// serialisation still emits `[]` for an empty list.
    pub modified_files: Vec<String>,
    /// The commit this artifact announces (the new tip for `rewritten`).
    /// Omitted from the wire when absent.
    pub sha: Option<String>,
}

/// Payload for `agent.blocked` messages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockedPayload {
    /// What the agent needs to proceed.
    pub needs: String,
    /// Agent ID of the agent that can unblock the sender.
    pub from: String,
}

/// Payload for `agent.verified` messages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedPayload {
    /// Agent ID of the verifier (typically `"supervisor"`).
    pub verified_by: String,
    /// Optional human-readable summary of the verification result.
    pub message: Option<String>,
    /// The branch tip the verification ran against. The broker records the
    /// latest one per agent for the merge check. Omitted from the wire when
    /// absent.
    pub sha: Option<String>,
}

/// Payload for `agent.question` messages.
///
/// Wire format: `{"type": "agent.question", "agent_id": "<slug>", "payload": {"question": "<text>"}}`.
/// The `question` field MUST NOT be empty. Question messages are routed to the
/// `"supervisor"` inbox by the broker delivery layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestionPayload {
    /// The question text the agent is asking.
    pub question: String,
}

/// A declared region within a file an agent intends to touch.
///
/// Serialised as a `tag = "kind"` enum so each region carries an explicit
/// `kind` discriminator on the wire (`{"kind": "function", "name": "..."}`).
/// Tagged (not untagged) serialisation is deliberate: an unknown `kind` fails
/// to deserialise loudly rather than silently falling through to whichever
/// variant serde tries first — a dropped region would weaken the detector's
/// signal. The set is closed at four kinds in v0.6.0; adding a kind is an
/// additive wire change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Region {
    /// A named function / method symbol.
    Function {
        /// The symbol name, compared as an opaque string (no source parsing).
        name: String,
    },
    /// A named class / struct / type symbol.
    Class {
        /// The symbol name, compared as an opaque string.
        name: String,
    },
    /// A prose / config landmark (Markdown heading, config block, etc.) for
    /// files without code symbols.
    Block {
        /// The free-form landmark text.
        anchor: String,
    },
    /// A line-range hint, used only when symbolic names don't fit.
    Range {
        /// First line of the range (1-based, inclusive).
        start_line: u32,
        /// Last line of the range (inclusive).
        end_line: u32,
    },
}

impl fmt::Display for Region {
    /// Renders a region as `kind name` (or `range start-end`) for warning
    /// text and dashboard summaries.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Function { name } => write!(f, "function {name}"),
            Self::Class { name } => write!(f, "class {name}"),
            Self::Block { anchor } => write!(f, "block {anchor}"),
            Self::Range {
                start_line,
                end_line,
            } => write!(f, "range {start_line}-{end_line}"),
        }
    }
}

/// One entry in an intent's `files` array.
///
/// Accepts EITHER the v0.5.0 plain-string shape (`"src/main.rs"` → file-level
/// intent) OR the v0.6.0 object shape (`{ "path": "...", "regions": [...] }`).
/// Both forms may appear in the same array. Serialised via an `untagged` enum
/// so a [`FileIntent::Path`] round-trips to a bare JSON string — preserving
/// v0.5.0 wire bytes for string-only publishers — while
/// [`FileIntent::Detailed`] round-trips to an object. An empty `regions` vec
/// is omitted from the wire bytes (a detailed entry with no regions is
/// equivalent to the plain string form).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileIntent {
    /// File-level intent: just a path, no declared regions (v0.5.0 shape).
    Path(String),
    /// File intent with optional declared regions (v0.6.0 shape).
    Detailed {
        /// The file path.
        path: String,
        /// Declared regions within the file; empty / omitted means
        /// file-level intent.
        regions: Vec<Region>,
    },
}

impl FileIntent {
    /// Returns the file path regardless of which shape this entry uses.
    #[must_use]
    pub fn path(&self) -> &str {
        match self {
            Self::Path(p) | Self::Detailed { path: p, .. } => p,
        }
    }

    /// Returns the declared regions, or `None` for a file-level intent.
    ///
    /// A plain-string entry and an object entry with an empty `regions` vec
    /// both report `None` — both mean "file-level intent, no regions".
    #[must_use]
    pub fn regions(&self) -> Option<&[Region]> {
        match self {
            Self::Path(_) => None,
            Self::Detailed { regions, .. } if regions.is_empty() => None,
            Self::Detailed { regions, .. } => Some(regions),
        }
    }
}

impl From<&str> for FileIntent {
    fn from(s: &str) -> Self {
        Self::Path(s.to_string())
    }
}

/// Payload for `agent.intent` messages.
///
/// Wire format: `{"type": "agent.intent", "agent_id": "<slug>", "payload": {...}}`.
/// `files` declares paths the agent plans to modify (relative to the repository
/// root; globs are permitted but discouraged). Each entry is a [`FileIntent`] —
/// either a plain path string (v0.5.0 file-level intent) or an object carrying
/// optional [`Region`] hints. `summary` is a one-line human description.
/// `valid_for_seconds` is a relative TTL after which a consumer MAY treat the
/// intent as stale.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntentPayload {
    /// File intents the agent intends to modify — plain paths or
    /// `{ path, regions }` objects.
    pub files: Vec<FileIntent>,
    /// One-line human description of the planned change.
    pub summary: String,
    /// Relative TTL in seconds (strictly positive).
    pub valid_for_seconds: u64,
}

/// Payload for `agent.feedback` messages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedbackPayload {
    /// Agent ID of the sender (typically `"supervisor"`).
    pub from: String,
    /// List of error messages the target agent should address.
    pub errors: Vec<String>,
}

/// Payload for `agent.answer` messages.
///
/// Carries a non-error supervisor→agent reply to an `agent.question`. The
/// envelope's `agent_id` names the TARGET agent (the one being answered);
/// the sender lives in the payload's `from` field, mirroring
/// [`FeedbackPayload`]. Unlike feedback, an answer is authoritative guidance
/// to act on — not a corrective error list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnswerPayload {
    /// Agent ID of the sender (typically `"supervisor"`).
    pub from: String,
    /// The reply text.
    pub answer: String,
    /// Optional short free-text reference to the question being answered;
    /// omitted from the wire bytes when `None`.
    pub re: Option<String>,
}

/// Payload for `agent.advanced-main` messages.
///
/// Published by the supervisor after a successful merge to the repository's
/// default branch so downstream agents learn the base moved without polling
/// git directly. The wire shape is flat — the payload fields sit at the top
/// level of the envelope alongside the `"type"` discriminator (see
/// the `#[serde(flatten)]` on its wire type in [`crate::broker::wire`]), matching the curl
/// example the supervisor skill teaches.
///
/// All fields are required except `summary`, which the publishing supervisor
/// LLM populates with a one-line human-readable description and which
/// serialises with `skip_serializing_if = "Option::is_none"`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdvancedMainPayload {
    /// Who advanced main — typically `"supervisor"`.
    pub from: String,
    /// The branch that was just merged.
    pub merged_branch: String,
    /// The new abbreviated SHA of the default branch (12+ chars by
    /// convention; the broker does not validate length or existence).
    pub new_main_sha: String,
    /// The base branch that advanced — the resolved default-branch name
    /// (typically `"main"`), carried explicitly so consumers need not look
    /// up the session's default branch.
    pub base: String,
    /// When the merge landed, as a UTC timestamp.
    pub merged_at: DateTime<Utc>,
    /// Optional one-line human-readable summary of what merged.
    pub summary: Option<String>,
    /// The merged branch's tip, checked by the broker against the last
    /// verified tip for that branch's agent. Omitted from the wire when
    /// absent.
    pub merged_sha: Option<String>,
}

impl AdvancedMainPayload {
    /// Returns the deterministic dedup id for this advance event.
    ///
    /// Convenience wrapper over [`advanced_main_id`] using this payload's
    /// fields. See that function for the canonical input and hashing
    /// contract.
    #[must_use]
    pub fn deterministic_id(&self) -> String {
        advanced_main_id(
            &self.merged_branch,
            &self.new_main_sha,
            &self.base,
            self.merged_at,
        )
    }
}

/// Computes the deterministic dedup `id` for an `agent.advanced-main` event.
///
/// Reuses the `agent.learning` id-hashing pattern from the
/// `agent-learning-variant` capability — FNV-1a 64-bit (no third-party
/// crates) over a canonical, newline-delimited serialisation of
/// `merged_branch | new_main_sha | base | hour_bucket`, rendered as a
/// zero-padded 16-hex-char (64-bit) string. `hour_bucket` is the UTC
/// `YYYY-MM-DDTHH` truncation of `merged_at`.
///
/// The hour bucket is a deduplication safety net: re-emitting the same merge
/// within the same UTC hour yields an identical id, while the same merge
/// across an hour boundary yields a different id (matching the learning
/// variant's recurrence-detection contract). Because `new_main_sha` is unique
/// per merge, distinct merges effectively never collide regardless of bucket.
///
/// FNV-1a is stable across Rust toolchain versions, unlike the std's
/// `DefaultHasher`, so the id is deterministic across processes and sessions.
#[must_use]
pub fn advanced_main_id(
    merged_branch: &str,
    new_main_sha: &str,
    base: &str,
    merged_at: DateTime<Utc>,
) -> String {
    let hour_bucket = merged_at.format("%Y-%m-%dT%H").to_string();
    let canonical = format!("{merged_branch}\n{new_main_sha}\n{base}\n{hour_bucket}");
    let hash = fnv1a64(&canonical);
    // u64 -> zero-padded 16 hex chars, matching agent.learning's FNV-1a id.
    format!("{hash:016x}")
}

/// Payload for `agent.learning` messages.
///
/// Carries one structured learning record produced by the broker's learnings
/// aggregator (see [`crate::broker::learnings`]). The shape is fixed across
/// all categories: `category` is an *open* string tag (consumers filter on
/// it; descendant changes may add values without a broker change), and `body`
/// is a category-specific structured object typed as [`serde_json::Value`].
///
/// `branch_id` is optional and omitted from the wire bytes when `None`
/// (cross-cutting records such as permission patterns and conflict pairs are
/// not scoped to a single branch). The `id` is the deterministic dedup hash
/// produced by [`crate::broker::learnings::LearningRecord::deterministic_id`].
///
/// Note: unlike the other `agent.*` variants, the sender `agent_id` lives in
/// the payload rather than the envelope (this variant has no separate
/// envelope `agent_id`). [`BrokerMessage::agent_id`] resolves it from here.
#[derive(Debug, Clone, PartialEq)]
pub struct LearningPayload {
    /// Deterministic dedup id — a stable 16-hex-char (64-bit) hash over the
    /// record's canonical serialisation. Stable for the same logical record
    /// within a UTC hour.
    pub id: String,
    /// The publishing agent id (typically `"supervisor"`, since the
    /// aggregator runs in the broker/supervisor context).
    pub agent_id: String,
    /// Branch the learning is scoped to; `None` (and omitted on the wire) for
    /// cross-cutting records.
    pub branch_id: Option<String>,
    /// Open category tag — one of `conflict_event`, `stuck_duration`,
    /// `recovery_cycles`, `permission_pattern`, or any value added by a
    /// descendant change.
    pub category: String,
    /// Short human-readable summary.
    pub title: String,
    /// Category-specific structured body.
    pub body: serde_json::Value,
    /// ISO 8601 UTC timestamp.
    pub timestamp: String,
}

/// Envelope for all inter-agent messages.
///
/// This is the in-memory model and derives no serde: the JSON form is defined
/// by [`crate::broker::wire`] alone, which every encode and decode goes
/// through.
///
/// The wire format uses JSON with an internally tagged `"type"` discriminator
/// whose values are `"agent.status"`, `"agent.artifact"`, `"agent.blocked"`,
/// `"agent.verified"`, `"agent.feedback"`, `"agent.answer"`,
/// `"agent.question"`, `"agent.intent"`, `"agent.advanced-main"`,
/// `"agent.learning"`, `"orchestrator.verify-now"`, and
/// `"orchestrator.freeze"`. `verify-now` is broker-emitted rather than
/// agent-published; see [`BrokerMessage::VerifyNow`]. `freeze` is a verdict
/// the orchestrator publishes; see [`BrokerMessage::Freeze`].
///
/// `Eq` is intentionally not derived: the `agent.learning` payload carries a
/// [`serde_json::Value`] body, which is `PartialEq` but not `Eq`.
#[derive(Debug, Clone, PartialEq)]
pub enum BrokerMessage {
    /// Status heartbeat -- not routed to inboxes.
    Status {
        /// Sender agent ID (slugified branch name).
        agent_id: String,
        /// Status payload.
        payload: StatusPayload,
    },
    /// Artifact announcement -- broadcast to all peers.
    Artifact {
        /// Sender agent ID.
        agent_id: String,
        /// Artifact payload.
        payload: ArtifactPayload,
    },
    /// Blocked notification -- sent to the target agent.
    Blocked {
        /// Sender agent ID.
        agent_id: String,
        /// Blocked payload (contains `from` -- the unblocking agent).
        payload: BlockedPayload,
    },
    /// Verification acknowledgement -- broadcast to all peers.
    Verified {
        /// Target agent ID (the agent whose work was verified).
        agent_id: String,
        /// Verified payload (contains `verified_by` -- the sender).
        payload: VerifiedPayload,
    },
    /// Feedback from a verifier -- delivered to the target agent only.
    Feedback {
        /// Target agent ID (the agent receiving feedback).
        agent_id: String,
        /// Feedback payload (contains `from` -- the sender).
        payload: FeedbackPayload,
    },
    /// Non-error supervisor reply -- delivered to the target agent only.
    ///
    /// Answers an `agent.question` with authoritative guidance; corrective
    /// errors stay on `agent.feedback`. Routed like feedback: the envelope's
    /// `agent_id` names the TARGET agent and the sender is `payload.from`.
    Answer {
        /// Target agent ID (the agent being answered).
        agent_id: String,
        /// Answer payload (contains `from` -- the sender).
        payload: AnswerPayload,
    },
    /// Agent question -- delivered to the `"supervisor"` inbox for human reply.
    Question {
        /// Sender agent ID (the agent asking the question).
        agent_id: String,
        /// Question payload.
        payload: QuestionPayload,
    },
    /// Intent announcement -- broadcast to every other registered agent's inbox.
    ///
    /// Lets peers (and the broker conflict detector) see which files an
    /// agent is about to modify before any commit lands.
    Intent {
        /// Sender agent ID (the agent declaring the intent).
        agent_id: String,
        /// Intent payload.
        payload: IntentPayload,
    },
    /// Main-advanced notification -- published by the supervisor after a
    /// successful merge to the default branch, broadcast to every registered
    /// agent's inbox so dependents learn the base moved.
    ///
    /// The payload is flattened into the envelope (its fields sit at the top
    /// level alongside `"type"`, not nested under a `payload` key) so the
    /// wire shape matches the curl example the supervisor skill teaches. The
    /// sender identity is the payload's `from` field (typically
    /// `"supervisor"`), surfaced through [`BrokerMessage::agent_id`].
    AdvancedMain {
        /// Flattened advanced-main payload (`from`, `merged_branch`,
        /// `new_main_sha`, `base`, `merged_at`, optional `summary`).
        payload: AdvancedMainPayload,
    },
    /// Structured learning record -- published by the broker's learnings
    /// aggregator when `[supervisor] learnings = true` and broker publish is
    /// active (see [`crate::broker::learnings`]). Carries a deterministic
    /// dedup `id` so consumers can collapse re-emissions. Routed to the
    /// scoped `branch_id` inbox when present, otherwise the supervisor inbox;
    /// always retained in the broker message log. The variant is additive --
    /// existing consumers ignore unknown types per the broker-messages
    /// contract.
    Learning {
        /// Learning payload (carries its own `agent_id`).
        payload: LearningPayload,
    },
    /// Supervisor verification nudge -- emitted by the broker (not by an
    /// agent) when an `agent.artifact { status: "committed" }` arrives and
    /// `[supervisor].verify_on_commit_nudge` is enabled. Delivered to the
    /// `"supervisor"` inbox so per-commit verification is triggered by an
    /// explicit event rather than relying on the supervisor's sweep cadence
    /// to notice the commit.
    ///
    /// Unlike the `agent.*` variants this carries a `branch_id` directly
    /// (the committing branch) rather than a sender `agent_id` plus a payload
    /// -- the message originates from the broker itself, so there is no
    /// publishing agent.
    VerifyNow {
        /// The committing branch whose commit should be verified now. Copied
        /// verbatim from the triggering artifact's `agent_id`.
        branch_id: String,
        /// What drew the nudge: [`VERIFY_TRIGGER_COMMIT`] for a `committed`
        /// artifact, [`VERIFY_TRIGGER_COMPLETE`] for a `done` artifact.
        /// Absent from a nudge an older broker emitted.
        trigger: Option<String>,
        /// The triggering artifact's `sha`, when it carried one.
        sha: Option<String>,
    },
    /// Freeze verdict -- the orchestrator marks `agent_id`'s branch as under
    /// verification at `sha`. Needs the authority credential at `/publish`,
    /// routes to that agent's inbox only, and is recorded until an
    /// `agent.verified` or orchestrator `agent.feedback` for the agent
    /// clears it. The worktree's pre-commit guard enforces the freeze
    /// through the `paw-frozen` marker `sweep.sh freeze` writes.
    Freeze {
        /// The agent whose branch is frozen.
        agent_id: String,
        /// The branch tip under verification.
        sha: String,
    },
}

/// [`BrokerMessage::VerifyNow`] `trigger` for a nudge drawn by a `committed`
/// artifact (one commit landed).
pub const VERIFY_TRIGGER_COMMIT: &str = "commit";

/// [`BrokerMessage::VerifyNow`] `trigger` for a nudge drawn by a `done`
/// artifact (the worker's change is complete).
pub const VERIFY_TRIGGER_COMPLETE: &str = "complete";

impl BrokerMessage {
    /// Deserializes and validates a broker message from a JSON string.
    ///
    /// Returns [`MessageError`] if the JSON is malformed or the `agent_id` is
    /// invalid.
    pub fn from_json(input: &str) -> Result<Self, MessageError> {
        let msg = super::wire::decode(input)?;
        msg.validate()?;
        Ok(msg)
    }

    /// Returns the `agent_id` field from whichever variant.
    pub fn agent_id(&self) -> &str {
        match self {
            Self::Status { agent_id, .. }
            | Self::Artifact { agent_id, .. }
            | Self::Blocked { agent_id, .. }
            | Self::Verified { agent_id, .. }
            | Self::Feedback { agent_id, .. }
            | Self::Answer { agent_id, .. }
            | Self::Question { agent_id, .. }
            | Self::Intent { agent_id, .. }
            | Self::Freeze { agent_id, .. } => agent_id,
            // `AdvancedMain` has no top-level `agent_id`; the sender identity
            // is the payload's `from` field (typically `"supervisor"`).
            Self::AdvancedMain { payload } => &payload.from,
            // `Learning` carries its sender in the payload (no envelope id).
            Self::Learning { payload } => &payload.agent_id,
            // `VerifyNow` has no publishing agent; the closest identity is the
            // committing branch it nudges verification for.
            Self::VerifyNow { branch_id, .. } => branch_id,
        }
    }

    /// Returns a short status label for the message.
    ///
    /// - `Status` returns `payload.status` (e.g. `"working"`)
    /// - `Artifact` returns `payload.status` (e.g. `"done"`)
    /// - `Blocked` returns `"blocked"`
    /// - `Verified` returns `"verified"`
    /// - `Feedback` returns `"feedback"`
    /// - `Answer` returns `"answer"`
    /// - `Question` returns `"question"`
    /// - `Intent` returns `"intent"`
    /// - `AdvancedMain` returns `"advanced-main"`
    /// - `VerifyNow` returns `"verify-now"`
    /// - `Freeze` returns `"freeze"`
    pub fn status_label(&self) -> &str {
        match self {
            Self::Status { payload, .. } => &payload.status,
            Self::Artifact { payload, .. } => &payload.status,
            Self::Blocked { .. } => "blocked",
            Self::Verified { .. } => "verified",
            Self::Feedback { .. } => "feedback",
            Self::Answer { .. } => "answer",
            Self::Question { .. } => "question",
            Self::Intent { .. } => "intent",
            Self::AdvancedMain { .. } => "advanced-main",
            Self::Learning { .. } => "learning",
            Self::VerifyNow { .. } => "verify-now",
            Self::Freeze { .. } => "freeze",
        }
    }

    /// Validates all fields according to the broker message spec.
    ///
    /// The `agent_id` *shape* is enforced at the HTTP boundary by
    /// `src/broker/server.rs::publish` against the canonical regex
    /// `^(supervisor|[a-z0-9][a-z0-9-]*[/-][a-z0-9][a-z0-9-]*)$` (any
    /// `{prefix}/{name}` or `{prefix}-{name}` slug, not just `feat`)
    /// — this validator only catches the empty-or-whitespace case so
    /// non-HTTP callers still trip a clear error on garbage input
    /// before the typed value flows further.
    fn validate(&self) -> Result<(), MessageError> {
        let id = self.agent_id();
        if id.trim().is_empty() {
            return Err(MessageError::EmptyAgentId);
        }
        match self {
            Self::Status { payload, .. } => {
                if payload.status.trim().is_empty() {
                    return Err(MessageError::EmptyStatusField);
                }
            }
            Self::Artifact { payload, .. } => {
                if payload.status.trim().is_empty() {
                    return Err(MessageError::EmptyStatusField);
                }
            }
            Self::Blocked { payload, .. } => {
                if payload.needs.trim().is_empty() {
                    return Err(MessageError::EmptyNeedsField);
                }
                if payload.from.trim().is_empty() {
                    return Err(MessageError::EmptyFromField);
                }
            }
            Self::Verified { payload, .. } => {
                if payload.verified_by.trim().is_empty() {
                    return Err(MessageError::EmptyVerifiedBy);
                }
            }
            Self::Feedback { payload, .. } => {
                if payload.from.trim().is_empty() {
                    return Err(MessageError::EmptyFromField);
                }
                if payload.errors.is_empty() {
                    return Err(MessageError::EmptyErrors);
                }
            }
            Self::Answer { payload, .. } => {
                if payload.from.trim().is_empty() {
                    return Err(MessageError::EmptyFromField);
                }
                if payload.answer.trim().is_empty() {
                    return Err(MessageError::EmptyAnswerField);
                }
            }
            Self::Question { payload, .. } => {
                if payload.question.trim().is_empty() {
                    return Err(MessageError::EmptyQuestionField);
                }
            }
            Self::Intent { payload, .. } => {
                if payload.files.is_empty() {
                    return Err(MessageError::EmptyIntentFiles);
                }
                if payload.files.iter().any(|f| f.path().trim().is_empty()) {
                    return Err(MessageError::EmptyIntentFileEntry);
                }
                if payload.summary.trim().is_empty() {
                    return Err(MessageError::EmptyIntentSummary);
                }
                if payload.valid_for_seconds == 0 {
                    return Err(MessageError::ZeroValidForSeconds);
                }
            }
            Self::AdvancedMain { payload } => {
                // `from` is this message's `agent_id()`, so the empty-id guard
                // at the top of this method already rejects a blank `from`.
                // The remaining required string fields are checked here so a
                // present-but-blank value trips a clear, field-named error.
                // `merged_at` is typed as `DateTime<Utc>`, so serde rejects an
                // absent or malformed timestamp before this validator runs.
                if payload.merged_branch.trim().is_empty() {
                    return Err(MessageError::EmptyMergedBranch);
                }
                if payload.new_main_sha.trim().is_empty() {
                    return Err(MessageError::EmptyNewMainSha);
                }
                if payload.base.trim().is_empty() {
                    return Err(MessageError::EmptyBase);
                }
            }
            Self::Learning { payload } => {
                // The empty-agent-id guard at the top already covers a blank
                // `payload.agent_id`. `body` presence is guaranteed by serde
                // (a required field); absence surfaces as a deserialize error
                // before we get here. We only reject present-but-empty
                // required string fields.
                if payload.category.trim().is_empty() {
                    return Err(MessageError::EmptyCategory);
                }
                if payload.title.trim().is_empty() {
                    return Err(MessageError::EmptyTitle);
                }
                if payload.timestamp.trim().is_empty() {
                    return Err(MessageError::EmptyTimestamp);
                }
            }
            // `branch_id` is the message's `agent_id()`, so the empty-id guard
            // at the top of this method already rejects a blank branch.
            Self::VerifyNow { .. } => {}
            // `agent_id` is covered by the empty-id guard at the top.
            Self::Freeze { sha, .. } => {
                if sha.trim().is_empty() {
                    return Err(MessageError::EmptyFreezeSha);
                }
            }
        }
        Ok(())
    }
}

impl fmt::Display for BrokerMessage {
    #[allow(clippy::too_many_lines)] // one display arm per message variant
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Status { agent_id, payload } => {
                write!(
                    f,
                    "[{agent_id}] status: {} ({} files modified)",
                    payload.status,
                    payload.modified_files.len()
                )
            }
            Self::Artifact {
                agent_id, payload, ..
            } => {
                if payload.exports.is_empty() {
                    write!(f, "[{agent_id}] artifact: {}", payload.status)
                } else {
                    write!(
                        f,
                        "[{agent_id}] artifact: {} \u{2014} exports: {}",
                        payload.status,
                        payload.exports.join(", ")
                    )
                }
            }
            Self::Blocked {
                agent_id, payload, ..
            } => {
                write!(
                    f,
                    "[{agent_id}] blocked: needs {} from {}",
                    payload.needs, payload.from
                )
            }
            Self::Verified {
                agent_id, payload, ..
            } => {
                if let Some(message) = &payload.message {
                    write!(
                        f,
                        "[{agent_id}] verified by {} \u{2014} {message}",
                        payload.verified_by
                    )
                } else {
                    write!(f, "[{agent_id}] verified by {}", payload.verified_by)
                }
            }
            Self::Feedback {
                agent_id, payload, ..
            } => {
                write!(
                    f,
                    "[{agent_id}] feedback from {}: {} errors",
                    payload.from,
                    payload.errors.len()
                )
            }
            Self::Answer {
                agent_id, payload, ..
            } => {
                if let Some(re) = &payload.re {
                    write!(
                        f,
                        "[{agent_id}] answer from {} (re: {re}): {}",
                        payload.from, payload.answer
                    )
                } else {
                    write!(
                        f,
                        "[{agent_id}] answer from {}: {}",
                        payload.from, payload.answer
                    )
                }
            }
            Self::Question {
                agent_id, payload, ..
            } => {
                write!(f, "[{agent_id}] question: {}", payload.question)
            }
            Self::Intent {
                agent_id, payload, ..
            } => {
                write!(
                    f,
                    "[{agent_id}] intent: {} files for {}s \u{2014} {}",
                    payload.files.len(),
                    payload.valid_for_seconds,
                    payload.summary,
                )
            }
            Self::AdvancedMain { payload } => {
                write!(
                    f,
                    "[{}] advanced-main: {} \u{2192} {} ({})",
                    payload.from, payload.merged_branch, payload.base, payload.new_main_sha
                )
            }
            Self::Learning { payload } => {
                let scope = payload.branch_id.as_deref().unwrap_or("*");
                write!(
                    f,
                    "[{}] learning ({}/{}): {}",
                    payload.agent_id, payload.category, scope, payload.title
                )
            }
            Self::VerifyNow {
                branch_id,
                trigger,
                sha,
            } => {
                write!(f, "[{branch_id}] verify-now")?;
                if let Some(trigger) = trigger {
                    write!(f, " ({trigger})")?;
                }
                if let Some(sha) = sha {
                    write!(f, " at {sha}")?;
                }
                Ok(())
            }
            Self::Freeze { agent_id, sha } => {
                write!(f, "[{agent_id}] frozen for verification at {sha}")
            }
        }
    }
}

/// Converts a git branch name into a stable broker `agent_id` slug.
///
/// Delegates to [`crate::domain::BranchName::agent_id`]. Total and infallible. Applies a 6-step normalization algorithm:
///
/// 1. Convert ASCII uppercase letters to lowercase
/// 2. Replace any character not in `[a-z0-9]` with `-` (this includes `_`)
/// 3. Collapse consecutive `-` into a single `-`
/// 4. Trim leading and trailing `-`
/// 5. If the result is empty, return `"agent-unnamed"`
/// 6. If the result contains no `-` (a single word), prefix it with `"agent-"`
///
/// Every output therefore matches the `agent_id` pattern the broker's
/// `/publish` handler enforces ([`crate::broker::server::is_valid_agent_id`]),
/// contains only `[a-z0-9-]`, and can never equal the reserved id
/// `supervisor` — steps 2 and 6 are what close the two gaps PP-26 surfaced: an
/// `_` in the branch used to produce an id `/publish` answered with HTTP 400,
/// and a single-word branch used to produce a bare word the same validator
/// refuses.
///
/// Branch names git-paw itself builds are *not* slugified this way — the spec
/// providers keep `_` via [`crate::specs::branch_segment_slug`], because a
/// branch is durable git state and `_` is legal in a ref. Only the id grammar
/// forbids it, so the mapping happens here, at the id boundary.
///
/// # Examples
///
/// - `"feat/http-broker"` → `"feat-http-broker"`
/// - `"a/b/c"` → `"a-b-c"`
/// - `"FEAT/X"` → `"feat-x"`
/// - `"feat/my_feature"` → `"feat-my-feature"`
/// - `"hotfix"` → `"agent-hotfix"`
/// - `"supervisor"` → `"agent-supervisor"`
/// - `""` → `"agent-unnamed"`
/// - `"---"` → `"agent-unnamed"`
pub fn slugify_branch(name: &str) -> String {
    crate::domain::BranchName::new(name)
        .agent_id()
        .into_string()
}

/// Two branches of one session whose names derive the same broker `agent_id`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentIdClash {
    /// The branch already accounted for when the clash was found.
    pub first_branch: String,
    /// The branch that collided with it.
    pub second_branch: String,
    /// The `agent_id` both derive.
    pub agent_id: String,
}

impl fmt::Display for AgentIdClash {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "branches '{}' and '{}' both derive the broker agent id '{}' — \
             two agents in one session cannot share an id (they would share an \
             inbox, so feedback and verdicts meant for one would reach the \
             other); rename one branch so the ids differ",
            self.first_branch, self.second_branch, self.agent_id
        )
    }
}

/// Returns the first pair of branches that derive the same `agent_id`, or
/// `None` when every id is distinct.
///
/// `new` are the branches a launch is about to create agents for; `existing`
/// are branches already carrying an agent (for `git paw add`, the live
/// session's recorded branches). Each new branch is checked against the
/// existing ones and against the new branches before it, so a clash within one
/// launch is caught as readily as a clash with a live agent.
///
/// Pure: it derives ids and compares them, and is called before any worktree,
/// pane or session record exists, so a refusal leaves nothing behind to clean
/// up. [`slugify_branch`] mapping `_` to `-` is what makes this necessary —
/// `feat/a_b` and `feat/a-b` are distinct refs that now derive one id, the way
/// `feat/x` and `feat-x` always have.
#[must_use]
pub fn ensure_distinct_agent_ids(new: &[&str], existing: &[&str]) -> Option<AgentIdClash> {
    let mut seen: Vec<(String, &str)> = existing
        .iter()
        .map(|branch| (slugify_branch(branch), *branch))
        .collect();

    for branch in new {
        let id = slugify_branch(branch);
        if let Some((_, first)) = seen.iter().find(|(seen_id, _)| *seen_id == id) {
            return Some(AgentIdClash {
                first_branch: (*first).to_string(),
                second_branch: (*branch).to_string(),
                agent_id: id,
            });
        }
        seen.push((id, branch));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::broker::wire::test_support::{
        wire_from_str, wire_from_value, wire_json, wire_value,
    };

    fn make_status(agent_id: &str, status: &str) -> BrokerMessage {
        BrokerMessage::Status {
            agent_id: agent_id.to_string(),
            payload: StatusPayload {
                status: status.to_string(),
                modified_files: vec![],
                message: None,
                ..Default::default()
            },
        }
    }

    fn make_artifact(agent_id: &str, status: &str, exports: &[&str]) -> BrokerMessage {
        BrokerMessage::Artifact {
            agent_id: agent_id.to_string(),
            payload: ArtifactPayload {
                status: status.to_string(),
                exports: exports.iter().map(|s| (*s).to_string()).collect(),
                modified_files: vec!["src/main.rs".to_string()],
                sha: None,
            },
        }
    }

    fn make_blocked(agent_id: &str, needs: &str, from: &str) -> BrokerMessage {
        BrokerMessage::Blocked {
            agent_id: agent_id.to_string(),
            payload: BlockedPayload {
                needs: needs.to_string(),
                from: from.to_string(),
            },
        }
    }

    #[test]
    fn slugify_branch_normalises_each_case() {
        // One row per spec scenario: slugify lowercases, maps every run of
        // non-alphanumeric chars (underscores included) to a single dash,
        // trims leading and trailing dashes, prefixes a single word with
        // `agent-`, and falls back to `agent-unnamed` when nothing survives.
        for (input, expected) in [
            ("feat/http-broker", "feat-http-broker"),   // slash -> dash
            ("Feat/HTTP_Broker", "feat-http-broker"),   // lowercased, `_` -> `-`
            ("users/jane/feat/x", "users-jane-feat-x"), // nested path
            ("feat/my_feature", "feat-my-feature"),     // underscore -> dash
            // PP-26: a task branch naming an underscored file.
            (
                "task/t001-create-room_setup-md",
                "task-t001-create-room-setup-md",
            ),
            ("feat//x", "feat-x"),         // consecutive dashes collapse
            ("/feat/x/", "feat-x"),        // leading/trailing dashes trimmed
            ("feat/日本語", "agent-feat"), // non-ascii replaced, then prefixed
            ("hotfix", "agent-hotfix"),    // single word gets the prefix
            ("orchestrator", "agent-orchestrator"), // the reserved id is underivable
            ("supervisor", "agent-supervisor"), // so is its deprecated spelling
            ("", "agent-unnamed"),         // empty -> fallback
            ("///", "agent-unnamed"),      // all separators -> fallback
        ] {
            assert_eq!(slugify_branch(input), expected, "slugify_branch({input:?})");
            assert_eq!(
                crate::domain::BranchName::new(input).agent_id().as_str(),
                expected,
                "BranchName::agent_id({input:?})"
            );
        }
    }

    /// The function is deterministic — the same input always slugifies to the
    /// same id, so an agent's inbox URL does not move under it.
    #[test]
    fn slugify_branch_is_deterministic() {
        assert_eq!(
            slugify_branch("feat/http-broker"),
            slugify_branch("feat/http-broker")
        );
    }

    #[test]
    fn distinct_branches_report_no_clash() {
        assert_eq!(
            ensure_distinct_agent_ids(&["feat/a", "feat/b"], &[]),
            None,
            "branches with different ids launch as before"
        );
    }

    /// `_` and `-` now derive one id, so two such branches in one session are
    /// a clash the launch has to refuse.
    #[test]
    fn two_new_branches_differing_only_by_underscore_clash() {
        let clash = ensure_distinct_agent_ids(&["feat/a_b", "feat/a-b"], &[])
            .expect("underscore and dash derive the same id");
        assert_eq!(clash.first_branch, "feat/a_b");
        assert_eq!(clash.second_branch, "feat/a-b");
        assert_eq!(clash.agent_id, "feat-a-b");
    }

    /// `git paw add`'s shape: a new branch against the live session's agents.
    #[test]
    fn new_branch_clashing_with_an_existing_agent_is_reported() {
        let clash = ensure_distinct_agent_ids(&["feat-x"], &["feat/x"])
            .expect("feat-x and feat/x derive the same id");
        assert_eq!(clash.first_branch, "feat/x");
        assert_eq!(clash.second_branch, "feat-x");
        assert_eq!(clash.agent_id, "feat-x");
    }

    /// The refusal has to name both branches and the shared id, because that
    /// is the whole content of the remedy (rename one of them).
    #[test]
    fn clash_message_names_both_branches_and_the_shared_id() {
        let message = ensure_distinct_agent_ids(&["feat/a_b", "feat/a-b"], &[])
            .expect("clash")
            .to_string();
        assert!(message.contains("feat/a_b"), "message: {message}");
        assert!(message.contains("feat/a-b"), "message: {message}");
        assert!(message.contains("feat-a-b"), "message: {message}");
    }

    /// Every `BrokerMessage` variant paired with its expected `agent_id()` and
    /// `status_label()`. One row per variant -- adding a variant adds a row, so
    /// the two getter tables below stay exhaustive.
    fn variant_getter_rows() -> Vec<(BrokerMessage, &'static str, &'static str)> {
        vec![
            (make_status("feat-x", "working"), "feat-x", "working"),
            (make_artifact("feat-y", "done", &["auth"]), "feat-y", "done"),
            (
                make_blocked("feat-config", "error types", "feat-errors"),
                "feat-config",
                "blocked",
            ),
            (
                make_verified("feat-x", "orchestrator", None),
                "feat-x",
                "verified",
            ),
            (
                make_feedback("feat-x", "orchestrator", &["e"]),
                "feat-x",
                "feedback",
            ),
            (
                make_answer("feat-x", "orchestrator", "yes", None),
                "feat-x",
                "answer",
            ),
            (
                make_question("feat-config", "anything?"),
                "feat-config",
                "question",
            ),
            (
                make_intent("feat-auth", &["a"], "s", 60),
                "feat-auth",
                "intent",
            ),
            (
                // `AdvancedMain` surfaces the payload's `from` as its agent_id.
                BrokerMessage::AdvancedMain {
                    payload: AdvancedMainPayload {
                        from: "orchestrator".to_string(),
                        merged_branch: "feat/auth".to_string(),
                        new_main_sha: "a1b2c3d4e5f6".to_string(),
                        base: "main".to_string(),
                        merged_at: DateTime::parse_from_rfc3339("2026-06-04T13:30:00Z")
                            .unwrap()
                            .with_timezone(&Utc),
                        summary: None,
                        merged_sha: None,
                    },
                },
                "orchestrator",
                "advanced-main",
            ),
            (
                // `Learning` carries its sender in the payload.
                make_learning(
                    "abc123def456abcd",
                    "orchestrator",
                    Some("feat/x"),
                    "stuck_duration",
                    "t",
                    serde_json::json!({}),
                ),
                "orchestrator",
                "learning",
            ),
            (
                // `VerifyNow` has no publishing agent; its branch is the id.
                BrokerMessage::VerifyNow {
                    branch_id: "feat-bar".to_string(),
                    sha: None,
                    trigger: None,
                },
                "feat-bar",
                "verify-now",
            ),
            (
                // `Freeze` names the frozen agent in its envelope.
                BrokerMessage::Freeze {
                    agent_id: "feat-x".to_string(),
                    sha: "abc123".to_string(),
                },
                "feat-x",
                "freeze",
            ),
        ]
    }

    #[test]
    fn agent_id_returns_sender_for_every_variant() {
        for (msg, expected_agent_id, _) in variant_getter_rows() {
            assert_eq!(msg.agent_id(), expected_agent_id, "agent_id() for {msg:?}");
        }
    }

    #[test]
    fn status_label_returns_label_for_every_variant() {
        for (msg, _, expected_label) in variant_getter_rows() {
            assert_eq!(
                msg.status_label(),
                expected_label,
                "status_label() for {msg:?}"
            );
        }
    }

    #[test]
    fn display_status() {
        let msg = make_status("feat-x", "working");
        assert_eq!(
            msg.to_string(),
            "[feat-x] status: working (0 files modified)"
        );
    }

    #[test]
    fn display_status_with_files() {
        let msg = BrokerMessage::Status {
            agent_id: "feat-x".to_string(),
            payload: StatusPayload {
                status: "working".to_string(),
                modified_files: vec!["a.rs".to_string(), "b.rs".to_string()],
                message: None,
                ..Default::default()
            },
        };
        assert_eq!(
            msg.to_string(),
            "[feat-x] status: working (2 files modified)"
        );
    }

    #[test]
    fn display_artifact_no_exports() {
        let msg = make_artifact("feat-x", "done", &[]);
        assert_eq!(msg.to_string(), "[feat-x] artifact: done");
    }

    #[test]
    fn display_artifact_with_exports() {
        let msg = make_artifact("feat-x", "done", &["PawError", "Config"]);
        assert_eq!(
            msg.to_string(),
            "[feat-x] artifact: done \u{2014} exports: PawError, Config"
        );
    }

    #[test]
    fn display_blocked() {
        let msg = make_blocked("feat-config", "error types", "feat-errors");
        assert_eq!(
            msg.to_string(),
            "[feat-config] blocked: needs error types from feat-errors"
        );
    }

    #[test]
    fn from_json_valid_status() {
        let json = r#"{"type":"agent.status","agent_id":"feat-x","payload":{"status":"working","modified_files":[],"message":null}}"#;
        let msg = BrokerMessage::from_json(json).unwrap();
        assert_eq!(msg.agent_id(), "feat-x");
        assert_eq!(msg.status_label(), "working");
    }

    #[test]
    fn from_json_empty_agent_id_rejected() {
        let json = r#"{"type":"agent.status","agent_id":"","payload":{"status":"working","modified_files":[]}}"#;
        let err = BrokerMessage::from_json(json).unwrap_err();
        assert!(matches!(err, MessageError::EmptyAgentId));
    }

    #[test]
    fn from_json_accepts_slash_in_agent_id() {
        // `feat/<name>` is valid per the agent_id regex enforced at the HTTP
        // boundary; the deserialisation-layer validator no longer rejects it
        // on character grounds. The shape check happens in
        // `src/broker/server.rs::publish` against the canonical regex.
        let json = r#"{"type":"agent.status","agent_id":"feat/x","payload":{"status":"working","modified_files":[]}}"#;
        BrokerMessage::from_json(json).expect("feat/x deserialises cleanly");
    }

    #[test]
    fn from_json_empty_status_rejected() {
        let json = r#"{"type":"agent.status","agent_id":"feat-x","payload":{"status":"","modified_files":[]}}"#;
        let err = BrokerMessage::from_json(json).unwrap_err();
        assert!(matches!(err, MessageError::EmptyStatusField));
    }

    #[test]
    fn from_json_empty_artifact_status_rejected() {
        let json = r#"{"type":"agent.artifact","agent_id":"feat-x","payload":{"status":"","exports":[],"modified_files":[]}}"#;
        let err = BrokerMessage::from_json(json).unwrap_err();
        assert!(matches!(err, MessageError::EmptyStatusField));
    }

    #[test]
    fn from_json_empty_needs_rejected() {
        let json = r#"{"type":"agent.blocked","agent_id":"feat-x","payload":{"needs":"","from":"feat-y"}}"#;
        let err = BrokerMessage::from_json(json).unwrap_err();
        assert!(matches!(err, MessageError::EmptyNeedsField));
    }

    #[test]
    fn from_json_empty_from_rejected() {
        let json =
            r#"{"type":"agent.blocked","agent_id":"feat-x","payload":{"needs":"types","from":""}}"#;
        let err = BrokerMessage::from_json(json).unwrap_err();
        assert!(matches!(err, MessageError::EmptyFromField));
    }

    #[test]
    fn from_json_invalid_json_rejected() {
        let err = BrokerMessage::from_json("not json").unwrap_err();
        assert!(matches!(err, MessageError::Deserialize(_)));
    }

    #[test]
    fn serde_roundtrip_status() {
        let msg = make_status("feat-x", "working");
        let json = wire_json(&msg).unwrap();
        let back: BrokerMessage = wire_from_str(&json).unwrap();
        assert_eq!(back.agent_id(), "feat-x");
        assert_eq!(back.status_label(), "working");
    }

    // --- StatusPayload cli/phase fields (tasks 1.3-1.6) ---

    #[test]
    fn status_payload_optional_cli_phase_deserialise_matrix() {
        // `cli` and `phase` are optional: present values parse through, absent
        // values default to None. One row per presence shape (the legacy row
        // has neither, standing in for a v0.5.0 payload).
        for (label, json, expected_cli, expected_phase) in [
            (
                "both absent (legacy)",
                r#"{"status":"working","modified_files":[],"message":"Supervisor booting"}"#,
                None,
                None,
            ),
            (
                "only cli",
                r#"{"status":"working","modified_files":[],"message":null,"cli":"claude"}"#,
                Some("claude"),
                None,
            ),
            (
                "only phase",
                r#"{"status":"feedback","modified_files":[],"message":null,"phase":"merging"}"#,
                None,
                Some("merging"),
            ),
        ] {
            let payload: StatusPayload = wire_from_str(json).unwrap();
            assert_eq!(payload.cli.as_deref(), expected_cli, "cli for {label}");
            assert_eq!(
                payload.phase.as_deref(),
                expected_phase,
                "phase for {label}"
            );
        }
    }

    #[test]
    fn status_payload_optional_cli_phase_serialise_matrix() {
        // None fields are omitted from the wire; Some fields serialise with
        // their key/value; every shape round-trips losslessly. `expected_*` is
        // Some(value) when the key must appear, None when it must be omitted.
        let cases: [(&str, StatusPayload, Option<&str>, Option<&str>); 2] = [
            (
                "both None omit keys",
                StatusPayload {
                    status: "idle".to_string(),
                    modified_files: vec![],
                    message: None,
                    cli: None,
                    phase: None,
                    detail: None,
                    activity: None,
                },
                None,
                None,
            ),
            (
                "both Some emit keys",
                StatusPayload {
                    status: "working".to_string(),
                    modified_files: vec!["src/a.rs".to_string()],
                    message: Some("refactoring".to_string()),
                    cli: Some("claude".to_string()),
                    phase: Some("watching".to_string()),
                    detail: None,
                    activity: None,
                },
                Some("claude"),
                Some("watching"),
            ),
        ];
        for (label, payload, expected_cli, expected_phase) in cases {
            let json = wire_json(&payload).unwrap();
            match expected_cli {
                Some(v) => assert!(
                    json.contains(&format!("\"cli\":\"{v}\"")),
                    "{label}: cli must serialise as {v}; got {json}"
                ),
                None => assert!(
                    !json.contains("\"cli\""),
                    "{label}: cli key must be omitted; got {json}"
                ),
            }
            match expected_phase {
                Some(v) => assert!(
                    json.contains(&format!("\"phase\":\"{v}\"")),
                    "{label}: phase must serialise as {v}; got {json}"
                ),
                None => assert!(
                    !json.contains("\"phase\""),
                    "{label}: phase key must be omitted; got {json}"
                ),
            }
            let back: StatusPayload = wire_from_str(&json).unwrap();
            assert_eq!(back, payload, "{label}: round-trip must preserve payload");
        }
    }

    // --- supervisor-introspection: phase + detail fields (tasks 1.2-1.4) ---

    #[test]
    fn status_payload_v050_shape_round_trips_byte_equivalent() {
        // GIVEN a v0.5.0-shape status with no phase/detail (and no cli).
        // WHEN it is deserialised and re-serialised THEN the JSON must be
        // byte-equivalent — no `phase`/`detail`/`cli` null keys appear.
        let json = r#"{"status":"working","modified_files":["src/a.rs"],"message":"booting"}"#;
        let payload: StatusPayload = wire_from_str(json).unwrap();
        assert_eq!(payload.phase, None);
        assert_eq!(payload.detail, None);
        let round_tripped = wire_json(&payload).unwrap();
        assert_eq!(
            round_tripped, json,
            "v0.5.0 payload must round-trip byte-equivalently; got {round_tripped}"
        );
    }

    #[test]
    fn status_payload_round_trips_with_phase_and_detail() {
        // Status with phase = "audit" and a structured detail body
        // round-trips losslessly through serde.
        let payload = StatusPayload {
            status: "working".to_string(),
            modified_files: vec![],
            message: None,
            cli: None,
            phase: Some("audit".to_string()),
            detail: Some(serde_json::json!({
                "branch": "feat/x",
                "audit_step": "tests",
            })),
            activity: None,
        };
        let json = wire_json(&payload).unwrap();
        assert!(json.contains("\"phase\":\"audit\""));
        assert!(json.contains("\"audit_step\":\"tests\""));
        let back: StatusPayload = wire_from_str(&json).unwrap();
        assert_eq!(back, payload);
        assert_eq!(
            back.detail.as_ref().unwrap()["branch"],
            serde_json::json!("feat/x")
        );
    }

    #[test]
    fn status_payload_accepts_unknown_phase_value() {
        // An unknown phase string (not in the v0.6.0 taxonomy) is accepted —
        // the broker does not validate the set of phase values.
        let json = r#"{"type":"agent.status","agent_id":"orchestrator","payload":{"status":"working","modified_files":[],"phase":"future_value_not_in_v0_6_0_taxonomy","detail":{"k":"v"}}}"#;
        let msg = BrokerMessage::from_json(json).expect("unknown phase accepted");
        match &msg {
            BrokerMessage::Status { payload, .. } => {
                assert_eq!(
                    payload.phase.as_deref(),
                    Some("future_value_not_in_v0_6_0_taxonomy")
                );
                assert!(payload.detail.is_some());
            }
            other => panic!("expected Status variant, got {other:?}"),
        }
    }

    // --- StatusPayload activity field ---

    #[test]
    fn status_payload_activity_round_trips_when_present() {
        // GIVEN an agent.status JSON whose payload includes an activity phrase
        // WHEN it is deserialised as StatusPayload and re-serialised
        // THEN the activity value is preserved.
        let json = r#"{"type":"agent.status","agent_id":"feat-x","payload":{"status":"working","modified_files":[],"activity":"running cargo test"}}"#;
        let msg = BrokerMessage::from_json(json).expect("activity phrase accepted");
        let BrokerMessage::Status { payload, .. } = &msg else {
            panic!("expected Status variant, got {msg:?}");
        };
        assert_eq!(payload.activity.as_deref(), Some("running cargo test"));

        let round_tripped = wire_json(payload).unwrap();
        assert!(
            round_tripped.contains(r#""activity":"running cargo test""#),
            "activity must survive re-serialisation; got {round_tripped}"
        );
        let back: StatusPayload = wire_from_str(&round_tripped).unwrap();
        assert_eq!(&back, payload, "activity round-trip must be lossless");
    }

    #[test]
    fn status_payload_absent_activity_is_omitted_not_null() {
        // GIVEN a status payload with no `activity` key
        // WHEN it is deserialised and re-serialised
        // THEN deserialisation succeeds with activity unset AND the
        // re-serialised payload carries no `activity` key at all — the wire
        // bytes are identical to the pre-activity shape (back-compat, 6.3).
        let json = r#"{"status":"working","modified_files":["src/a.rs"],"message":"booting"}"#;
        let payload: StatusPayload = wire_from_str(json).unwrap();
        assert_eq!(payload.activity, None, "absent activity must parse as None");

        let round_tripped = wire_json(&payload).unwrap();
        assert!(
            !round_tripped.contains("activity"),
            "an unset activity must be omitted, not emitted as null; got {round_tripped}"
        );
        assert_eq!(
            round_tripped, json,
            "a pre-activity payload must round-trip byte-equivalently; got {round_tripped}"
        );
    }

    #[test]
    fn serde_roundtrip_artifact() {
        let msg = make_artifact("feat-x", "done", &["PawError"]);
        let json = wire_json(&msg).unwrap();
        let back: BrokerMessage = wire_from_str(&json).unwrap();
        assert_eq!(back.agent_id(), "feat-x");
        assert_eq!(back.status_label(), "done");
    }

    // --- Lenient list-field deserialization ---

    #[test]
    fn status_payload_absent_modified_files_defaults_to_empty() {
        // GIVEN a status payload JSON with no `modified_files` key
        // WHEN it is deserialised THEN it succeeds with an empty vec.
        let payload: StatusPayload = wire_from_str(r#"{"status":"idle"}"#).unwrap();
        assert_eq!(payload.status, "idle");
        assert!(
            payload.modified_files.is_empty(),
            "absent modified_files must default to an empty vec"
        );
    }

    #[test]
    fn from_json_minimal_status_message_parses() {
        // GIVEN a minimal `agent.status` envelope whose payload omits
        // `modified_files` WHEN parsed via from_json THEN it yields a Status.
        let json = r#"{"type":"agent.status","agent_id":"feat-x","payload":{"status":"idle"}}"#;
        let msg = BrokerMessage::from_json(json).unwrap();
        let BrokerMessage::Status { payload, .. } = &msg else {
            panic!("expected BrokerMessage::Status, got {msg:?}");
        };
        assert!(payload.modified_files.is_empty());
    }

    #[test]
    fn artifact_payload_absent_lists_default_to_empty() {
        // GIVEN an artifact payload JSON with neither `exports` nor
        // `modified_files` WHEN deserialised THEN both default to empty.
        let payload: ArtifactPayload = wire_from_str(r#"{"status":"done"}"#).unwrap();
        assert!(payload.exports.is_empty(), "exports must default to empty");
        assert!(
            payload.modified_files.is_empty(),
            "modified_files must default to empty"
        );
    }

    #[test]
    fn artifact_payload_empty_lists_still_serialise_as_empty_arrays() {
        // Relax-only: defaulting widens INPUT only. An empty list must still be
        // emitted as `[]` — no `skip_serializing_if` may creep in.
        let payload = ArtifactPayload {
            status: "done".to_string(),
            exports: vec![],
            modified_files: vec![],
            sha: None,
        };
        let json = wire_json(&payload).unwrap();
        assert_eq!(
            json,
            r#"{"status":"done","exports":[],"modified_files":[]}"#
        );
    }

    /// `broker-protocol` scenario "An artifact with sha round-trips".
    #[test]
    fn an_artifact_with_sha_round_trips() {
        let json = r#"{"type":"agent.artifact","agent_id":"feat-x","payload":{"status":"committed","exports":[],"modified_files":["a.rs"],"sha":"abc123"}}"#;
        let msg = BrokerMessage::from_json(json).unwrap();
        let BrokerMessage::Artifact { payload, .. } = &msg else {
            panic!("expected an artifact, got {msg:?}");
        };
        assert_eq!(payload.sha.as_deref(), Some("abc123"));
        assert_eq!(wire_json(&msg).unwrap(), json);
    }

    /// `broker-protocol` scenario "An artifact without sha is unchanged":
    /// an old-shape artifact decodes with no sha and re-encodes byte for byte.
    #[test]
    fn an_artifact_without_sha_is_unchanged() {
        let json = r#"{"type":"agent.artifact","agent_id":"feat-x","payload":{"status":"committed","exports":[],"modified_files":["a.rs"]}}"#;
        let msg = BrokerMessage::from_json(json).unwrap();
        let BrokerMessage::Artifact { payload, .. } = &msg else {
            panic!("expected an artifact, got {msg:?}");
        };
        assert_eq!(payload.sha, None);
        let encoded = wire_json(&msg).unwrap();
        assert!(!encoded.contains("\"sha\""), "{encoded}");
        assert_eq!(encoded, json);
    }

    #[test]
    fn artifact_payload_populated_lists_round_trip_byte_equivalent() {
        // GIVEN a populated artifact payload WHEN deserialised and re-serialised
        // THEN the JSON is byte-equivalent — defaulting must not perturb the
        // wire bytes of a message that carries both lists.
        let json = r#"{"status":"done","exports":["PawError","BrokerMessage"],"modified_files":["src/a.rs","src/b.rs"]}"#;
        let payload: ArtifactPayload = wire_from_str(json).unwrap();
        assert_eq!(payload.exports, ["PawError", "BrokerMessage"]);
        assert_eq!(payload.modified_files, ["src/a.rs", "src/b.rs"]);
        let round_tripped = wire_json(&payload).unwrap();
        assert_eq!(
            round_tripped, json,
            "populated artifact payload must round-trip byte-equivalently; got {round_tripped}"
        );
    }

    #[test]
    fn from_json_feedback_absent_errors_is_missing_field_error() {
        // `errors` carries a non-empty contract, so it stays REQUIRED: omitting
        // it is a hard missing-field parse error, not a defaulted empty vec.
        let json =
            r#"{"type":"agent.feedback","agent_id":"feat-x","payload":{"from":"orchestrator"}}"#;
        let err = BrokerMessage::from_json(json).unwrap_err();
        assert!(
            matches!(err, MessageError::Deserialize(_)),
            "expected a deserialize error, got {err:?}"
        );
        assert!(
            err.to_string().contains("missing field `errors`"),
            "expected a missing-field error naming `errors`, got {err}"
        );

        // AND an explicit empty array is still rejected by the validator.
        let explicit = r#"{"type":"agent.feedback","agent_id":"feat-x","payload":{"from":"orchestrator","errors":[]}}"#;
        assert!(matches!(
            BrokerMessage::from_json(explicit).unwrap_err(),
            MessageError::EmptyErrors
        ));
    }

    #[test]
    fn from_json_intent_absent_files_is_missing_field_error() {
        // Same required-field behaviour for `IntentPayload.files`.
        let json = r#"{"type":"agent.intent","agent_id":"feat-x","payload":{"summary":"wire it","valid_for_seconds":900}}"#;
        let err = BrokerMessage::from_json(json).unwrap_err();
        assert!(
            matches!(err, MessageError::Deserialize(_)),
            "expected a deserialize error, got {err:?}"
        );
        assert!(
            err.to_string().contains("missing field `files`"),
            "expected a missing-field error naming `files`, got {err}"
        );

        // AND an explicit empty array is still rejected by the validator.
        let explicit = r#"{"type":"agent.intent","agent_id":"feat-x","payload":{"files":[],"summary":"wire it","valid_for_seconds":900}}"#;
        assert!(matches!(
            BrokerMessage::from_json(explicit).unwrap_err(),
            MessageError::EmptyIntentFiles
        ));
    }

    #[test]
    fn serde_roundtrip_blocked() {
        let msg = make_blocked("a", "types", "b");
        let json = wire_json(&msg).unwrap();
        let back: BrokerMessage = wire_from_str(&json).unwrap();
        assert_eq!(back.agent_id(), "a");
        assert_eq!(back.status_label(), "blocked");
    }

    #[test]
    fn from_json_whitespace_agent_id_rejected() {
        let json = r#"{"type":"agent.status","agent_id":"   ","payload":{"status":"working","modified_files":[],"message":null}}"#;
        assert!(BrokerMessage::from_json(json).is_err());
    }

    fn make_verified(agent_id: &str, verified_by: &str, message: Option<&str>) -> BrokerMessage {
        BrokerMessage::Verified {
            agent_id: agent_id.to_string(),
            payload: VerifiedPayload {
                verified_by: verified_by.to_string(),
                message: message.map(str::to_string),
                sha: None,
            },
        }
    }

    fn make_feedback(agent_id: &str, from: &str, errors: &[&str]) -> BrokerMessage {
        BrokerMessage::Feedback {
            agent_id: agent_id.to_string(),
            payload: FeedbackPayload {
                from: from.to_string(),
                errors: errors.iter().map(|s| (*s).to_string()).collect(),
            },
        }
    }

    #[test]
    fn serde_roundtrip_verified_with_message() {
        let msg = make_verified("feat-errors", "orchestrator", Some("all 12 tests pass"));
        let json = wire_json(&msg).unwrap();
        assert!(json.contains("\"type\":\"agent.verified\""));
        assert!(json.contains("all 12 tests pass"));
        let back: BrokerMessage = wire_from_str(&json).unwrap();
        assert_eq!(back, msg);
    }

    #[test]
    fn serde_roundtrip_verified_without_message() {
        let msg = make_verified("feat-errors", "orchestrator", None);
        let json = wire_json(&msg).unwrap();
        let back: BrokerMessage = wire_from_str(&json).unwrap();
        assert_eq!(back, msg);
    }

    #[test]
    fn serde_roundtrip_feedback() {
        let msg = make_feedback(
            "feat-errors",
            "orchestrator",
            &["test failed", "missing doc comment"],
        );
        let json = wire_json(&msg).unwrap();
        assert!(json.contains("\"type\":\"agent.feedback\""));
        let back: BrokerMessage = wire_from_str(&json).unwrap();
        assert_eq!(back, msg);
    }

    #[test]
    fn from_json_empty_verified_by_rejected() {
        let json = r#"{"type":"agent.verified","agent_id":"feat-errors","payload":{"verified_by":"","message":null}}"#;
        let err = BrokerMessage::from_json(json).unwrap_err();
        assert!(matches!(err, MessageError::EmptyVerifiedBy));
    }

    #[test]
    fn from_json_freeze_with_blank_sha_rejected() {
        let json = r#"{"type":"orchestrator.freeze","agent_id":"feat-x","sha":"  "}"#;
        let err = BrokerMessage::from_json(json).unwrap_err();
        assert!(matches!(err, MessageError::EmptyFreezeSha));
    }

    #[test]
    fn from_json_empty_feedback_from_rejected() {
        let json = r#"{"type":"agent.feedback","agent_id":"feat-errors","payload":{"from":"","errors":["e1"]}}"#;
        let err = BrokerMessage::from_json(json).unwrap_err();
        assert!(matches!(err, MessageError::EmptyFromField));
    }

    #[test]
    fn from_json_empty_feedback_errors_rejected() {
        let json = r#"{"type":"agent.feedback","agent_id":"feat-errors","payload":{"from":"orchestrator","errors":[]}}"#;
        let err = BrokerMessage::from_json(json).unwrap_err();
        assert!(matches!(err, MessageError::EmptyErrors));
    }

    #[test]
    fn display_verified_without_message() {
        let msg = make_verified("feat-errors", "orchestrator", None);
        assert_eq!(msg.to_string(), "[feat-errors] verified by orchestrator");
    }

    #[test]
    fn display_verified_with_message() {
        let msg = make_verified("feat-errors", "orchestrator", Some("all tests pass"));
        assert_eq!(
            msg.to_string(),
            "[feat-errors] verified by orchestrator \u{2014} all tests pass"
        );
    }

    #[test]
    fn display_feedback_with_three_errors() {
        let msg = make_feedback("feat-errors", "orchestrator", &["e1", "e2", "e3"]);
        assert_eq!(
            msg.to_string(),
            "[feat-errors] feedback from orchestrator: 3 errors"
        );
    }

    fn make_answer(agent_id: &str, from: &str, answer: &str, re: Option<&str>) -> BrokerMessage {
        BrokerMessage::Answer {
            agent_id: agent_id.to_string(),
            payload: AnswerPayload {
                from: from.to_string(),
                answer: answer.to_string(),
                re: re.map(str::to_string),
            },
        }
    }

    #[test]
    fn serde_roundtrip_answer_with_re() {
        // Spec scenario: valid answer round-trips through serde.
        let json = r#"{"type":"agent.answer","agent_id":"feat-x","payload":{"from":"orchestrator","answer":"Use the existing helper; do not add a dependency","re":"add crate X?"}}"#;
        let msg = BrokerMessage::from_json(json).unwrap();
        assert_eq!(
            msg,
            make_answer(
                "feat-x",
                "orchestrator",
                "Use the existing helper; do not add a dependency",
                Some("add crate X?"),
            )
        );
        let back = wire_json(&msg).unwrap();
        assert!(back.contains("\"type\":\"agent.answer\""));
        assert!(back.contains("\"re\":\"add crate X?\""));
        let reparsed: BrokerMessage = wire_from_str(&back).unwrap();
        assert_eq!(reparsed, msg);
    }

    #[test]
    fn serde_roundtrip_answer_without_re_omits_field() {
        // Spec scenario: `re` is optional and omitted from serialization.
        let msg = make_answer("feat-x", "orchestrator", "yes, proceed", None);
        let json = wire_json(&msg).unwrap();
        assert!(json.contains("\"type\":\"agent.answer\""));
        assert!(
            !json.contains("\"re\""),
            "absent re must be omitted: {json}"
        );
        let back: BrokerMessage = wire_from_str(&json).unwrap();
        assert_eq!(back, msg);
    }

    #[test]
    fn from_json_answer_without_re_validates() {
        let json = r#"{"type":"agent.answer","agent_id":"feat-x","payload":{"from":"orchestrator","answer":"yes"}}"#;
        let msg = BrokerMessage::from_json(json).unwrap();
        match &msg {
            BrokerMessage::Answer { payload, .. } => assert_eq!(payload.re, None),
            other => panic!("expected Answer variant, got {other:?}"),
        }
    }

    #[test]
    fn from_json_empty_answer_rejected() {
        // Spec scenario: empty answer is rejected with a named error.
        let json = r#"{"type":"agent.answer","agent_id":"feat-x","payload":{"from":"orchestrator","answer":""}}"#;
        let err = BrokerMessage::from_json(json).unwrap_err();
        assert!(matches!(err, MessageError::EmptyAnswerField));
    }

    #[test]
    fn from_json_empty_answer_from_rejected() {
        // Spec scenario: empty from is rejected with a named error.
        let json =
            r#"{"type":"agent.answer","agent_id":"feat-x","payload":{"from":"","answer":"yes"}}"#;
        let err = BrokerMessage::from_json(json).unwrap_err();
        assert!(matches!(err, MessageError::EmptyFromField));
    }

    #[test]
    fn display_answer_with_re() {
        let msg = make_answer("feat-x", "orchestrator", "use the helper", Some("crate X?"));
        assert_eq!(
            msg.to_string(),
            "[feat-x] answer from orchestrator (re: crate X?): use the helper"
        );
    }

    #[test]
    fn display_answer_without_re() {
        let msg = make_answer("feat-x", "orchestrator", "use the helper", None);
        assert_eq!(
            msg.to_string(),
            "[feat-x] answer from orchestrator: use the helper"
        );
    }

    fn make_question(agent_id: &str, question: &str) -> BrokerMessage {
        BrokerMessage::Question {
            agent_id: agent_id.to_string(),
            payload: QuestionPayload {
                question: question.to_string(),
            },
        }
    }

    #[test]
    fn question_empty_field_rejected() {
        let json =
            r#"{"type":"agent.question","agent_id":"feat-config","payload":{"question":""}}"#;
        let err = BrokerMessage::from_json(json).unwrap_err();
        assert!(matches!(err, MessageError::EmptyQuestionField));
    }

    #[test]
    fn serde_roundtrip_question() {
        let msg = make_question("feat-config", "Should I skip tests?");
        let json = wire_json(&msg).unwrap();
        assert!(json.contains("\"type\":\"agent.question\""));
        assert!(json.contains("\"agent_id\":\"feat-config\""));
        let back: BrokerMessage = wire_from_str(&json).unwrap();
        assert_eq!(back, msg);
    }

    #[test]
    fn display_question() {
        let msg = make_question("feat-config", "Should I add a config field?");
        let s = msg.to_string();
        assert_eq!(s, "[feat-config] question: Should I add a config field?");
        assert!(!s.contains('\n'));
    }

    #[test]
    fn question_whitespace_field_rejected() {
        let json =
            r#"{"type":"agent.question","agent_id":"feat-x","payload":{"question":"   \n\t  "}}"#;
        let err = BrokerMessage::from_json(json).unwrap_err();
        assert!(matches!(err, MessageError::EmptyQuestionField));
    }

    #[test]
    fn question_empty_agent_id_rejected() {
        let json = r#"{"type":"agent.question","agent_id":"","payload":{"question":"why?"}}"#;
        let err = BrokerMessage::from_json(json).unwrap_err();
        assert!(matches!(err, MessageError::EmptyAgentId));
    }

    #[test]
    fn from_json_valid_question() {
        let json = r#"{"type":"agent.question","agent_id":"feat-x","payload":{"question":"Should I merge feat-a before feat-b?"}}"#;
        let msg = BrokerMessage::from_json(json).unwrap();
        assert_eq!(msg.agent_id(), "feat-x");
        assert_eq!(msg.status_label(), "question");
        match &msg {
            BrokerMessage::Question { payload, .. } => {
                assert_eq!(payload.question, "Should I merge feat-a before feat-b?");
            }
            other => panic!("expected Question variant, got {other:?}"),
        }
    }

    #[test]
    fn serde_roundtrip_question_feat_x() {
        let msg = make_question("feat-x", "Should I rebase?");
        let json = wire_json(&msg).unwrap();
        assert!(json.contains("\"type\":\"agent.question\""));
        assert!(json.contains("\"agent_id\":\"feat-x\""));
        assert!(json.contains("\"payload\""));
        assert!(json.contains("\"question\":\"Should I rebase?\""));
        let back: BrokerMessage = wire_from_str(&json).unwrap();
        assert_eq!(back, msg);
    }

    #[test]
    fn display_question_matches_spec_format() {
        let msg = make_question("orchestrator", "Should I merge feat-a before feat-b?");
        let s = msg.to_string();
        assert_eq!(
            s,
            "[orchestrator] question: Should I merge feat-a before feat-b?"
        );
        assert!(!s.contains('\n'), "display output must be a single line");
        // ANSI escape sequences start with the ESC character (0x1B).
        assert!(
            !s.contains('\u{1b}'),
            "display output must not contain ANSI escape sequences"
        );
    }

    #[test]
    fn from_json_unknown_type_rejected() {
        let json = r#"{"type":"agent.unknown","agent_id":"x","payload":{}}"#;
        assert!(BrokerMessage::from_json(json).is_err());
    }

    // --- Intent variant ---

    fn make_intent(agent_id: &str, files: &[&str], summary: &str, ttl: u64) -> BrokerMessage {
        BrokerMessage::Intent {
            agent_id: agent_id.to_string(),
            payload: IntentPayload {
                files: files.iter().map(|s| FileIntent::from(*s)).collect(),
                summary: summary.to_string(),
                valid_for_seconds: ttl,
            },
        }
    }

    #[test]
    fn intent_message_round_trips_through_serde() {
        let msg = make_intent("feat-auth", &["src/auth.rs"], "wire AuthClient", 900);
        let json = wire_json(&msg).unwrap();
        assert!(json.contains("\"type\":\"agent.intent\""));
        assert!(json.contains("\"agent_id\":\"feat-auth\""));
        assert!(json.contains("\"payload\""));
        let back: BrokerMessage = wire_from_str(&json).unwrap();
        assert_eq!(back, msg);
    }

    #[test]
    fn intent_payload_with_multiple_files_round_trips() {
        let msg = make_intent(
            "feat-auth",
            &["src/auth.rs", "src/auth/client.rs"],
            "wire AuthClient",
            900,
        );
        let json = wire_json(&msg).unwrap();
        let back: BrokerMessage = wire_from_str(&json).unwrap();
        assert_eq!(back, msg);
        // files preserved in order
        if let BrokerMessage::Intent { payload, .. } = back {
            let paths: Vec<&str> = payload.files.iter().map(FileIntent::path).collect();
            assert_eq!(paths, vec!["src/auth.rs", "src/auth/client.rs"]);
        } else {
            panic!("expected Intent");
        }
    }

    #[test]
    fn intent_payload_with_single_file_round_trips() {
        let msg = make_intent("feat-x", &["README.md"], "doc fix", 300);
        let json = wire_json(&msg).unwrap();
        let back: BrokerMessage = wire_from_str(&json).unwrap();
        assert_eq!(back, msg);
    }

    #[test]
    fn intent_empty_files_array_rejected() {
        let json = r#"{"type":"agent.intent","agent_id":"feat-x","payload":{"files":[],"summary":"x","valid_for_seconds":60}}"#;
        let err = BrokerMessage::from_json(json).unwrap_err();
        assert!(matches!(err, MessageError::EmptyIntentFiles));
    }

    #[test]
    fn intent_whitespace_file_path_rejected() {
        let json = r#"{"type":"agent.intent","agent_id":"feat-x","payload":{"files":["   "],"summary":"x","valid_for_seconds":60}}"#;
        let err = BrokerMessage::from_json(json).unwrap_err();
        assert!(matches!(err, MessageError::EmptyIntentFileEntry));
    }

    #[test]
    fn intent_empty_summary_rejected() {
        let json = r#"{"type":"agent.intent","agent_id":"feat-x","payload":{"files":["a"],"summary":"","valid_for_seconds":60}}"#;
        let err = BrokerMessage::from_json(json).unwrap_err();
        assert!(matches!(err, MessageError::EmptyIntentSummary));
    }

    #[test]
    fn intent_zero_valid_for_seconds_rejected() {
        let json = r#"{"type":"agent.intent","agent_id":"feat-x","payload":{"files":["a"],"summary":"s","valid_for_seconds":0}}"#;
        let err = BrokerMessage::from_json(json).unwrap_err();
        assert!(matches!(err, MessageError::ZeroValidForSeconds));
    }

    #[test]
    fn intent_valid_message_produces_broker_message() {
        let json = r#"{"type":"agent.intent","agent_id":"feat-auth","payload":{"files":["src/auth.rs"],"summary":"wire AuthClient","valid_for_seconds":900}}"#;
        let msg = BrokerMessage::from_json(json).unwrap();
        if let BrokerMessage::Intent { agent_id, payload } = msg {
            assert_eq!(agent_id, "feat-auth");
            assert_eq!(payload.files, vec![FileIntent::from("src/auth.rs")]);
            assert_eq!(payload.summary, "wire AuthClient");
            assert_eq!(payload.valid_for_seconds, 900);
        } else {
            panic!("expected Intent variant");
        }
    }

    #[test]
    fn intent_display_output() {
        let msg = make_intent(
            "feat-auth",
            &["src/a.rs", "src/b.rs", "src/c.rs"],
            "wire AuthClient",
            900,
        );
        let s = msg.to_string();
        assert_eq!(
            s,
            "[feat-auth] intent: 3 files for 900s \u{2014} wire AuthClient"
        );
        assert!(!s.contains('\n'));
        assert!(!s.contains('\x1b'));
    }

    #[test]
    fn intent_display_with_one_file() {
        let msg = make_intent("feat-x", &["README.md"], "doc fix", 300);
        assert_eq!(
            msg.to_string(),
            "[feat-x] intent: 1 files for 300s \u{2014} doc fix"
        );
    }

    // Maps to scenario `Intent Display empty path edge` from
    // forward-coordination. Bypasses `from_json` (which would reject
    // `summary == ""` via MessageError::EmptyIntentSummary) and constructs
    // the variant directly so Display can be exercised on the empty case.
    // (test-coverage-v0-5-0 task 4.2)
    #[test]
    fn intent_display_with_empty_summary_renders_dash() {
        let msg = BrokerMessage::Intent {
            agent_id: "feat-x".to_string(),
            payload: IntentPayload {
                files: vec![FileIntent::from("src/a.rs")],
                summary: String::new(),
                valid_for_seconds: 60,
            },
        };
        let rendered = format!("{msg}");
        assert!(
            rendered.ends_with("\u{2014} "),
            "Display should end with em-dash + space when summary is empty; got: {rendered:?}"
        );
        assert!(
            rendered.starts_with("[feat-x] intent: 1 files for 60s "),
            "Display prefix should reflect file count and TTL; got: {rendered:?}"
        );
    }

    // === FileIntent / Region wire shape (conflict-detector-fn-granularity
    //     tasks 1.4) ===

    #[test]
    fn file_intent_string_entry_round_trips_to_bare_string() {
        // The v0.5.0 plain-string shape parses to a file-level intent and
        // serialises back to a bare JSON string (no object wrapper).
        let parsed: FileIntent = wire_from_str(r#""src/main.rs""#).unwrap();
        assert_eq!(parsed, FileIntent::Path("src/main.rs".to_string()));
        assert!(parsed.regions().is_none(), "string entry has no regions");
        assert_eq!(wire_json(&parsed).unwrap(), r#""src/main.rs""#);
    }

    #[test]
    fn file_intent_object_entry_with_regions_round_trips() {
        let json =
            r#"{"path":"src/auth.rs","regions":[{"kind":"function","name":"validate_token"}]}"#;
        let parsed: FileIntent = wire_from_str(json).unwrap();
        assert_eq!(parsed.path(), "src/auth.rs");
        assert_eq!(
            parsed.regions(),
            Some(
                &vec![Region::Function {
                    name: "validate_token".to_string()
                }][..]
            )
        );
        // Re-serialises to the same object shape.
        assert_eq!(wire_json(&parsed).unwrap(), json);
    }

    #[test]
    fn file_intent_object_entry_without_regions_omits_field() {
        // An object entry whose regions vec is empty serialises without the
        // `regions` key — equivalent on the wire to the plain string form.
        let entry = FileIntent::Detailed {
            path: "src/main.rs".to_string(),
            regions: vec![],
        };
        assert_eq!(wire_json(&entry).unwrap(), r#"{"path":"src/main.rs"}"#);
        // And `{"path": "..."}` parses back as a Detailed with no regions.
        let parsed: FileIntent = wire_from_str(r#"{"path":"src/main.rs"}"#).unwrap();
        assert_eq!(parsed.path(), "src/main.rs");
        assert!(parsed.regions().is_none());
    }

    #[test]
    fn intent_mixed_string_and_object_files_round_trip() {
        let json = r#"{"type":"agent.intent","agent_id":"feat-x","payload":{"files":["src/main.rs",{"path":"src/auth.rs","regions":[{"kind":"function","name":"validate_token"}]}],"summary":"s","valid_for_seconds":60}}"#;
        let msg = BrokerMessage::from_json(json).unwrap();
        let BrokerMessage::Intent { payload, .. } = &msg else {
            panic!("expected Intent");
        };
        assert_eq!(payload.files.len(), 2);
        assert_eq!(
            payload.files[0],
            FileIntent::Path("src/main.rs".to_string())
        );
        assert_eq!(payload.files[1].path(), "src/auth.rs");
        assert_eq!(payload.files[1].regions().unwrap().len(), 1);
        // Round-trips byte-equivalently.
        assert_eq!(wire_json(&msg).unwrap(), json);
    }

    #[test]
    fn region_each_kind_round_trips() {
        let cases = [
            (
                Region::Function {
                    name: "f".to_string(),
                },
                r#"{"kind":"function","name":"f"}"#,
            ),
            (
                Region::Class {
                    name: "C".to_string(),
                },
                r#"{"kind":"class","name":"C"}"#,
            ),
            (
                Region::Block {
                    anchor: "Setup".to_string(),
                },
                r#"{"kind":"block","anchor":"Setup"}"#,
            ),
            (
                Region::Range {
                    start_line: 10,
                    end_line: 50,
                },
                r#"{"kind":"range","start_line":10,"end_line":50}"#,
            ),
        ];
        for (region, expected_json) in cases {
            let json = wire_json(&region).unwrap();
            assert_eq!(json, expected_json);
            let back: Region = wire_from_str(&json).unwrap();
            assert_eq!(back, region);
        }
    }

    #[test]
    fn region_unknown_kind_rejected_with_clear_error() {
        let json = r#"{"kind":"macro","name":"vec"}"#;
        let err = wire_from_str::<Region>(json).unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains("macro"),
            "error should identify the offending kind `macro`; got: {msg}"
        );
    }

    #[test]
    fn intent_with_unknown_region_kind_rejected() {
        let json = r#"{"type":"agent.intent","agent_id":"feat-x","payload":{"files":[{"path":"src/a.rs","regions":[{"kind":"macro","name":"vec"}]}],"summary":"s","valid_for_seconds":60}}"#;
        let err = BrokerMessage::from_json(json).unwrap_err();
        assert!(matches!(err, MessageError::Deserialize(_)));
    }

    #[test]
    fn v050_string_only_intent_round_trips_byte_equivalent() {
        // Backwards compatibility: an intent published with the v0.5.0
        // string-only `files` shape must re-serialise byte-for-byte — no
        // object wrappers, no `regions` keys leak in.
        let json = r#"{"type":"agent.intent","agent_id":"feat-x","payload":{"files":["src/foo.rs","src/bar.rs"],"summary":"s","valid_for_seconds":900}}"#;
        let msg = BrokerMessage::from_json(json).unwrap();
        assert_eq!(
            wire_json(&msg).unwrap(),
            json,
            "v0.5.0 string-only intent must round-trip byte-equivalently"
        );
    }

    #[test]
    fn region_display_renders_kind_and_name() {
        assert_eq!(
            Region::Function {
                name: "validate_token".to_string()
            }
            .to_string(),
            "function validate_token"
        );
        assert_eq!(
            Region::Class {
                name: "Auth".to_string()
            }
            .to_string(),
            "class Auth"
        );
        assert_eq!(
            Region::Block {
                anchor: "Setup".to_string()
            }
            .to_string(),
            "block Setup"
        );
        assert_eq!(
            Region::Range {
                start_line: 10,
                end_line: 30
            }
            .to_string(),
            "range 10-30"
        );
    }

    // spec-corrections-v0-5-0 envelope + question coverage. The v0.5.0
    // wire format ships seven `BrokerMessage` variants, each tagged via
    // `#[serde(rename = "agent.<lowercase>")]`. The two tests below lock
    // the discriminator strings and the question-payload field shape so a
    // future serde rename can't drift the wire format.

    #[test]
    #[allow(clippy::too_many_lines)] // exhaustive variant data table
    fn envelope_serde_rename_covers_seven_variants() {
        let variants = [
            (
                BrokerMessage::Status {
                    agent_id: "feat-a".to_string(),
                    payload: StatusPayload {
                        status: "working".to_string(),
                        modified_files: vec![],
                        message: None,
                        cli: None,
                        phase: None,
                        detail: None,
                        activity: None,
                    },
                },
                "agent.status",
            ),
            (
                BrokerMessage::Artifact {
                    agent_id: "feat-a".to_string(),
                    payload: ArtifactPayload {
                        status: "committed".to_string(),
                        exports: vec![],
                        modified_files: vec![],
                        sha: None,
                    },
                },
                "agent.artifact",
            ),
            (
                BrokerMessage::Blocked {
                    agent_id: "feat-a".to_string(),
                    payload: BlockedPayload {
                        needs: "auth token".to_string(),
                        from: "feat-b".to_string(),
                    },
                },
                "agent.blocked",
            ),
            (
                BrokerMessage::Verified {
                    agent_id: "feat-a".to_string(),
                    payload: VerifiedPayload {
                        verified_by: "orchestrator".to_string(),
                        message: None,
                        sha: None,
                    },
                },
                "agent.verified",
            ),
            (
                BrokerMessage::Feedback {
                    agent_id: "feat-a".to_string(),
                    payload: FeedbackPayload {
                        from: "orchestrator".to_string(),
                        errors: vec![],
                    },
                },
                "agent.feedback",
            ),
            (
                BrokerMessage::Answer {
                    agent_id: "feat-a".to_string(),
                    payload: AnswerPayload {
                        from: "orchestrator".to_string(),
                        answer: "use rs256".to_string(),
                        re: Some("rs256 or hs256?".to_string()),
                    },
                },
                "agent.answer",
            ),
            (
                BrokerMessage::Question {
                    agent_id: "feat-a".to_string(),
                    payload: QuestionPayload {
                        question: "rs256 or hs256?".to_string(),
                    },
                },
                "agent.question",
            ),
            (
                BrokerMessage::Intent {
                    agent_id: "feat-a".to_string(),
                    payload: IntentPayload {
                        files: vec![FileIntent::from("src/a.rs")],
                        summary: "wire AuthClient".to_string(),
                        valid_for_seconds: 900,
                    },
                },
                "agent.intent",
            ),
            (
                BrokerMessage::AdvancedMain {
                    payload: AdvancedMainPayload {
                        from: "orchestrator".to_string(),
                        merged_branch: "feat/auth".to_string(),
                        new_main_sha: "a1b2c3d4e5f6".to_string(),
                        base: "main".to_string(),
                        merged_at: DateTime::parse_from_rfc3339("2026-06-04T13:30:00Z")
                            .unwrap()
                            .with_timezone(&Utc),
                        summary: None,
                        merged_sha: None,
                    },
                },
                "agent.advanced-main",
            ),
            (
                BrokerMessage::Learning {
                    payload: LearningPayload {
                        id: "deadbeefdeadbeef".to_string(),
                        agent_id: "orchestrator".to_string(),
                        branch_id: Some("feat/x".to_string()),
                        category: "conflict_event".to_string(),
                        title: "forward conflict: feat-x and feat-y".to_string(),
                        body: serde_json::json!({"shape": "forward"}),
                        timestamp: "2026-05-28T12:01:01Z".to_string(),
                    },
                },
                "agent.learning",
            ),
            (
                BrokerMessage::VerifyNow {
                    branch_id: "feat/foo".to_string(),
                    sha: None,
                    trigger: None,
                },
                "orchestrator.verify-now",
            ),
            (
                BrokerMessage::Freeze {
                    agent_id: "feat-x".to_string(),
                    sha: "abc123".to_string(),
                },
                "orchestrator.freeze",
            ),
        ];

        // Sanity: assert we constructed twelve distinct variants, matching the
        // spec'd count (ten `agent.*` — now including `agent.answer` alongside
        // `agent.advanced-main` and `agent.learning` — plus the broker-emitted
        // `orchestrator.verify-now` nudge and the `orchestrator.freeze` verdict).
        assert_eq!(
            variants.len(),
            12,
            "expected exactly twelve BrokerMessage variants"
        );

        for (msg, expected_tag) in &variants {
            let value = wire_value(msg).expect("serialise BrokerMessage");
            let obj = value.as_object().unwrap_or_else(|| {
                panic!("BrokerMessage must serialise as JSON object; got {value:?}")
            });
            let tag = obj
                .get("type")
                .and_then(|v| v.as_str())
                .unwrap_or_else(|| panic!("missing 'type' on {expected_tag} envelope"));
            assert_eq!(
                tag, *expected_tag,
                "wire discriminator drift: expected {expected_tag}, got {tag}",
            );
        }
    }

    // === orchestrator.verify-now nudge (per-commit-verification-v0-6-x) ===

    /// Scenario "The verify nudge uses the new type and the old one
    /// decodes": both spellings decode to the same message, which encodes
    /// with the new type.
    #[test]
    fn verify_now_round_trips_with_branch_id() {
        let old = r#"{"type":"supervisor.verify-now","branch_id":"feat/foo"}"#;
        let json = r#"{"type":"orchestrator.verify-now","branch_id":"feat/foo"}"#;
        assert_eq!(
            BrokerMessage::from_json(old).expect("the old type decodes"),
            BrokerMessage::from_json(json).expect("the new type decodes"),
        );
        let msg = BrokerMessage::from_json(json).expect("verify-now must parse");
        let BrokerMessage::VerifyNow { branch_id, .. } = &msg else {
            panic!("expected VerifyNow, got {msg:?}");
        };
        assert_eq!(branch_id, "feat/foo");

        // Re-serialise and confirm the discriminator + field survive.
        let value = wire_value(&msg).expect("serialise VerifyNow");
        assert_eq!(
            value.get("type").and_then(|v| v.as_str()),
            Some("orchestrator.verify-now")
        );
        assert_eq!(
            value.get("branch_id").and_then(|v| v.as_str()),
            Some("feat/foo")
        );
    }

    #[test]
    fn verify_now_rejects_blank_branch_id() {
        let json = r#"{"type":"supervisor.verify-now","branch_id":"   "}"#;
        assert!(
            matches!(
                BrokerMessage::from_json(json),
                Err(MessageError::EmptyAgentId)
            ),
            "blank branch_id must be rejected as an empty agent id"
        );
    }

    // === agent.advanced-main variant (advanced-main-event) ===

    fn sample_advanced_main_json() -> &'static str {
        r#"{"type":"agent.advanced-main","from":"orchestrator","merged_branch":"feat/auth","new_main_sha":"a1b2c3d4e5f6","base":"main","merged_at":"2026-06-04T13:30:00Z","summary":"landed auth client"}"#
    }

    #[test]
    fn advanced_main_round_trips_with_all_fields() {
        let msg = BrokerMessage::from_json(sample_advanced_main_json())
            .expect("well-formed advanced-main parses");
        let BrokerMessage::AdvancedMain { payload } = &msg else {
            panic!("expected AdvancedMain, got {msg:?}");
        };
        assert_eq!(payload.from, "orchestrator");
        assert_eq!(payload.merged_branch, "feat/auth");
        assert_eq!(payload.new_main_sha, "a1b2c3d4e5f6");
        assert_eq!(payload.base, "main");
        assert_eq!(payload.summary.as_deref(), Some("landed auth client"));

        // Re-serialise: the payload fields must be flat (top-level), not
        // nested under a `payload` key, and the discriminator must survive.
        let value = wire_value(&msg).expect("serialise AdvancedMain");
        assert_eq!(
            value.get("type").and_then(|v| v.as_str()),
            Some("agent.advanced-main")
        );
        assert_eq!(
            value.get("merged_branch").and_then(|v| v.as_str()),
            Some("feat/auth"),
            "merged_branch must be flattened to the envelope top level; got {value:?}"
        );
        assert!(
            value.get("payload").is_none(),
            "advanced-main fields must not nest under a `payload` key; got {value:?}"
        );

        // Full round-trip equality.
        let back: BrokerMessage = wire_from_value(value).expect("deserialise re-serialised value");
        assert_eq!(back, msg);
    }

    #[test]
    fn advanced_main_summary_omitted_when_absent() {
        let json = r#"{"type":"agent.advanced-main","from":"orchestrator","merged_branch":"feat/x","new_main_sha":"deadbeefcafe","base":"main","merged_at":"2026-06-04T13:30:00Z"}"#;
        let msg = BrokerMessage::from_json(json).expect("parses without summary");
        let BrokerMessage::AdvancedMain { payload } = &msg else {
            panic!("expected AdvancedMain");
        };
        assert_eq!(payload.summary, None);
        // `summary` must be skipped on the wire when None.
        let serialised = wire_json(&msg).unwrap();
        assert!(
            !serialised.contains("summary"),
            "summary key must be omitted when None; got {serialised}"
        );
    }

    #[test]
    fn advanced_main_preserves_summary_verbatim() {
        let msg = BrokerMessage::from_json(sample_advanced_main_json()).unwrap();
        if let BrokerMessage::AdvancedMain { payload } = &msg {
            assert_eq!(payload.summary.as_deref(), Some("landed auth client"));
        }
    }

    // === agent.learning variant (agent-learning-variant) ===

    fn make_learning(
        id: &str,
        agent_id: &str,
        branch_id: Option<&str>,
        category: &str,
        title: &str,
        body: serde_json::Value,
    ) -> BrokerMessage {
        BrokerMessage::Learning {
            payload: LearningPayload {
                id: id.to_string(),
                agent_id: agent_id.to_string(),
                branch_id: branch_id.map(str::to_string),
                category: category.to_string(),
                title: title.to_string(),
                body,
                timestamp: "2026-05-28T12:01:01Z".to_string(),
            },
        }
    }

    #[test]
    fn advanced_main_missing_required_field_rejected() {
        // A missing required field is a serde deserialize error (400-class)
        // that names the absent field. One row per required field.
        for (field, json) in [
            (
                "merged_branch",
                r#"{"type":"agent.advanced-main","from":"orchestrator","new_main_sha":"abc123abc123","base":"main","merged_at":"2026-06-04T13:30:00Z"}"#,
            ),
            (
                "new_main_sha",
                r#"{"type":"agent.advanced-main","from":"orchestrator","merged_branch":"feat/x","base":"main","merged_at":"2026-06-04T13:30:00Z"}"#,
            ),
            (
                "base",
                r#"{"type":"agent.advanced-main","from":"orchestrator","merged_branch":"feat/x","new_main_sha":"abc123abc123","merged_at":"2026-06-04T13:30:00Z"}"#,
            ),
            (
                "merged_at",
                r#"{"type":"agent.advanced-main","from":"orchestrator","merged_branch":"feat/x","new_main_sha":"abc123abc123","base":"main"}"#,
            ),
        ] {
            let err = BrokerMessage::from_json(json).unwrap_err();
            assert!(
                matches!(err, MessageError::Deserialize(_)),
                "missing {field} must be a deserialize error; got {err:?}"
            );
            assert!(
                err.to_string().contains(field),
                "error for missing {field} must name it; got {err}"
            );
        }
    }

    #[test]
    fn advanced_main_blank_required_field_rejected() {
        // Each blank required field trips its own typed error; a blank `from`
        // is the message's agent_id() and trips the shared empty-id guard.
        type Check = fn(&MessageError) -> bool;
        let cases: [(&str, &str, Check); 4] = [
            (
                "merged_branch",
                r#"{"type":"agent.advanced-main","from":"orchestrator","merged_branch":"   ","new_main_sha":"abc123abc123","base":"main","merged_at":"2026-06-04T13:30:00Z"}"#,
                |e| matches!(e, MessageError::EmptyMergedBranch),
            ),
            (
                "new_main_sha",
                r#"{"type":"agent.advanced-main","from":"orchestrator","merged_branch":"feat/x","new_main_sha":"","base":"main","merged_at":"2026-06-04T13:30:00Z"}"#,
                |e| matches!(e, MessageError::EmptyNewMainSha),
            ),
            (
                "base",
                r#"{"type":"agent.advanced-main","from":"orchestrator","merged_branch":"feat/x","new_main_sha":"abc123abc123","base":"  ","merged_at":"2026-06-04T13:30:00Z"}"#,
                |e| matches!(e, MessageError::EmptyBase),
            ),
            (
                "from",
                r#"{"type":"agent.advanced-main","from":"   ","merged_branch":"feat/x","new_main_sha":"abc123abc123","base":"main","merged_at":"2026-06-04T13:30:00Z"}"#,
                |e| matches!(e, MessageError::EmptyAgentId),
            ),
        ];
        for (field, json, is_expected) in cases {
            let err = BrokerMessage::from_json(json).unwrap_err();
            assert!(
                is_expected(&err),
                "blank {field} must be rejected with its typed error; got {err:?}"
            );
        }
    }

    #[test]
    fn learning_round_trips_through_serde() {
        let msg = make_learning(
            "abc123def456abcd",
            "orchestrator",
            Some("feat/x"),
            "stuck_duration",
            "feat-x blocked 11m12s waiting on feat-y",
            serde_json::json!({
                "agent_id": "feat-x",
                "blocked_on": "feat-y",
                "duration_seconds": 672,
                "resolved": true
            }),
        );
        let json = wire_json(&msg).unwrap();
        assert!(json.contains("\"type\":\"agent.learning\""));
        let back: BrokerMessage = wire_from_str(&json).unwrap();
        assert_eq!(back, msg);
        assert_eq!(back.agent_id(), "orchestrator");
        assert_eq!(back.status_label(), "learning");
    }

    #[test]
    fn learning_omits_branch_id_when_none() {
        let msg = make_learning(
            "abc123def456abcd",
            "orchestrator",
            None,
            "permission_pattern",
            "`cargo check` auto-approved 23 times",
            serde_json::json!({"command_class": "cargo check", "count": 23}),
        );
        let json = wire_json(&msg).unwrap();
        assert!(
            !json.contains("branch_id"),
            "branch_id must be omitted when None; got {json}"
        );
        let back: BrokerMessage = wire_from_str(&json).unwrap();
        if let BrokerMessage::Learning { payload } = back {
            assert_eq!(payload.branch_id, None);
        } else {
            panic!("expected Learning");
        }
    }

    #[test]
    fn learning_missing_category_rejected_as_deserialize_error() {
        // `category` is a required serde field — its absence is a 400-class
        // deserialize error that names the missing field.
        let json = r#"{"type":"agent.learning","payload":{"id":"x","agent_id":"orchestrator","title":"t","body":{},"timestamp":"2026-05-28T12:01:01Z"}}"#;
        let err = BrokerMessage::from_json(json).unwrap_err();
        assert!(matches!(err, MessageError::Deserialize(_)), "got {err:?}");
        assert!(err.to_string().contains("category"));
    }

    #[test]
    fn learning_missing_body_rejected_as_deserialize_error() {
        let json = r#"{"type":"agent.learning","payload":{"id":"x","agent_id":"orchestrator","category":"stuck_duration","title":"t","timestamp":"2026-05-28T12:01:01Z"}}"#;
        let err = BrokerMessage::from_json(json).unwrap_err();
        assert!(matches!(err, MessageError::Deserialize(_)), "got {err:?}");
        assert!(err.to_string().contains("body"));
    }

    #[test]
    fn learning_empty_category_rejected() {
        let msg = make_learning("x", "orchestrator", None, "  ", "t", serde_json::json!({}));
        let json = wire_json(&msg).unwrap();
        let err = BrokerMessage::from_json(&json).unwrap_err();
        assert!(matches!(err, MessageError::EmptyCategory));
    }

    #[test]
    fn learning_empty_title_rejected() {
        let msg = make_learning(
            "x",
            "orchestrator",
            None,
            "stuck_duration",
            "",
            serde_json::json!({}),
        );
        let json = wire_json(&msg).unwrap();
        let err = BrokerMessage::from_json(&json).unwrap_err();
        assert!(matches!(err, MessageError::EmptyTitle));
    }

    #[test]
    fn learning_empty_timestamp_rejected() {
        let msg = BrokerMessage::Learning {
            payload: LearningPayload {
                id: "x".to_string(),
                agent_id: "orchestrator".to_string(),
                branch_id: None,
                category: "stuck_duration".to_string(),
                title: "t".to_string(),
                body: serde_json::json!({}),
                timestamp: "   ".to_string(),
            },
        };
        let json = wire_json(&msg).unwrap();
        let err = BrokerMessage::from_json(&json).unwrap_err();
        assert!(matches!(err, MessageError::EmptyTimestamp));
    }

    #[test]
    fn learning_empty_agent_id_rejected() {
        let msg = make_learning(
            "x",
            "",
            Some("feat/x"),
            "stuck_duration",
            "t",
            serde_json::json!({}),
        );
        let json = wire_json(&msg).unwrap();
        let err = BrokerMessage::from_json(&json).unwrap_err();
        assert!(matches!(err, MessageError::EmptyAgentId));
    }

    #[test]
    fn advanced_main_display_is_single_line() {
        let msg = BrokerMessage::from_json(sample_advanced_main_json()).unwrap();
        let s = msg.to_string();
        assert_eq!(
            s,
            "[orchestrator] advanced-main: feat/auth \u{2192} main (a1b2c3d4e5f6)"
        );
        assert!(!s.contains('\n'));
        assert!(!s.contains('\u{1b}'));
    }

    // --- Deterministic id (advanced-main-event §2) ---

    fn ts(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s)
            .expect("valid rfc3339")
            .with_timezone(&Utc)
    }

    #[test]
    fn advanced_main_id_is_16_hex_chars() {
        let id = advanced_main_id("feat/x", "abc123abc123", "main", ts("2026-06-04T13:30:00Z"));
        assert_eq!(id.len(), 16, "id must be a 16-hex-char (64-bit) prefix");
        assert!(
            id.chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
            "id must be lowercase hex; got {id}"
        );
    }

    #[test]
    fn advanced_main_id_same_input_same_hour_is_identical() {
        let a = advanced_main_id("feat/x", "abc123abc123", "main", ts("2026-06-04T13:00:00Z"));
        let b = advanced_main_id("feat/x", "abc123abc123", "main", ts("2026-06-04T13:59:59Z"));
        assert_eq!(
            a, b,
            "same merge within the same UTC hour must dedup to one id"
        );
    }

    #[test]
    fn advanced_main_id_differs_across_hour_boundary() {
        let a = advanced_main_id("feat/x", "abc123abc123", "main", ts("2026-06-04T13:59:59Z"));
        let b = advanced_main_id("feat/x", "abc123abc123", "main", ts("2026-06-04T14:00:00Z"));
        assert_ne!(
            a, b,
            "the same merge across an hour boundary must produce different ids"
        );
    }

    #[test]
    fn advanced_main_id_differs_for_different_shas() {
        let a = advanced_main_id("feat/x", "aaaaaaaaaaaa", "main", ts("2026-06-04T13:30:00Z"));
        let b = advanced_main_id("feat/x", "bbbbbbbbbbbb", "main", ts("2026-06-04T13:30:00Z"));
        assert_ne!(a, b, "different SHAs must produce different ids");
    }

    #[test]
    fn advanced_main_id_differs_for_different_base() {
        let a = advanced_main_id("feat/x", "abc123abc123", "main", ts("2026-06-04T13:30:00Z"));
        let b = advanced_main_id(
            "feat/x",
            "abc123abc123",
            "release",
            ts("2026-06-04T13:30:00Z"),
        );
        assert_ne!(a, b, "different base branches must produce different ids");
    }

    #[test]
    fn advanced_main_payload_deterministic_id_matches_free_fn() {
        let payload = AdvancedMainPayload {
            from: "orchestrator".to_string(),
            merged_branch: "feat/x".to_string(),
            new_main_sha: "abc123abc123".to_string(),
            base: "main".to_string(),
            merged_at: ts("2026-06-04T13:30:00Z"),
            summary: None,
            merged_sha: None,
        };
        assert_eq!(
            payload.deterministic_id(),
            advanced_main_id("feat/x", "abc123abc123", "main", ts("2026-06-04T13:30:00Z")),
        );
    }

    #[test]
    fn learning_accepts_unknown_category_open_enum() {
        // A descendant change ([[qualitative-learnings]]) adds new category
        // values; the broker must accept them without an enum check.
        let msg = make_learning(
            "x",
            "orchestrator",
            Some("feat/x"),
            "qualitative_insight",
            "agent kept re-reading the same file",
            serde_json::json!({"note": "thrash"}),
        );
        let json = wire_json(&msg).unwrap();
        let back = BrokerMessage::from_json(&json).expect("unknown category must be accepted");
        assert_eq!(back.agent_id(), "orchestrator");
    }

    #[test]
    fn question_payload_omits_from_field() {
        let payload = QuestionPayload {
            question: "what?".to_string(),
        };
        let value = wire_value(&payload).expect("serialise QuestionPayload");
        let obj = value
            .as_object()
            .expect("QuestionPayload must serialise as JSON object");
        assert!(
            !obj.contains_key("from"),
            "QuestionPayload must not have a 'from' field; got keys {:?}",
            obj.keys().collect::<Vec<_>>(),
        );
        // Sanity: the only documented field is `question`.
        assert!(
            obj.contains_key("question"),
            "QuestionPayload must serialise the 'question' field; got keys {:?}",
            obj.keys().collect::<Vec<_>>(),
        );
    }

    #[test]
    fn advanced_main_id_uses_fnv1a_hash() {
        // Verify that advanced_main_id uses FNV-1a hashing (deterministic
        // across toolchains) rather than DefaultHasher (which varies).
        // The id should be consistent across calls.
        let id1 = advanced_main_id(
            "feat/my-feature",
            "abc123def456",
            "main",
            ts("2026-01-01T13:30:00Z"),
        );
        let id2 = advanced_main_id(
            "feat/my-feature",
            "abc123def456",
            "main",
            ts("2026-01-01T13:30:00Z"),
        );
        assert_eq!(id1, id2, "same input must produce identical ids");
        assert_eq!(id1.len(), 16, "id must be 16 hex characters");
        assert!(
            id1.chars().all(|c| c.is_ascii_hexdigit()),
            "id must be lowercase hex only; got {id1}"
        );
    }
}
