//! Message routing, cursor-based polling, and log flush.
//!
//! Contains the core delivery logic for the broker: publishing messages
//! to agent inboxes, polling with cursor-based pagination, snapshot
//! queries for the dashboard, and the background log flush thread.

use std::fs::OpenOptions;
use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use super::messages::BrokerMessage;
use super::{AgentRecord, AgentStatusEntry, BrokerState, BrokerStateInner};
use crate::surface::ROOT_AGENT_ID;

/// Returns the sender's `agent_id` for a message.
///
/// For most variants this is the top-level `agent_id` field. For `Verified`,
/// `Feedback`, and `Answer`, the `agent_id` identifies the target, so the
/// sender lives inside the payload (`verified_by` / `from`).
pub(crate) fn sender_id(msg: &BrokerMessage) -> &str {
    match msg {
        BrokerMessage::Status { agent_id, .. }
        | BrokerMessage::Artifact { agent_id, .. }
        | BrokerMessage::Blocked { agent_id, .. }
        | BrokerMessage::Question { agent_id, .. }
        | BrokerMessage::Intent { agent_id, .. } => agent_id,
        BrokerMessage::Verified { payload, .. } => &payload.verified_by,
        BrokerMessage::Feedback { payload, .. } => &payload.from,
        // Like Feedback: the envelope names the target, the sender is
        // the payload's `from` (typically "supervisor").
        BrokerMessage::Answer { payload, .. } => &payload.from,
        // The sender identity lives in the payload's `from` (typically
        // "supervisor"), like Verified/Feedback.
        BrokerMessage::AdvancedMain { payload } => &payload.from,
        // The learning's sender lives in the payload (no envelope id).
        BrokerMessage::Learning { payload } => &payload.agent_id,
        // Broker-emitted; the branch it nudges is the closest identity.
        BrokerMessage::VerifyNow { branch_id, .. } => branch_id,
        // A verdict: the envelope names the frozen agent, the sender is the
        // root identity whose credential `/publish` demands.
        BrokerMessage::Freeze { .. } => ROOT_AGENT_ID,
    }
}
/// Whether a message updates the agent roster (`/status` `agents[]`).
///
/// Only messages whose sender is the real top-level `agent_id` —
/// `Status`, `Artifact`, `Blocked`, `Intent` — may mint or mutate a roster
/// row. `Feedback`, `Answer`, `Question`, `Verified`, and `AdvancedMain` carry
/// the sender's identity in *payload* fields (`from` / `verified_by`); harvesting
/// those into the roster mints phantom rows (W15-16: a `from:"human"` feedback
/// created a `"human"` agent that never heartbeats). `VerifyNow` is
/// broker-internal, and `Freeze` names its target, not its sender. All excluded variants are still routed and stored by
/// [`route_message`]; they just never touch the roster.
fn upserts_roster(msg: &BrokerMessage) -> bool {
    matches!(
        msg,
        BrokerMessage::Status { .. }
            | BrokerMessage::Artifact { .. }
            | BrokerMessage::Blocked { .. }
            | BrokerMessage::Intent { .. }
    )
}

/// Returns the `modified_files` list carried by `msg`, if the variant has
/// one. Only `Status` and `Artifact` payloads report a file set; every other
/// variant returns `None` so [`update_agent_record`] leaves the tracked set
/// unchanged rather than clobbering it with an absent list.
fn modified_files_of(msg: &BrokerMessage) -> Option<&Vec<String>> {
    match msg {
        BrokerMessage::Status { payload, .. } => Some(&payload.modified_files),
        BrokerMessage::Artifact { payload, .. } => Some(&payload.modified_files),
        _ => None,
    }
}

/// Phase-label prefix covering the bundled stuck-detection helper's
/// prompt and stream-timeout alerts (`stuck-on-prompt`,
/// `stuck-stream-timeout`).
const STALL_ALERT_PHASE_PREFIX: &str = "stuck";

/// The helper's remaining synthetic alert phases, which do not share the
/// `stuck` prefix but are the same kind of message: a report *about* a
/// wave that is not moving.
/// `blocked-on-supervisor` is the phase a pre-rename helper still publishes.
const STALL_ALERT_PHASES: &[&str] = &[
    "context-bloat",
    "no-progress",
    "finished-idle",
    "blocked-on-orchestrator",
    "blocked-on-supervisor",
];

/// Whether `phase` is one of the stuck-detection helper's synthetic alerts
/// rather than an agent's own lifecycle phase.
///
/// Every phase the helper publishes is an observation about the wave being
/// stuck — not the wave moving. `no-progress` is the plainest case: it says
/// in its own name that nothing is progressing, and counting its arrival as
/// progress would reset the very clock it is reporting on.
fn is_stall_alert_phase(phase: Option<&str>) -> bool {
    phase
        .is_some_and(|p| p.starts_with(STALL_ALERT_PHASE_PREFIX) || STALL_ALERT_PHASES.contains(&p))
}

/// Whether accepting `msg` means the *wave* progressed.
///
/// Progress is a wave phase advancing or a branch tip moving — the branch tip
/// is the watcher's business (`watcher::watch_worktree`), so this function
/// decides only the message half. A wave phase advances on an `agent.status`
/// whose status or phase differs from the sender's recorded values, and on an
/// `agent.artifact`, `agent.verified`, `agent.feedback` or
/// `agent.advanced-main`.
///
/// Nothing else counts, and the exclusions are the point of the signal:
///
/// - A **repeated status** keeps `last_seen` fresh by design — that is exactly
///   how a 13-day stall hid behind a roster of `working` agents. Its
///   `modified_files` are ignored too, so uncommitted churn in a worktree the
///   watcher is polling never reads as progress.
/// - An **`agent.question`** is the drive loop escalating a live permission
///   prompt, and it re-escalates the same prompt after each dedup window; an
///   **`agent.learning`** is the record it writes for that escalation. Both
///   keep arriving while the wave sits on the unanswered prompt this signal
///   exists to reveal.
/// - `agent.blocked`, `agent.intent`, `agent.answer` and the broker's own
///   `supervisor.verify-now` nudge move no phase and no branch tip.
///
/// Call it **before** [`update_agent_record`] overwrites the record, under the
/// same write lock, so "differs from the recorded values" compares against the
/// state the broker held when the message arrived.
///
/// This is the semantic-handling site a new [`BrokerMessage`] variant must be
/// classified at (AGENTS.md's enum-variant ripple list): the match is
/// exhaustive, so the compiler names it.
#[must_use]
pub fn message_is_progress(inner: &BrokerStateInner, msg: &BrokerMessage) -> bool {
    match msg {
        BrokerMessage::Status { agent_id, payload } => {
            // A stall-alert phase is the stuck-detection helper reporting,
            // ABOUT an agent, that the wave is not moving. Counting its
            // arrival as a phase advance would let the detection of a stall
            // reset the stall clock — the signal would switch itself off
            // precisely when it starts firing. Moving *out* of such a phase
            // is an ordinary advance and still counts, because the
            // comparison below only sees the incoming phase.
            if is_stall_alert_phase(payload.phase.as_deref()) {
                return false;
            }
            // The drive loop's report that a headless orchestrator one-shot
            // finished is its own bookkeeping, not the wave moving: whatever
            // the one-shot changed reaches the broker as its own messages
            // (an artifact, a verdict, an advanced-main).
            if agent_id == crate::surface::ROOT_AGENT_ID
                && payload.phase.as_deref() == Some(crate::supervisor::escalation::OUTCOME_PHASE)
            {
                return false;
            }
            match inner
                .agents
                .get(agent_id)
                .and_then(|r| r.last_status_and_phase.as_ref())
            {
                // The agent's first status is news by definition.
                None => true,
                Some((status, phase)) => payload.status != *status || payload.phase != *phase,
            }
        }
        BrokerMessage::Artifact { .. }
        | BrokerMessage::Verified { .. }
        | BrokerMessage::Feedback { .. }
        | BrokerMessage::AdvancedMain { .. } => true,
        BrokerMessage::Blocked { .. }
        | BrokerMessage::Question { .. }
        | BrokerMessage::Intent { .. }
        | BrokerMessage::Answer { .. }
        | BrokerMessage::Learning { .. }
        | BrokerMessage::VerifyNow { .. }
        // A freeze stops the branch while it is verified; the verdict that
        // follows is the progress.
        | BrokerMessage::Freeze { .. } => false,
    }
}

/// Updates (or creates) the agent record and inbox for the message sender.
fn update_agent_record(inner: &mut BrokerStateInner, msg: &BrokerMessage) {
    // Roster is populated only from status-publishing senders (W15-16). The
    // excluded variants — feedback/question/verified (payload identity
    // fields) and the broker-internal verify-now nudge — are routed and
    // stored by the caller but must not create or mutate a roster row.
    if !upserts_roster(msg) {
        return;
    }

    let ttl = inner.republish_working_ttl;
    let agent_id = sender_id(msg).to_string();
    let status = msg.status_label().to_string();
    let now = std::time::Instant::now();

    // Bug 8: an `agent.artifact status: "committed"` event stamps the record
    // so the watcher can gate post-commit `working` re-entry against the TTL.
    let is_committed_artifact =
        matches!(msg, BrokerMessage::Artifact { payload, .. } if payload.status == "committed");

    let record = inner
        .agents
        .entry(agent_id.clone())
        .or_insert_with(|| AgentRecord {
            agent_id: agent_id.clone(),
            status: String::new(),
            last_seen: now,
            last_message: None,
            last_committed_at: None,
            modified_files: Vec::new(),
            last_status_and_phase: None,
        });

    // Make terminal states sticky: only update status if the new status is also terminal
    // or if the current status is not terminal.
    let is_terminal_status = |s: &str| matches!(s, "done" | "verified" | "blocked" | "committed");

    // Bug 8: `committed` is transient — a `working` status observed within the
    // configured TTL after the committed event re-enters the working state.
    // With TTL == 0 the v0.5.0 "committed is terminal" behaviour is preserved.
    let committed_reentry = record.status == "committed"
        && status == "working"
        && !ttl.is_zero()
        && record.last_committed_at.is_some_and(|t| t.elapsed() <= ttl);

    // A finished rebase announces rewritten history, not a lifecycle step,
    // so it leaves the agent's status where it was.
    let is_rewrite_announcement =
        matches!(msg, BrokerMessage::Artifact { payload, .. } if payload.status == "rewritten");

    if is_rewrite_announcement {
        // An agent first seen through a rebase has evidently been working.
        if record.status.is_empty() {
            record.status = "working".to_string();
        }
    } else if committed_reentry
        || !is_terminal_status(&record.status)
        || is_terminal_status(&status)
    {
        record.status = status;
    }

    if is_committed_artifact {
        record.last_committed_at = Some(now);
    }

    record.last_seen = now;
    record.last_message = Some(msg.clone());

    // Wave-progress classification compares an incoming `agent.status`
    // against the agent's last *status* — not against `record.status`, which
    // sticks at a terminal label, nor against `last_message`, which any
    // roster-upserting variant overwrites. See `last_status_and_phase`.
    if let BrokerMessage::Status { payload, .. } = msg {
        record.last_status_and_phase = Some((payload.status.clone(), payload.phase.clone()));
    }

    // `supervisor-branch-refresh` gate 1 (design D1): track the latest
    // modified-file set on its own field, separate from `last_message`,
    // because a later `Blocked`/`Intent` message would otherwise overwrite
    // `last_message` and make cleanliness undecidable from it alone.
    if let Some(files) = modified_files_of(msg) {
        record.modified_files.clone_from(files);
    }

    // CLI is pre-filled authoritatively at launch — the supervisor from
    // `[supervisor].cli`/`default_cli` via `with_seeded_cli`, and each coding
    // agent from its `WatchTarget` (per-repo session JSON). The bundled skills
    // do NOT make agents self-report their CLI (git-paw knows it; an agent
    // would only be guessing). This block is a defensive fallback: if some
    // `agent.status` ever does carry a `cli`, fill the map only when empty so
    // it can never clobber the authoritative prefill.
    if let BrokerMessage::Status { payload, .. } = msg
        && let Some(cli) = payload.cli.as_ref()
        && !cli.is_empty()
    {
        inner
            .agent_clis
            .entry(agent_id.clone())
            .or_insert_with(|| cli.clone());
    }

    // Ensure inbox exists for the sender
    inner.queues.entry(agent_id).or_default();
}

/// Publishes a message through the broker.
///
/// - Updates the sender's [`AgentRecord`]
/// - Assigns a global sequence number
/// - Routes the message to the appropriate inboxes:
///   - `Status` -- record update only, no inbox routing
///   - `Artifact` -- broadcast to every other registered agent's inbox
///   - `Blocked` -- delivered to `payload.from`'s inbox (if registered)
/// - Appends the message to the in-memory log
///
/// Returns the sequence number the message was logged under.
pub fn publish_message(state: &Arc<BrokerState>, msg: &BrokerMessage) -> u64 {
    let seq = state.next_seq();
    let (progressed, verified_tip) = {
        let mut inner = state.write();

        // Classify before the record is overwritten: "differs from the
        // recorded values" is only answerable against the pre-update state.
        let progressed = message_is_progress(&inner, msg);

        update_agent_record(&mut inner, msg);
        let verified_tip = record_verification_state(&mut inner, msg);

        // Append to the in-memory message log
        inner
            .message_log
            .push((seq, SystemTime::now(), msg.clone()));

        // Route based on message type
        route_message(&mut inner, msg, seq);

        (progressed, verified_tip)
    };
    // Persist a verified tip beside its worktree, outside the lock, so a
    // restarted broker can restore it (see `start_broker_with`).
    if let Some((worktree, sha)) = verified_tip {
        crate::freeze::record_verified_tip(&worktree, &sha);
    }

    if progressed {
        state.mark_progress();
    }
    // Wake every `GET /log` long-poll waiter now the log has grown. Done
    // outside the write lock so a waiter that re-checks immediately is not
    // blocked by the publisher it was waiting for.
    state.notify_published();

    // Forward to the learnings aggregator after delivery completes. The
    // aggregator only writes to a markdown file — it does NOT publish back
    // into the broker.
    if let Some(agg) = state.learnings.as_ref()
        && let Ok(mut a) = agg.lock()
    {
        a.observe(msg);
    }

    // Delivery check: a commit made while orchestrator feedback or a freeze
    // sits unread in the committer's inbox raises one question for the
    // orchestrator, so an instruction the worker never read cannot pass
    // silently. Published after the lock is released, and ahead of the
    // commit's verify nudge so the orchestrator reads it first.
    if let BrokerMessage::Artifact { agent_id, payload } = msg
        && payload.status == "committed"
        && let Some(unread) = take_unflagged_unread(state, agent_id)
    {
        let seqs = unread
            .iter()
            .map(u64::to_string)
            .collect::<Vec<_>>()
            .join(", ");
        let question = BrokerMessage::Question {
            agent_id: DELIVERY_CHECK_SENDER.to_string(),
            payload: super::messages::QuestionPayload {
                question: format!(
                    "[delivery] '{agent_id}' committed {} over unread orchestrator messages \
                     (seq {seqs}). Check whether the commit followed them.",
                    payload.sha.as_deref().unwrap_or("(sha not reported)")
                ),
            },
        };
        publish_message(state, &question);
    }

    // Verification nudge: when the feature is enabled, a `committed`
    // artifact draws a `verify-now` with trigger `commit`, and a `done`
    // artifact (the worker's change-complete signal) one with trigger
    // `complete`; a `rewritten` artifact draws none. The orchestrator
    // verifies on an explicit event rather than noticing it during a sweep,
    // and never batches one agent's event with another's. Emitted as a
    // separate message (recursive publish) so it gets its own sequence
    // number, lands in the log, and routes to the orchestrator inbox;
    // `update_agent_record` skips it so it does not perturb the agent's
    // record.
    if state.verify_on_commit_nudge
        && let BrokerMessage::Artifact { agent_id, payload } = msg
        && let Some(trigger) = verify_trigger(&payload.status)
    {
        let nudge = BrokerMessage::VerifyNow {
            branch_id: agent_id.clone(),
            trigger: Some(trigger.to_string()),
            sha: payload.sha.clone(),
        };
        publish_message(state, &nudge);
    }

    // Merge check: an advanced-main whose merged tip is not the last
    // verified tip of that branch's agent raises one question for the
    // orchestrator. Published after the lock is released, like the nudge.
    if let BrokerMessage::AdvancedMain { payload } = msg
        && let Some(merged_sha) = payload.merged_sha.as_deref()
    {
        let agent_id = super::messages::slugify_branch(&payload.merged_branch);
        let verified = state.read().verified_shas.get(&agent_id).cloned();
        // Sent as the broker's own merge-check identity, not the worker's:
        // the question is for the orchestrator, never a worker's to answer.
        if !verified
            .as_deref()
            .is_some_and(|v| same_commit(v, merged_sha))
        {
            let question = BrokerMessage::Question {
                agent_id: MERGE_CHECK_SENDER.to_string(),
                payload: super::messages::QuestionPayload {
                    question: format!(
                        "[merge-check] '{}' merged at {merged_sha}, but its last verified tip is {}. \
                         Verify the merged tip, or confirm the difference is intended.",
                        payload.merged_branch,
                        verified.as_deref().unwrap_or("not recorded")
                    ),
                },
            };
            publish_message(state, &question);
        }
    }

    // opsx role-gating guard: when a `committed` artifact arrives and a
    // role-gating context is attached, classify the commit and publish
    // feedback/learning if a non-supervisor agent performed archive activity
    // under the OpenSpec engine. Runs after the write lock is released (it
    // publishes its own messages, mirroring the verify-now nudge above). The
    // guard itself re-checks activation, so this only filters on the cheap
    // message shape here.
    if let Some(ctx) = state.role_gating.as_ref()
        && let BrokerMessage::Artifact { agent_id, payload } = msg
        && payload.status == "committed"
    {
        crate::opsx::role_guard::run_guard(state, agent_id, payload, ctx);
    }

    seq
}

/// Sender id of the broker's `[delivery]` questions. Like
/// [`MERGE_CHECK_SENDER`], not a coding agent's id, and reserved: `/publish`
/// refuses it.
pub const DELIVERY_CHECK_SENDER: &str = "delivery-check";

/// Whether `msg` is an orchestrator instruction a worker must read before
/// committing: orchestrator `agent.feedback` or `orchestrator.freeze`.
fn is_orchestrator_instruction(msg: &BrokerMessage) -> bool {
    match msg {
        BrokerMessage::Feedback { payload, .. } => payload.from == ROOT_AGENT_ID,
        BrokerMessage::Freeze { .. } => true,
        _ => false,
    }
}

/// Whether `seq` is recorded as typed into `agent_id`'s pane.
fn is_pane_delivered(inner: &BrokerStateInner, agent_id: &str, seq: u64) -> bool {
    inner
        .pane_delivered
        .get(agent_id)
        .is_some_and(|seqs| seqs.contains(&seq))
}

/// The `seq`s of `agent_id`'s unread orchestrator instructions, when that
/// set is non-empty and differs from the set its last `[delivery]` question
/// named. Records the returned set as flagged. An instruction already typed
/// into the agent's pane counts as read.
fn take_unflagged_unread(state: &Arc<BrokerState>, agent_id: &str) -> Option<Vec<u64>> {
    let mut inner = state.write();
    let cursor = inner.read_through.get(agent_id).copied().unwrap_or(0);
    let unread: Vec<u64> = inner
        .queues
        .get(agent_id)?
        .iter()
        .filter(|(seq, m)| {
            *seq > cursor
                && is_orchestrator_instruction(m)
                && !is_pane_delivered(&inner, agent_id, *seq)
        })
        .map(|(seq, _)| *seq)
        .collect();
    if unread.is_empty() || inner.delivery_flagged.get(agent_id) == Some(&unread) {
        return None;
    }
    inner
        .delivery_flagged
        .insert(agent_id.to_string(), unread.clone());
    Some(unread)
}

/// Records orchestrator instruction `seq` as typed into `agent_id`'s pane.
/// Returns `false`, recording nothing, when `seq` is not an orchestrator
/// `agent.feedback` or `orchestrator.freeze` in that agent's inbox.
pub fn record_pane_delivered(state: &Arc<BrokerState>, agent_id: &str, seq: u64) -> bool {
    let mut inner = state.write();
    let is_instruction = inner.queues.get(agent_id).is_some_and(|q| {
        q.iter()
            .any(|(s, m)| *s == seq && is_orchestrator_instruction(m))
    });
    if !is_instruction {
        return false;
    }
    let seqs = inner
        .pane_delivered
        .entry(agent_id.to_string())
        .or_default();
    if let Err(at) = seqs.binary_search(&seq) {
        seqs.insert(at, seq);
    }
    true
}

/// The pane-delivered `seq`s above `agent_id`'s read cursor, ascending.
pub fn pane_delivered_unread(inner: &BrokerStateInner, agent_id: &str) -> Vec<u64> {
    let cursor = inner.read_through.get(agent_id).copied().unwrap_or(0);
    inner
        .pane_delivered
        .get(agent_id)
        .into_iter()
        .flatten()
        .copied()
        .filter(|seq| *seq > cursor)
        .collect()
}

/// Records that `agent_id` polled its inbox from `since`, advancing its read
/// cursor when `since` exceeds the recorded one. The cursor never rewinds.
///
/// A `since` above the highest sequence number this broker has assigned is a
/// cursor kept from an earlier broker, whose numbering this one restarted: it
/// proves nothing about this broker's messages, so it records nothing (and
/// [`poll_messages`] answers it from the start of the inbox). An agent with no
/// inbox records nothing either.
pub fn record_read(state: &Arc<BrokerState>, agent_id: &str, since: u64) {
    if since > state.last_seq() {
        return;
    }
    let mut inner = state.write();
    if !inner.queues.contains_key(agent_id) {
        return;
    }
    let cursor = inner.read_through.entry(agent_id.to_string()).or_default();
    *cursor = (*cursor).max(since);
}

/// One agent's read state: its cursor and the messages from the
/// orchestrator in its inbox above it, as `(seq, logged_at)`, oldest first.
/// Messages typed into the agent's pane are left out; see
/// [`pane_delivered_unread`].
pub fn unread_orchestrator_messages(
    inner: &BrokerStateInner,
    agent_id: &str,
) -> (u64, Vec<(u64, SystemTime)>) {
    let cursor = inner.read_through.get(agent_id).copied().unwrap_or(0);
    let mut unread: Vec<(u64, SystemTime)> = inner
        .queues
        .get(agent_id)
        .into_iter()
        .flatten()
        .filter(|(seq, m)| {
            *seq > cursor
                && sender_id(m) == ROOT_AGENT_ID
                && !is_pane_delivered(inner, agent_id, *seq)
        })
        .map(|(seq, _)| {
            let logged_at = inner
                .message_log
                .iter()
                .find(|(s, _, _)| s == seq)
                .map_or(SystemTime::now(), |(_, t, _)| *t);
            (*seq, logged_at)
        })
        .collect();
    unread.sort_by_key(|(seq, _)| *seq);
    (cursor, unread)
}

/// Sender id of the broker's `[merge-check]` questions. Not a coding agent's
/// id, so the drive loop never hands one off as a worker's own question.
/// Reserved: `/publish` refuses it.
pub const MERGE_CHECK_SENDER: &str = "merge-check";

/// The verify-nudge trigger an artifact `status` draws, if any: `commit` for
/// `committed`, `complete` for `done`. A `rewritten` artifact, and every
/// other status, draws none.
fn verify_trigger(status: &str) -> Option<&'static str> {
    match status {
        "committed" => Some(super::messages::VERIFY_TRIGGER_COMMIT),
        "done" => Some(super::messages::VERIFY_TRIGGER_COMPLETE),
        _ => None,
    }
}

/// Whether two commit ids name the same commit, allowing either to be an
/// abbreviation of the other (sweep.sh and the hooks may differ in length).
fn same_commit(a: &str, b: &str) -> bool {
    let (a, b) = (a.trim(), b.trim());
    !a.is_empty() && !b.is_empty() && (a.starts_with(b) || b.starts_with(a))
}

/// Records the verified tip and the frozen state a verdict carries.
///
/// `agent.verified` records its `sha` (when present) as the agent's last
/// verified tip; `orchestrator.freeze` records the agent as frozen; an
/// `agent.verified` or orchestrator `agent.feedback` clears the freeze.
/// Returns the watched worktree and tip to persist for a recorded verified
/// tip, for the caller to write once the lock is released.
fn record_verification_state(
    inner: &mut BrokerStateInner,
    msg: &BrokerMessage,
) -> Option<(std::path::PathBuf, String)> {
    let mut persist = None;
    match msg {
        BrokerMessage::Verified { agent_id, payload } => {
            if let Some(sha) = payload.sha.as_deref().filter(|s| !s.trim().is_empty()) {
                let sha = sha.trim().to_string();
                persist = inner
                    .watched_paths
                    .iter()
                    .find_map(|(path, id)| (id == agent_id).then(|| (path.clone(), sha.clone())));
                inner.verified_shas.insert(agent_id.clone(), sha);
            }
            inner.frozen.remove(agent_id);
        }
        BrokerMessage::Feedback { agent_id, payload } if payload.from == ROOT_AGENT_ID => {
            inner.frozen.remove(agent_id);
        }
        BrokerMessage::Freeze { agent_id, sha } => {
            inner.frozen.insert(agent_id.clone(), sha.clone());
        }
        _ => {}
    }
    persist
}

fn route_message(inner: &mut BrokerStateInner, msg: &BrokerMessage, seq: u64) {
    match msg {
        BrokerMessage::Status { .. } => {
            // Status messages are informational only -- not routed to inboxes
        }
        BrokerMessage::Artifact { agent_id, .. } => {
            // Broadcast to every other agent's inbox
            let targets: Vec<String> = inner
                .queues
                .keys()
                .filter(|id| id.as_str() != agent_id)
                .cloned()
                .collect();
            for target in targets {
                if let Some(inbox) = inner.queues.get_mut(&target) {
                    inbox.push((seq, msg.clone()));
                }
            }
        }
        BrokerMessage::Blocked { payload, .. } => {
            // Deliver to the target agent's inbox if it exists
            if let Some(inbox) = inner.queues.get_mut(&payload.from) {
                inbox.push((seq, msg.clone()));
            }
            // Silently drop if target has no inbox (not yet registered)
        }
        BrokerMessage::Verified { payload, .. } => {
            // Broadcast to every other agent's inbox, skipping the verifier
            let sender = payload.verified_by.clone();
            let targets: Vec<String> = inner
                .queues
                .keys()
                .filter(|id| id.as_str() != sender.as_str())
                .cloned()
                .collect();
            for target in targets {
                if let Some(inbox) = inner.queues.get_mut(&target) {
                    inbox.push((seq, msg.clone()));
                }
            }
        }
        BrokerMessage::Feedback { agent_id, .. } | BrokerMessage::Freeze { agent_id, .. } => {
            // Deliver to the target agent's inbox if it exists
            if let Some(inbox) = inner.queues.get_mut(agent_id) {
                inbox.push((seq, msg.clone()));
            }
            // Silently drop if target has no inbox (not yet registered)
        }
        BrokerMessage::Answer { agent_id, .. } => {
            // Deliver to the target agent's inbox if it exists — the
            // envelope's `agent_id` names the agent being answered,
            // mirroring Feedback routing.
            if let Some(inbox) = inner.queues.get_mut(agent_id) {
                inbox.push((seq, msg.clone()));
            }
            // Silently drop if target has no inbox (not yet registered)
        }
        BrokerMessage::Question { agent_id, payload } => {
            // Route to the supervisor inbox, creating it if absent.
            // Do NOT enqueue in sender's or any other agent's inbox.
            //
            // Duplicate suppression: a blocked agent that re-publishes the same
            // question every poll must not flood the supervisor inbox (v0.11.0
            // dogfood, 7x). Suppress the enqueue when an identical, still-resident
            // question — same `agent_id` and same text — is already in the inbox.
            // The first copy is always kept; only exact re-publishes of a
            // still-resident question are dropped. A different question, or the
            // same text from a different agent, still enqueues; once the
            // supervisor drains this question a re-ask enqueues normally.
            let inbox = inner.queues.entry(ROOT_AGENT_ID.to_string()).or_default();
            let duplicate = inbox.iter().any(|(_, m)| {
                matches!(
                    m,
                    BrokerMessage::Question { agent_id: a, payload: p }
                        if a == agent_id && p.question == payload.question
                )
            });
            if !duplicate {
                inbox.push((seq, msg.clone()));
            }
        }
        BrokerMessage::VerifyNow { .. } => {
            // Route to the supervisor inbox, creating it if absent. A
            // broker-emitted supervisor-directed signal; each nudge is a
            // distinct event and is never deduplicated.
            let inbox = inner.queues.entry(ROOT_AGENT_ID.to_string()).or_default();
            inbox.push((seq, msg.clone()));
        }
        BrokerMessage::Learning { payload } => {
            // A branch-scoped learning lands in that branch's inbox so it is
            // retrievable via `messages/<branch_id>`; a cross-cutting learning
            // (no `branch_id`) goes to the supervisor inbox. Either inbox is
            // created if absent. The record is always retained in the message
            // log (by the caller) regardless of routing.
            let target = payload.branch_id.as_deref().unwrap_or(ROOT_AGENT_ID);
            let inbox = inner.queues.entry(target.to_string()).or_default();
            inbox.push((seq, msg.clone()));
        }
        BrokerMessage::Intent { agent_id, .. } => {
            // Broadcast to every other registered agent's inbox, skipping
            // the sender. Agents without an existing inbox are silently
            // skipped — same pattern as Artifact / Verified.
            let targets: Vec<String> = inner
                .queues
                .keys()
                .filter(|id| id.as_str() != agent_id)
                .cloned()
                .collect();
            for target in targets {
                if let Some(inbox) = inner.queues.get_mut(&target) {
                    inbox.push((seq, msg.clone()));
                }
            }
        }
        BrokerMessage::AdvancedMain { payload } => {
            // Broadcast to every other registered agent's inbox, skipping the
            // publisher (`payload.from`). Every dependent agent learns the
            // base moved on its next `/messages/<id>` poll without a special
            // subscription — same broadcast pattern as Artifact / Intent.
            let sender = payload.from.clone();
            let targets: Vec<String> = inner
                .queues
                .keys()
                .filter(|id| id.as_str() != sender.as_str())
                .cloned()
                .collect();
            for target in targets {
                if let Some(inbox) = inner.queues.get_mut(&target) {
                    inbox.push((seq, msg.clone()));
                }
            }
        }
    }
}

/// Polls an agent's inbox for messages newer than `since`.
///
/// Returns `(messages, last_seq)` where `last_seq` is the **greater of
/// `since` and the highest sequence number in the result**. The cursor is
/// monotonic: it never regresses below `since`, so an empty result (nothing
/// newer than `since`, including an unknown agent) returns `since` itself,
/// not `0`. A client can therefore advance with `cursor = last_seq` on every
/// poll — including empty polls — without ever re-reading already-seen
/// messages. This is a non-destructive read -- messages remain in the inbox.
///
/// The one exception: a `since` above the highest sequence number this broker
/// has assigned was issued by an earlier broker, whose numbering this one
/// restarted. Such a poll is answered as `since = 0` — the whole inbox, with a
/// `last_seq` from this broker — so the client resyncs instead of holding a
/// cursor that would skip everything this broker delivers.
///
/// Uses a read lock only.
pub fn poll_messages(
    state: &Arc<BrokerState>,
    agent_id: &str,
    since: u64,
) -> (Vec<BrokerMessage>, u64) {
    let since = if since > state.last_seq() { 0 } else { since };
    let inner = state.read();

    let Some(inbox) = inner.queues.get(agent_id) else {
        return (Vec::new(), since);
    };

    let mut messages = Vec::new();
    let mut last_seq: u64 = since;

    for (seq, msg) in inbox {
        if *seq > since {
            messages.push(msg.clone());
            if *seq > last_seq {
                last_seq = *seq;
            }
        }
    }

    (messages, last_seq)
}

/// Returns the most recent broker messages for display in the dashboard.
///
/// Returns messages in reverse chronological order (newest first), limited
/// to the specified number of messages. Takes a read lock only during
/// the data copy operation.
pub fn recent_messages(
    state: &Arc<BrokerState>,
    limit: usize,
) -> Vec<(u64, std::time::SystemTime, BrokerMessage)> {
    let inner = state.read();
    inner
        .message_log
        .iter()
        .rev()
        .take(limit)
        .cloned()
        .collect()
}

/// Returns the broker's full message log, in chronological order (oldest
/// first), filtered to messages with `seq > since`. `since == 0` returns
/// every message.
///
/// Used by `commands::supervisor::supervisor` to reconstruct broker state from outside the
/// broker host process: the supervisor runs in a different process from the
/// broker, so it cannot read [`BrokerState`] directly. Fetching the full
/// log over HTTP lets the supervisor rebuild a state-equivalent view for
/// merge-order decisions and the session-summary write.
///
/// Takes a read lock only during the data copy.
pub fn full_log(
    state: &Arc<BrokerState>,
    since: u64,
) -> Vec<(u64, std::time::SystemTime, BrokerMessage)> {
    let inner = state.read();
    inner
        .message_log
        .iter()
        .filter(|(seq, _, _)| *seq > since)
        .cloned()
        .collect()
}

/// Returns a snapshot of all known agents' status.
///
/// Takes a read lock, clones each record into an [`AgentStatusEntry`],
/// and releases the lock. The returned value is fully owned and can be
/// used for rendering or serialization without holding any lock.
pub fn agent_status_snapshot(state: &Arc<BrokerState>) -> Vec<AgentStatusEntry> {
    let inner = state.read();
    // A roster row appears only for an agent that has actually published
    // (the `agents` map) — consistent with the status-publisher-only rule
    // (W15-16), so an unstarted or aborted pane never shows a phantom row
    // (supervisor included). The CLI column is filled from the authoritative
    // `agent_clis` seed (supervisor from config, agents from their
    // `WatchTarget`), so when a row does appear its CLI is the launcher-known
    // value — never a self-reported guess and never blank for a known pane.
    let mut out: Vec<AgentStatusEntry> = inner
        .agents
        .values()
        .map(|r| {
            let cli = inner
                .agent_clis
                .get(&r.agent_id)
                .cloned()
                .unwrap_or_default();
            // Prefer the most-recent `payload.phase` (if any) so the dashboard
            // can show it over the message-type-derived status label.
            let phase = if let Some(BrokerMessage::Status { payload, .. }) = r.last_message.as_ref()
            {
                payload.phase.clone()
            } else {
                None
            };
            AgentStatusEntry {
                agent_id: r.agent_id.clone(),
                cli,
                status: r.status.clone(),
                last_seen_seconds: r.last_seen.elapsed().as_secs(),
                last_seen: r.last_seen,
                phase,
                modified_files: r.modified_files.clone(),
            }
        })
        .collect();
    // Sort by agent_id so the dashboard rows stay in a stable order across
    // ticks — otherwise HashMap iteration order makes rows jitter on every
    // redraw.
    out.sort_by(|a, b| a.agent_id.cmp(&b.agent_id));
    out
}

/// Background loop that periodically flushes new log entries to disk.
///
/// Runs every ~5 seconds, reading new entries under a read lock and
/// writing them outside the lock. Performs a final flush when the
/// stop flag is set. Sleeps in small increments to enable prompt
/// shutdown (exits within ~100ms of the stop signal).
pub fn flush_loop(state: &Arc<BrokerState>, stop: &Arc<AtomicBool>) {
    if state.log_path.is_none() && state.event_record.is_none() {
        return;
    }

    let mut cursors = FlushCursors::default();
    let flush_interval = Duration::from_secs(5);
    let check_interval = Duration::from_millis(100);

    loop {
        // Sleep in small increments, checking the stop flag
        let mut elapsed = Duration::ZERO;
        while elapsed < flush_interval {
            if stop.load(Ordering::Acquire) {
                flush_entries(state, &mut cursors);
                return;
            }
            std::thread::sleep(check_interval);
            elapsed += check_interval;
        }

        flush_entries(state, &mut cursors);
    }
}

/// How far each flush sink has written, and the event record's path once
/// resolved.
#[derive(Debug, Default)]
struct FlushCursors {
    /// Highest sequence number written to `broker.log`.
    log: u64,
    /// Highest sequence number written to the event record.
    events: u64,
    /// The event record's path, once [`BrokerState::event_record`] answered.
    events_path: Option<std::path::PathBuf>,
}

/// Flushes new log entries to `broker.log` (as `Display` text) and to the
/// event record (as `GET /log` entry JSON lines), both from one snapshot of
/// the message log so the two never disagree about what was flushed.
///
/// Entries are kept for the event record until its path resolves. Disk
/// write failures are silently ignored (best-effort).
fn flush_entries(state: &Arc<BrokerState>, cursors: &mut FlushCursors) {
    if cursors.events_path.is_none()
        && let Some(record) = &state.event_record
    {
        cursors.events_path = record.resolve();
    }
    let log_path = state.log_path.as_deref();
    let events_path = cursors.events_path.clone();

    let since = match (log_path, &events_path) {
        (Some(_), Some(_)) => cursors.log.min(cursors.events),
        (Some(_), None) => cursors.log,
        (None, Some(_)) => cursors.events,
        (None, None) => return,
    };
    let entries: Vec<(u64, SystemTime, BrokerMessage)> = {
        let inner = state.read();
        inner
            .message_log
            .iter()
            .filter(|(seq, _, _)| *seq > since)
            .cloned()
            .collect()
    };

    if let Some(log_path) = log_path {
        write_log_lines(log_path, &entries, &mut cursors.log);
    }
    if let Some(events_path) = events_path {
        write_event_lines(&events_path, &entries, &mut cursors.events);
    }
}

/// Appends each entry past `cursor` to `broker.log` in `Display` form.
fn write_log_lines(
    log_path: &std::path::Path,
    entries: &[(u64, SystemTime, BrokerMessage)],
    cursor: &mut u64,
) {
    let fresh: Vec<_> = entries
        .iter()
        .filter(|(seq, _, _)| *seq > *cursor)
        .collect();
    if fresh.is_empty() {
        return;
    }

    let Ok(mut file) = OpenOptions::new().create(true).append(true).open(log_path) else {
        return; // Best-effort: silently ignore disk write failures
    };

    for (seq, timestamp, msg) in &fresh {
        let ts = timestamp
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or_else(|_| "0".to_string(), |d| d.as_secs().to_string());

        let line = format!("[{seq}] {ts} [{}] {msg}\n", msg.agent_id());
        let _ = file.write_all(line.as_bytes());
    }

    if let Some((max_seq, _, _)) = fresh.last() {
        *cursor = *max_seq;
    }
}

/// Appends each entry past `cursor` to the event record, one `GET /log`
/// entry object per line, in a file created `0600` and never through a
/// symbolic link.
fn write_event_lines(
    events_path: &std::path::Path,
    entries: &[(u64, SystemTime, BrokerMessage)],
    cursor: &mut u64,
) {
    let mut lines = String::new();
    let mut last = None;
    for (seq, timestamp, message) in entries.iter().filter(|(seq, _, _)| *seq > *cursor) {
        let entry = crate::broker::wire::LogEntry {
            seq: *seq,
            timestamp_unix_secs: timestamp
                .duration_since(SystemTime::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs()),
            message: message.clone(),
        };
        let Ok(json) = serde_json::to_string(&entry) else {
            continue;
        };
        lines.push_str(&json);
        lines.push('\n');
        last = Some(*seq);
    }
    let Some(last) = last else {
        return;
    };
    // Best-effort, like `broker.log`: a refused symbolic link or a failed
    // write drops these lines rather than retrying them forever.
    let _ = crate::logging::private::append_private(events_path, lines.as_bytes());
    *cursor = last;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::broker::messages::{
        AnswerPayload, ArtifactPayload, BlockedPayload, FeedbackPayload, IntentPayload,
        QuestionPayload, StatusPayload, VerifiedPayload,
    };
    use crate::broker::start_broker;
    use crate::config::BrokerConfig;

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

    fn make_question(agent_id: &str, question: &str) -> BrokerMessage {
        BrokerMessage::Question {
            agent_id: agent_id.to_string(),
            payload: QuestionPayload {
                question: question.to_string(),
            },
        }
    }

    fn make_answer(agent_id: &str, from: &str, answer: &str) -> BrokerMessage {
        BrokerMessage::Answer {
            agent_id: agent_id.to_string(),
            payload: AnswerPayload {
                from: from.to_string(),
                answer: answer.to_string(),
                re: None,
            },
        }
    }

    fn make_intent(agent_id: &str, files: &[&str], summary: &str, ttl: u64) -> BrokerMessage {
        BrokerMessage::Intent {
            agent_id: agent_id.to_string(),
            payload: IntentPayload {
                files: files
                    .iter()
                    .map(|s| crate::broker::messages::FileIntent::from(*s))
                    .collect(),
                summary: summary.to_string(),
                valid_for_seconds: ttl,
            },
        }
    }

    fn fresh_state() -> Arc<BrokerState> {
        Arc::new(BrokerState::new(None))
    }

    // === Wave-progress classification (`message_is_progress`) ===

    fn make_status_with_phase(agent_id: &str, status: &str, phase: Option<&str>) -> BrokerMessage {
        BrokerMessage::Status {
            agent_id: agent_id.to_string(),
            payload: StatusPayload {
                status: status.to_string(),
                phase: phase.map(str::to_string),
                ..Default::default()
            },
        }
    }

    fn make_advanced_main(from: &str, merged_branch: &str) -> BrokerMessage {
        BrokerMessage::AdvancedMain {
            payload: crate::broker::messages::AdvancedMainPayload {
                from: from.to_string(),
                merged_branch: merged_branch.to_string(),
                new_main_sha: "abc1234".to_string(),
                base: "main".to_string(),
                merged_at: chrono::Utc::now(),
                summary: None,
                merged_sha: None,
            },
        }
    }

    fn make_learning(agent_id: &str) -> BrokerMessage {
        BrokerMessage::Learning {
            payload: crate::broker::messages::LearningPayload {
                id: "0123456789abcdef".to_string(),
                agent_id: agent_id.to_string(),
                branch_id: None,
                category: "permission_pattern".to_string(),
                title: "escalated a permission prompt".to_string(),
                body: serde_json::json!({}),
                timestamp: "2026-10-26T00:00:00Z".to_string(),
            },
        }
    }

    /// Every [`BrokerMessage`] variant, classified against a broker that
    /// already has `feat-a` on record as `working` with no phase.
    ///
    /// The table is the guard AGENTS.md's enum-variant ripple list points at:
    /// a new variant lands here, classified, rather than silently defaulting
    /// to "not progress" (or worse, to "progress" and masking a stall).
    #[test]
    fn every_message_variant_is_classified_for_wave_progress() {
        let state = fresh_state();
        publish_message(&state, &make_status("feat-a", "working"));

        let cases: &[(&str, BrokerMessage, bool)] = &[
            (
                "a status repeating the recorded label",
                make_status("feat-a", "working"),
                false,
            ),
            (
                "a status whose label changed",
                make_status("feat-a", "done"),
                true,
            ),
            (
                "a status whose phase appeared",
                make_status_with_phase("feat-a", "working", Some("merging")),
                true,
            ),
            (
                "a status from an agent with no record yet",
                make_status("feat-new", "working"),
                true,
            ),
            (
                "an artifact",
                make_artifact("feat-a", "committed", &[]),
                true,
            ),
            (
                "a verdict",
                make_verified("feat-a", "orchestrator", None),
                true,
            ),
            (
                "feedback",
                make_feedback("feat-a", "orchestrator", &["fix the parser"]),
                true,
            ),
            (
                "an advanced main",
                make_advanced_main("orchestrator", "feat-b"),
                true,
            ),
            (
                "a question (the drive loop's escalation)",
                make_question("feat-a", "allow `cargo test`?"),
                false,
            ),
            ("a learning", make_learning("orchestrator"), false),
            (
                "a blocked report",
                make_blocked("feat-a", "peer review", "feat-b"),
                false,
            ),
            (
                "an intent",
                make_intent("feat-a", &["src/lib.rs"], "wire it up", 900),
                false,
            ),
            (
                "an answer",
                make_answer("feat-a", "orchestrator", "ship it"),
                false,
            ),
            (
                "the broker's own verify-now nudge",
                BrokerMessage::VerifyNow {
                    branch_id: "feat-a".to_string(),
                    sha: None,
                    trigger: None,
                },
                false,
            ),
            (
                "an orchestrator freeze",
                BrokerMessage::Freeze {
                    agent_id: "feat-a".to_string(),
                    sha: "abc123".to_string(),
                },
                false,
            ),
        ];

        let inner = state.read();
        for (label, msg, expected) in cases {
            assert_eq!(
                message_is_progress(&inner, msg),
                *expected,
                "{label} must {} count as wave progress",
                if *expected { "" } else { "not" }
            );
        }
    }

    /// A status that repeats the recorded label but reports a different
    /// modified-file set is still not progress: uncommitted churn moves no
    /// phase and no branch tip.
    #[test]
    fn a_repeated_status_with_new_modified_files_is_not_progress() {
        let state = fresh_state();
        publish_message(&state, &make_status("feat-a", "working"));

        let churn = BrokerMessage::Status {
            agent_id: "feat-a".to_string(),
            payload: StatusPayload {
                status: "working".to_string(),
                modified_files: vec!["src/lib.rs".to_string()],
                ..Default::default()
            },
        };
        assert!(!message_is_progress(&state.read(), &churn));
    }

    /// A status that only drops a previously reported phase is a phase
    /// change, so it is progress.
    #[test]
    fn a_status_that_clears_its_phase_is_progress() {
        let state = fresh_state();
        publish_message(
            &state,
            &make_status_with_phase("orchestrator", "working", Some("audit")),
        );

        assert!(message_is_progress(
            &state.read(),
            &make_status("orchestrator", "working")
        ));
    }

    /// A repeated heartbeat from an agent whose RECORDED status is stuck at
    /// a terminal label is still a repeat, and still not progress.
    ///
    /// `update_agent_record` keeps `record.status` sticky at `committed` once
    /// the post-commit TTL lapses, so an agent that committed and then keeps
    /// heartbeating `working` never changes the recorded label. Comparing an
    /// incoming status against that field would make every one of those
    /// heartbeats read as a change — perpetual progress for an agent that is
    /// doing nothing but repeating itself, which is the precise shape of the
    /// stall this signal exists to reveal.
    #[test]
    fn a_repeated_heartbeat_under_a_sticky_terminal_status_is_not_progress() {
        let state = fresh_state();
        // TTL 0 keeps `committed` terminal, so the record never re-enters
        // `working` however many heartbeats arrive.
        state.set_republish_working_ttl(std::time::Duration::ZERO);
        publish_message(&state, &make_artifact("feat-a", "committed", &[]));
        publish_message(&state, &make_status("feat-a", "working"));

        assert_eq!(
            state.read().agents["feat-a"].status,
            "committed",
            "precondition: the recorded status is sticky at the terminal label"
        );
        assert!(
            !message_is_progress(&state.read(), &make_status("feat-a", "working")),
            "a heartbeat repeating the agent's own last status is not progress, \
             whatever the sticky record says"
        );

        // And it does not move the wave clock, over a run of them.
        state.set_last_progress_unix_secs(1_000);
        for _ in 0..12 {
            publish_message(&state, &make_status("feat-a", "working"));
        }
        assert_eq!(state.wave_status().last_progress_unix_secs, 1_000);
    }

    /// An unrelated roster-upserting message between two identical
    /// heartbeats does not make the second one look new.
    ///
    /// `last_message` is overwritten by `Intent` (and `Blocked`, and
    /// `Artifact`), so reading the prior phase from it would compare a
    /// heartbeat against whatever happened to arrive in between.
    #[test]
    fn an_intent_between_two_identical_heartbeats_does_not_fake_progress() {
        let state = fresh_state();
        publish_message(
            &state,
            &make_status_with_phase("orchestrator", "working", Some("sweep")),
        );
        publish_message(
            &state,
            &make_intent("orchestrator", &["src/lib.rs"], "look at it", 900),
        );

        assert!(
            !message_is_progress(
                &state.read(),
                &make_status_with_phase("orchestrator", "working", Some("sweep"))
            ),
            "the heartbeat repeats the agent's last status and phase"
        );
    }

    /// Every synthetic phase the bundled stuck-detection helper publishes.
    ///
    /// Kept beside the classifier's own list so a new alert phase added to
    /// `sweep.sh` without a matching exclusion shows up as a failure here
    /// rather than as a wave clock that quietly never stalls.
    const HELPER_ALERT_PHASES: &[&str] = &[
        "stuck-on-prompt",
        "stuck-stream-timeout",
        "context-bloat",
        "no-progress",
        "finished-idle",
        "blocked-on-orchestrator",
        "blocked-on-supervisor",
    ];

    /// `broker-runtime` scenario "A stuck-detection alert is not progress":
    /// every phase the helper publishes is a report that the wave is NOT
    /// moving. Treating any of them as a phase advance would let the
    /// detection of a stall reset the stall clock — the signal switching
    /// itself off exactly when it starts firing. `no-progress` is the
    /// plainest case: it says so in its own name.
    #[test]
    fn a_stuck_detection_alert_is_not_progress() {
        let state = fresh_state();
        publish_message(&state, &make_status("feat-a", "working"));
        state.set_last_progress_unix_secs(1_000);

        for phase in HELPER_ALERT_PHASES {
            let alert = make_status_with_phase("feat-a", "working", Some(phase));
            assert!(
                !message_is_progress(&state.read(), &alert),
                "`{phase}` is a stall report, not a phase advance"
            );
            publish_message(&state, &alert);
        }

        assert_eq!(
            state.wave_status().last_progress_unix_secs,
            1_000,
            "detecting the stall must not reset the stall clock"
        );
    }

    /// `broker-runtime` scenario "A finished-idle alert is not progress": a
    /// worker that committed and went idle is reported, not advanced, and the
    /// report leaves its recorded `committed` status alone.
    #[test]
    fn a_finished_idle_alert_is_not_progress() {
        let state = fresh_state();
        publish_message(&state, &make_status("feat-a", "committed"));
        state.set_last_progress_unix_secs(1_000);

        let alert = make_status_with_phase("feat-a", "committed", Some("finished-idle"));
        assert!(!message_is_progress(&state.read(), &alert));
        publish_message(&state, &alert);

        assert_eq!(state.wave_status().last_progress_unix_secs, 1_000);
        assert_eq!(state.read().agents["feat-a"].status, "committed");
    }

    /// The exclusion set is exactly the helper's alert phases, and
    /// `broker-runtime` scenario "An ordinary phase is still progress": a
    /// real lifecycle phase remains a phase advance.
    #[test]
    fn only_the_helpers_alert_phases_are_excluded() {
        for phase in HELPER_ALERT_PHASES {
            assert!(is_stall_alert_phase(Some(phase)), "{phase}");
        }
        assert!(!is_stall_alert_phase(None));

        let state = fresh_state();
        publish_message(&state, &make_status("orchestrator", "working"));
        for phase in ["sweep", "audit", "merge", "feedback", "idle", "checkpoint"] {
            assert!(
                !is_stall_alert_phase(Some(phase)),
                "`{phase}` is the supervisor's own lifecycle phase"
            );
            assert!(
                message_is_progress(
                    &state.read(),
                    &make_status_with_phase("orchestrator", "working", Some(phase))
                ),
                "`{phase}` is a real phase advance and must count as progress"
            );
        }
    }

    /// `broker-runtime` scenario "A hand-off outcome is not progress": the
    /// drive loop's report that a headless orchestrator one-shot finished is
    /// its own bookkeeping, so it never resets the stall clock — not even
    /// when it changes the supervisor's recorded phase.
    #[test]
    fn a_hand_off_outcome_is_not_progress() {
        let state = fresh_state();
        publish_message(
            &state,
            &make_status_with_phase("orchestrator", "working", Some("sweep")),
        );
        state.set_last_progress_unix_secs(1_000);

        let outcome = crate::supervisor::escalation::outcome_status_message(
            &crate::supervisor::escalation::InvocationOutcome {
                key: "question|feat-a|q".to_string(),
                result: crate::supervisor::escalation::InvocationResult::Exited(Some(0)),
                duration: std::time::Duration::from_secs(42),
            },
        );
        assert!(!message_is_progress(&state.read(), &outcome));
        publish_message(&state, &outcome);
        assert_eq!(state.wave_status().last_progress_unix_secs, 1_000);
    }

    /// `broker-runtime` scenario "Recovering from an alert phase is
    /// progress": the exclusion is on the INCOMING phase, so leaving a
    /// stall-alert phase still counts.
    #[test]
    fn recovering_from_a_stuck_phase_is_progress() {
        let state = fresh_state();
        publish_message(
            &state,
            &make_status_with_phase("feat-a", "working", Some("stuck-on-prompt")),
        );

        assert!(
            message_is_progress(&state.read(), &make_status("feat-a", "working")),
            "an agent coming back to life is real progress"
        );
    }

    /// Publishing a progress message stamps the wave clock; publishing a
    /// non-progress message leaves it where it was.
    #[test]
    fn publishing_stamps_the_wave_clock_only_for_progress() {
        let state = fresh_state();
        publish_message(&state, &make_status("feat-a", "working"));

        state.set_last_progress_unix_secs(1_000);
        publish_message(&state, &make_status("feat-a", "working"));
        assert_eq!(
            state.wave_status().last_progress_unix_secs,
            1_000,
            "a repeated heartbeat must not advance the wave clock"
        );

        publish_message(&state, &make_artifact("feat-a", "committed", &[]));
        assert!(
            state.wave_status().last_progress_unix_secs > 1_000,
            "an artifact must advance the wave clock"
        );
    }

    // === Task 3: Message log accumulation ===

    #[test]
    fn message_log_accumulates_three_entries() {
        let state = fresh_state();
        publish_message(&state, &make_status("a", "working"));
        publish_message(&state, &make_artifact("b", "done", &[]));
        publish_message(&state, &make_blocked("c", "reason", "a"));

        let inner = state.read();
        assert_eq!(inner.message_log.len(), 3);
        assert_eq!(inner.message_log[0].0, 1);
        assert_eq!(inner.message_log[1].0, 2);
        assert_eq!(inner.message_log[2].0, 3);
    }

    #[test]
    fn message_log_includes_all_types() {
        let state = fresh_state();
        publish_message(&state, &make_status("a", "working"));
        publish_message(&state, &make_artifact("a", "done", &[]));
        publish_message(&state, &make_blocked("b", "reason", "a"));

        let inner = state.read();
        assert_eq!(inner.message_log.len(), 3);
    }

    // === Task 4: Inbox storage with sequence numbers ===

    #[test]
    fn inbox_stores_correct_sequence_number() {
        let state = fresh_state();
        publish_message(&state, &make_status("a", "working")); // seq 1
        publish_message(&state, &make_status("b", "working")); // seq 2
        publish_message(&state, &make_artifact("a", "done", &[])); // seq 3

        let inner = state.read();
        let b_inbox = &inner.queues["b"];
        assert_eq!(b_inbox.len(), 1);
        assert_eq!(b_inbox[0].0, 3);
    }

    // === Task 5: publish_message routing ===

    #[test]
    fn first_publish_creates_record_and_inbox() {
        let state = fresh_state();
        publish_message(&state, &make_status("feat-errors", "working"));

        let inner = state.read();
        assert!(inner.agents.contains_key("feat-errors"));
        assert_eq!(inner.agents["feat-errors"].status, "working");
        assert!(inner.queues.contains_key("feat-errors"));
    }

    #[test]
    fn status_not_routed_to_any_inbox() {
        let state = fresh_state();
        publish_message(&state, &make_status("feat-errors", "working"));
        publish_message(&state, &make_status("feat-detect", "working"));
        publish_message(&state, &make_status("feat-errors", "idle"));

        let (detect_msgs, _) = poll_messages(&state, "feat-detect", 0);
        let (errors_msgs, _) = poll_messages(&state, "feat-errors", 0);
        assert!(detect_msgs.is_empty());
        assert!(errors_msgs.is_empty());
    }

    // Broadcast routing (artifact / verified / intent): a broadcast reaches
    // every *other* registered peer, skips its sender, and never mints an inbox
    // for an unregistered agent. One row per (kind, scenario); each row asserts
    // the same `poll_messages` recipient outcome its former standalone test
    // asserted. `Verified` carries its sender in `payload.verified_by`,
    // `Artifact`/`Intent` in the top-level agent_id — the builder hides that so
    // the driver treats every kind by "who is the sender".
    #[test]
    fn broadcast_routing_reaches_peers_skips_sender_and_unregistered() {
        enum Scenario {
            ReachesAllPeers,
            SkipsSender,
            SkipsUnregistered,
        }
        use Scenario::{ReachesAllPeers, SkipsSender, SkipsUnregistered};

        type Build = fn(&str) -> BrokerMessage;
        let artifact: Build = |sender| make_artifact(sender, "done", &[]);
        let verified: Build = |sender| make_verified("feat-target", sender, None);
        let intent: Build = |sender| make_intent(sender, &["src/a.rs"], "wire it", 600);

        // (kind, scenario, message-builder). Preserves every original
        // (kind, scenario) pair; `verified` has no unregistered-agent case in
        // the original suite, so it has no such row.
        let cases: &[(&str, Scenario, Build)] = &[
            ("artifact", ReachesAllPeers, artifact),
            ("artifact", SkipsSender, artifact),
            ("artifact", SkipsUnregistered, artifact),
            ("verified", ReachesAllPeers, verified),
            ("verified", SkipsSender, verified),
            ("intent", ReachesAllPeers, intent),
            ("intent", SkipsSender, intent),
            ("intent", SkipsUnregistered, intent),
        ];

        let sender = "feat-sender";
        for (kind, scenario, build) in cases {
            match scenario {
                ReachesAllPeers => {
                    let state = fresh_state();
                    for a in [sender, "feat-p1", "feat-p2"] {
                        publish_message(&state, &make_status(a, "working"));
                    }
                    publish_message(&state, &build(sender));
                    for peer in ["feat-p1", "feat-p2"] {
                        let (msgs, _) = poll_messages(&state, peer, 0);
                        assert_eq!(
                            msgs.len(),
                            1,
                            "{kind}/reaches-all-peers: {peer} receives the broadcast"
                        );
                    }
                }
                SkipsSender => {
                    let state = fresh_state();
                    for a in [sender, "feat-p1"] {
                        publish_message(&state, &make_status(a, "working"));
                    }
                    publish_message(&state, &build(sender));
                    let (own, _) = poll_messages(&state, sender, 0);
                    assert!(
                        own.is_empty(),
                        "{kind}/skips-sender: the sender's own inbox stays empty"
                    );
                }
                SkipsUnregistered => {
                    let state = fresh_state();
                    publish_message(&state, &make_status(sender, "working"));
                    publish_message(&state, &build(sender));
                    let inner = state.read();
                    assert!(
                        !inner.queues.contains_key("feat-unregistered"),
                        "{kind}/skips-unregistered: no inbox is minted for an unregistered agent"
                    );
                }
            }
        }
    }

    // Targeted routing (blocked / feedback / answer): the message lands only in
    // its target's inbox, never in a bystander's, and is silently dropped when
    // the target is unregistered (only `blocked` has the unregistered case in
    // the original suite). `Blocked` routes to `payload.from`; `Feedback` /
    // `Answer` to the envelope agent_id — the builder hides that so the driver
    // treats every kind by "who is the target". One row per (kind, scenario);
    // each asserts the same `poll_messages` outcome its former standalone test
    // asserted.
    #[test]
    fn targeted_routing_delivers_to_target_only() {
        enum Scenario {
            DeliveredToTarget,
            NotToOthers,
            UnregisteredDropped,
        }
        use Scenario::{DeliveredToTarget, NotToOthers, UnregisteredDropped};

        type Build = fn(&str) -> BrokerMessage;
        let blocked: Build = |target| make_blocked("feat-src", "error types", target);
        let feedback: Build = |target| make_feedback(target, "orchestrator", &["test failed"]);
        let answer: Build = |target| make_answer(target, "orchestrator", "use rs256");

        let cases: &[(&str, Scenario, Build)] = &[
            ("blocked", DeliveredToTarget, blocked),
            ("blocked", NotToOthers, blocked),
            ("blocked", UnregisteredDropped, blocked),
            ("feedback", DeliveredToTarget, feedback),
            ("feedback", NotToOthers, feedback),
            ("answer", DeliveredToTarget, answer),
            ("answer", NotToOthers, answer),
        ];

        let target = "feat-target";
        for (kind, scenario, build) in cases {
            match scenario {
                DeliveredToTarget => {
                    let state = fresh_state();
                    publish_message(&state, &make_status(target, "working"));
                    publish_message(&state, &make_status("orchestrator", "working"));
                    publish_message(&state, &build(target));
                    let (msgs, _) = poll_messages(&state, target, 0);
                    assert_eq!(
                        msgs.len(),
                        1,
                        "{kind}/delivered-to-target: target receives exactly one"
                    );
                    assert_eq!(
                        msgs[0].status_label(),
                        *kind,
                        "{kind}/delivered-to-target: the delivered message is of the right kind"
                    );
                }
                NotToOthers => {
                    let state = fresh_state();
                    for a in [target, "feat-other", "orchestrator"] {
                        publish_message(&state, &make_status(a, "working"));
                    }
                    publish_message(&state, &build(target));
                    let (other, _) = poll_messages(&state, "feat-other", 0);
                    assert!(
                        other.is_empty(),
                        "{kind}/not-to-others: a bystander receives nothing"
                    );
                }
                UnregisteredDropped => {
                    let state = fresh_state();
                    // target is NOT registered
                    publish_message(&state, &build(target));
                    let inner = state.read();
                    assert!(
                        !inner.queues.contains_key(target),
                        "{kind}/unregistered-dropped: an unregistered target gets no inbox"
                    );
                }
            }
        }
    }

    // === Supervisor messages: verified and feedback ===

    #[test]
    fn verified_does_not_mutate_verifier_record() {
        // W15-16: a `Verified` carries the verifier in `payload.verified_by`,
        // not in a top-level agent_id. Harvesting that identity into the
        // roster wrongly flips the verifier's own row to "verified". The
        // roster is now status-publisher-only, so the verifier's record keeps
        // its real status.
        let state = fresh_state();
        publish_message(&state, &make_status("orchestrator", "working"));

        publish_message(&state, &make_verified("feat-errors", "orchestrator", None));

        let inner = state.read();
        let record = inner
            .agents
            .get("orchestrator")
            .expect("supervisor record exists");
        assert_eq!(
            record.status, "working",
            "a Verified message must not mutate the verifier's roster row",
        );
    }

    #[test]
    fn feedback_does_not_mutate_sender_record() {
        // W15-16: a `Feedback` carries its sender in `payload.from`, not a
        // top-level agent_id. The roster is status-publisher-only, so a
        // supervisor-originated feedback must not flip the supervisor's row to
        // "feedback".
        let state = fresh_state();
        publish_message(&state, &make_status("orchestrator", "working"));

        publish_message(
            &state,
            &make_feedback("feat-errors", "orchestrator", &["test failed"]),
        );

        let inner = state.read();
        let record = inner
            .agents
            .get("orchestrator")
            .expect("supervisor record exists");
        assert_eq!(
            record.status, "working",
            "a Feedback message must not mutate the sender's roster row",
        );
    }

    #[test]
    fn feedback_from_non_agent_creates_no_phantom_row() {
        // W15-16: the headline phantom — a `from:"human"` feedback minted a
        // "human" agent that never heartbeats. The roster must contain only
        // the real status publishers.
        let state = fresh_state();
        publish_message(&state, &make_status("feat-errors", "working"));
        publish_message(&state, &make_status("orchestrator", "working"));

        publish_message(
            &state,
            &make_feedback("feat-errors", "human", &["fix the flaky test"]),
        );

        let inner = state.read();
        assert!(
            !inner.agents.contains_key("human"),
            "a feedback's `from` identity must never mint a roster row",
        );
        assert_eq!(
            inner.agents.len(),
            2,
            "roster holds exactly the two status publishers",
        );
        // ...and the feedback is still delivered to its target.
        drop(inner);
        let (msgs, _) = poll_messages(&state, "feat-errors", 0);
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].status_label(), "feedback");
    }

    #[test]
    fn fresh_broker_state_builds_roster_only_from_status_publishers() {
        // W15-16: the roster is in-memory; a restart (a brand-new
        // `BrokerState`, as every `git paw start` produces) carries no
        // pre-existing phantom. After re-registration the roster holds only
        // the fresh status publishers.
        let state = fresh_state();
        {
            let inner = state.read();
            assert!(inner.agents.is_empty(), "a fresh broker has no roster rows");
        }
        publish_message(&state, &make_status("feat-a", "working"));
        publish_message(&state, &make_status("orchestrator", "working"));
        // Identity-bearing traffic that would have minted phantoms.
        publish_message(&state, &make_feedback("feat-a", "human", &["nudge"]));

        let inner = state.read();
        let mut ids: Vec<&str> = inner.agents.keys().map(String::as_str).collect();
        ids.sort_unstable();
        assert_eq!(ids, ["feat-a", "orchestrator"]);
    }

    #[test]
    fn question_and_verified_identities_create_no_phantom_rows() {
        // W15-16 scenario 2: identities embedded in question/verified
        // messages never appear as roster rows unless they independently
        // publish agent.status.
        let state = fresh_state();
        publish_message(&state, &make_status("orchestrator", "working"));

        // A question/verified naming identities that never published status.
        publish_message(&state, &make_verified("feat-x", "reviewer-bot", None));
        publish_message(&state, &make_question("feat-x", "proceed?"));

        let inner = state.read();
        assert!(!inner.agents.contains_key("reviewer-bot"));
        assert!(!inner.agents.contains_key("feat-x"));
        assert_eq!(
            inner.agents.len(),
            1,
            "only the status-publishing supervisor is a roster row",
        );
    }

    // === Answer routing (agent-answer-variant) ===

    #[test]
    fn answer_publish_does_not_distort_roster() {
        // Spec scenario: the publish is attributed to the `from` sender, so
        // it neither mints a roster row for the target nor mutates the
        // sender's row.
        let state = fresh_state();
        publish_message(&state, &make_status("orchestrator", "working"));

        publish_message(&state, &make_answer("feat-x", "orchestrator", "use rs256"));

        let inner = state.read();
        assert!(
            !inner.agents.contains_key("feat-x"),
            "an answer's target must never mint a roster row",
        );
        let record = inner
            .agents
            .get("orchestrator")
            .expect("supervisor record exists");
        assert_eq!(
            record.status, "working",
            "an Answer message must not mutate the sender's roster row",
        );
        assert_eq!(
            inner.agents.len(),
            1,
            "only the status-publishing supervisor is a roster row",
        );
    }

    // === Question routing ===

    #[test]
    fn question_routed_to_supervisor_inbox() {
        let state = fresh_state();
        publish_message(
            &state,
            &make_question("feat-config", "Should I skip tests?"),
        );

        let (msgs, _) = poll_messages(&state, "orchestrator", 0);
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].agent_id(), "feat-config");
        assert_eq!(msgs[0].status_label(), "question");
    }

    #[test]
    fn question_creates_supervisor_inbox_if_absent() {
        let state = fresh_state();
        {
            let inner = state.read();
            assert!(!inner.queues.contains_key("orchestrator"));
        }

        publish_message(&state, &make_question("feat-config", "anything?"));

        let inner = state.read();
        assert!(inner.queues.contains_key("orchestrator"));
    }

    #[test]
    fn question_not_in_sender_inbox() {
        let state = fresh_state();
        publish_message(&state, &make_status("feat-config", "working"));
        publish_message(&state, &make_question("feat-config", "anything?"));

        let (msgs, _) = poll_messages(&state, "feat-config", 0);
        assert!(msgs.is_empty());
    }

    #[test]
    fn question_not_delivered_to_other_agents() {
        let state = fresh_state();
        publish_message(&state, &make_status("feat-config", "working"));
        publish_message(&state, &make_status("feat-detect", "working"));
        publish_message(&state, &make_question("feat-config", "anything?"));

        let (msgs, _) = poll_messages(&state, "feat-detect", 0);
        assert!(msgs.is_empty());
    }

    #[test]
    fn question_appears_in_message_log() {
        let state = fresh_state();
        publish_message(&state, &make_question("feat-config", "anything?"));

        let inner = state.read();
        assert_eq!(inner.message_log.len(), 1);
        assert_eq!(inner.message_log[0].2.status_label(), "question");
    }

    // === Intent broadcast (forward-coordination) ===

    #[test]
    fn intent_updates_sender_record_status_to_intent() {
        let state = fresh_state();
        publish_message(
            &state,
            &make_intent("feat-auth", &["src/a.rs"], "wire AuthClient", 600),
        );
        let inner = state.read();
        let record = inner.agents.get("feat-auth").expect("record exists");
        assert_eq!(record.status, "intent");
    }

    // === Question coverage (v040-hardening) ===

    #[test]
    fn question_does_not_create_sender_roster_row() {
        // W15-16: agent.question does not mint a roster row. A lone question
        // from an agent that never published status leaves the roster empty
        // (the question is still routed to the supervisor inbox).
        let state = fresh_state();
        publish_message(&state, &make_question("feat-x", "Should I rebase?"));

        let inner = state.read();
        assert!(
            !inner.agents.contains_key("feat-x"),
            "a question must not create a roster row for its sender",
        );
    }

    #[test]
    fn question_leaves_existing_sender_row_unchanged() {
        // When the asker is already a roster row (it published status), a
        // subsequent question does not overwrite that row's status with
        // "question".
        let state = fresh_state();
        publish_message(&state, &make_status("feat-x", "working"));
        publish_message(&state, &make_question("feat-x", "Should I rebase?"));

        let inner = state.read();
        let record = inner
            .agents
            .get("feat-x")
            .expect("sender record exists from its status publish");
        assert_eq!(
            record.status, "working",
            "a question must not flip an existing row to status \"question\"",
        );
    }

    #[test]
    fn question_vs_blocked_inbox_creation_differs() {
        // The spec calls out that `Question` creates the supervisor inbox if
        // it is missing, whereas `Blocked` silently drops when its target
        // inbox is missing. This test pins both behaviours in one place so
        // any regression on either side is loud.
        let state = fresh_state();

        // Blocked with a non-existent target: nothing should be enqueued, and
        // no inbox should be created for the missing target.
        publish_message(
            &state,
            &make_blocked("feat-x", "needs types", "feat-missing"),
        );
        {
            let inner = state.read();
            assert!(
                !inner.queues.contains_key("feat-missing"),
                "Blocked must not create the target inbox when it is missing"
            );
        }

        // Question without any pre-existing supervisor inbox: the inbox must
        // be created and the message must be enqueued there.
        publish_message(&state, &make_question("feat-x", "anything?"));
        let inner = state.read();
        assert!(
            inner.queues.contains_key("orchestrator"),
            "Question must create the supervisor inbox when it is missing"
        );
        let (msgs, _) = poll_messages(&state, "orchestrator", 0);
        assert_eq!(msgs.len(), 1);
        assert_eq!(msgs[0].status_label(), "question");
    }

    // === Task 6: poll_messages ===

    #[test]
    fn poll_since_zero_returns_all() {
        let state = fresh_state();
        publish_message(&state, &make_status("a", "working")); // seq 1
        publish_message(&state, &make_status("b", "working")); // seq 2
        publish_message(&state, &make_artifact("b", "done", &[])); // seq 3
        publish_message(&state, &make_artifact("b", "done", &[])); // seq 4
        publish_message(&state, &make_artifact("b", "done", &[])); // seq 5

        let (msgs, last_seq) = poll_messages(&state, "a", 0);
        assert_eq!(msgs.len(), 3);
        assert_eq!(last_seq, 5);
    }

    #[test]
    fn poll_since_filters_older_messages() {
        let state = fresh_state();
        publish_message(&state, &make_status("a", "working")); // seq 1
        publish_message(&state, &make_status("b", "working")); // seq 2
        for _ in 0..5 {
            publish_message(&state, &make_artifact("b", "done", &[]));
        } // seqs 3..7, all go to a's inbox

        let (msgs, last_seq) = poll_messages(&state, "a", 5);
        assert_eq!(msgs.len(), 2); // seqs 6, 7
        assert_eq!(last_seq, 7);
    }

    #[test]
    fn poll_since_latest_holds_cursor_at_since() {
        // Monotonic cursor: an empty poll (since == latest) returns `since`,
        // not 0, so a client advancing with `cursor = last_seq` never regresses
        // and re-reads its inbox (the v0.11.0 dogfood re-serve-question bug).
        let state = fresh_state();
        publish_message(&state, &make_status("a", "working"));
        publish_message(&state, &make_status("b", "working"));
        publish_message(&state, &make_artifact("b", "done", &[]));

        let (_, first_seq) = poll_messages(&state, "a", 0);
        assert!(first_seq > 0);

        let (msgs, last_seq) = poll_messages(&state, "a", first_seq);
        assert!(msgs.is_empty());
        assert_eq!(
            last_seq, first_seq,
            "empty poll must hold the cursor at `since`, not regress to 0"
        );
    }

    #[test]
    fn question_does_not_wedge_later_messages_in_mixed_inbox() {
        // A Question in the supervisor inbox must not wedge the cursor: after the
        // client drains it and advances, a later Artifact is still delivered, and
        // the Question is never re-served past the advanced cursor. (v0.11.0
        // dogfood: sweep.sh re-served one question ~30x and hid later artifacts.)
        let state = fresh_state();

        // Question routes to the supervisor inbox (and creates it).
        publish_message(&state, &make_question("feat-x", "Which error type?"));

        // Client poll #1: gets the question, advances its cursor.
        let (msgs1, cursor1) = poll_messages(&state, "orchestrator", 0);
        assert!(
            msgs1
                .iter()
                .any(|m| matches!(m, BrokerMessage::Question { .. })),
            "first poll should surface the question"
        );

        // A later Artifact broadcast reaches the now-existing supervisor inbox.
        publish_message(&state, &make_artifact("feat-x", "done", &[]));

        // Client poll #2 with the advanced cursor: surfaces the later artifact,
        // never the already-seen question.
        let (msgs2, cursor2) = poll_messages(&state, "orchestrator", cursor1);
        assert!(
            msgs2
                .iter()
                .any(|m| matches!(m, BrokerMessage::Artifact { .. })),
            "second poll must surface the later artifact"
        );
        assert!(
            !msgs2
                .iter()
                .any(|m| matches!(m, BrokerMessage::Question { .. })),
            "the already-drained question must not re-appear"
        );
        assert!(cursor2 > cursor1);

        // Fully drained: the cursor holds and nothing is re-served.
        let (msgs3, cursor3) = poll_messages(&state, "orchestrator", cursor2);
        assert!(msgs3.is_empty());
        assert_eq!(cursor3, cursor2, "drained inbox holds cursor; no re-serve");
    }

    fn supervisor_question_count(state: &Arc<BrokerState>) -> usize {
        let (msgs, _) = poll_messages(state, "orchestrator", 0);
        msgs.iter()
            .filter(|m| matches!(m, BrokerMessage::Question { .. }))
            .count()
    }

    #[test]
    fn identical_republished_question_enqueues_once() {
        // A blocked agent that re-publishes the same question every poll must
        // not flood the supervisor inbox (v0.11.0 dogfood, 7x).
        let state = fresh_state();
        publish_message(&state, &make_question("feat-x", "Which error type?"));
        publish_message(&state, &make_question("feat-x", "Which error type?"));
        assert_eq!(
            supervisor_question_count(&state),
            1,
            "identical re-published question must enqueue only once"
        );
    }

    #[test]
    fn distinct_questions_from_same_agent_both_enqueue() {
        let state = fresh_state();
        publish_message(&state, &make_question("feat-x", "Which error type?"));
        publish_message(&state, &make_question("feat-x", "Which module?"));
        assert_eq!(supervisor_question_count(&state), 2);
    }

    #[test]
    fn same_question_text_from_different_agents_both_enqueue() {
        let state = fresh_state();
        publish_message(&state, &make_question("feat-x", "Which error type?"));
        publish_message(&state, &make_question("feat-y", "Which error type?"));
        assert_eq!(supervisor_question_count(&state), 2);
    }

    #[test]
    fn poll_is_nondestructive() {
        let state = fresh_state();
        publish_message(&state, &make_status("a", "working"));
        publish_message(&state, &make_status("b", "working"));
        publish_message(&state, &make_artifact("b", "done", &[]));

        let (msgs1, seq1) = poll_messages(&state, "a", 0);
        let (msgs2, seq2) = poll_messages(&state, "a", 0);
        assert_eq!(msgs1.len(), msgs2.len());
        assert_eq!(seq1, seq2);
    }

    #[test]
    fn poll_unknown_agent_returns_empty() {
        let state = fresh_state();
        let (msgs, last_seq) = poll_messages(&state, "feat-unknown", 0);
        assert!(msgs.is_empty());
        assert_eq!(last_seq, 0);
    }

    // === Task 7: agent_status_snapshot ===

    #[test]
    fn snapshot_contains_all_registered_agents() {
        let state = fresh_state();
        publish_message(&state, &make_status("a", "working"));
        publish_message(&state, &make_status("b", "idle"));
        publish_message(&state, &make_status("c", "done"));

        let snap = agent_status_snapshot(&state);
        assert_eq!(snap.len(), 3);
    }

    #[test]
    fn snapshot_reflects_latest_status() {
        let state = fresh_state();
        publish_message(&state, &make_status("feat-errors", "working"));
        publish_message(&state, &make_artifact("feat-errors", "done", &[]));

        let snap = agent_status_snapshot(&state);
        let entry = snap.iter().find(|e| e.agent_id == "feat-errors").unwrap();
        assert_eq!(entry.status, "done");
    }

    #[test]
    fn snapshot_empty_on_fresh_state() {
        let state = fresh_state();
        let snap = agent_status_snapshot(&state);
        assert!(snap.is_empty());
    }

    // === supervisor-as-pane-followups: cli + phase plumbing ===

    #[test]
    fn snapshot_carries_phase_from_most_recent_status_message() {
        let state = fresh_state();
        let msg = BrokerMessage::Status {
            agent_id: "orchestrator".to_string(),
            payload: StatusPayload {
                status: "working".to_string(),
                modified_files: vec![],
                message: None,
                cli: Some("claude".to_string()),
                phase: Some("merging".to_string()),
                detail: None,
                activity: None,
            },
        };
        publish_message(&state, &msg);

        let snap = agent_status_snapshot(&state);
        let entry = snap.iter().find(|e| e.agent_id == "orchestrator").unwrap();
        assert_eq!(entry.phase.as_deref(), Some("merging"));
        assert_eq!(entry.cli, "claude");
    }

    #[test]
    fn snapshot_phase_is_none_when_last_message_is_not_status() {
        let state = fresh_state();
        publish_message(&state, &make_status("orchestrator", "working"));
        publish_message(
            &state,
            &make_feedback("feat-x", "orchestrator", &["bad test"]),
        );

        let snap = agent_status_snapshot(&state);
        let entry = snap.iter().find(|e| e.agent_id == "orchestrator").unwrap();
        assert_eq!(
            entry.phase, None,
            "Feedback as last_message must not carry over a phase"
        );
    }

    #[test]
    fn supervisor_cli_lands_in_agent_clis_via_status_payload() {
        let state = fresh_state();
        let msg = BrokerMessage::Status {
            agent_id: "orchestrator".to_string(),
            payload: StatusPayload {
                status: "working".to_string(),
                modified_files: vec![],
                message: None,
                cli: Some("claude".to_string()),
                phase: Some("baseline".to_string()),
                detail: None,
                activity: None,
            },
        };
        publish_message(&state, &msg);

        let inner = state.read();
        assert_eq!(
            inner.agent_clis.get("orchestrator").map(String::as_str),
            Some("claude"),
            "supervisor's cli must be upserted into agent_clis from the status payload",
        );
    }

    #[test]
    fn coding_agent_status_cli_appears_in_snapshot() {
        // W15-15: a coding agent's boot `agent.status` carries its CLI, and
        // the broker surfaces it in the `/status` snapshot row — not just for
        // the supervisor.
        let state = fresh_state();
        let msg = BrokerMessage::Status {
            agent_id: "feat-roster".to_string(),
            payload: StatusPayload {
                status: "working".to_string(),
                modified_files: vec![],
                message: None,
                cli: Some("claude-oss".to_string()),
                phase: None,
                detail: None,
                activity: None,
            },
        };
        publish_message(&state, &msg);

        let snap = agent_status_snapshot(&state);
        let entry = snap.iter().find(|e| e.agent_id == "feat-roster").unwrap();
        assert_eq!(
            entry.cli, "claude-oss",
            "a coding agent's cli must populate its snapshot row",
        );
    }

    #[test]
    fn seeded_cli_appears_only_after_the_pane_publishes() {
        // A roster row appears only once the pane publishes (W15-16
        // publisher-only rule) — a seeded-but-unpublished pane shows NO
        // phantom row. When it does publish, its row carries the
        // authoritatively-seeded CLI (not a self-reported value).
        let state = Arc::new(BrokerState::new(None).with_seeded_cli("orchestrator", "claude-oss"));

        // Seeded but not yet published → no row.
        let snap = agent_status_snapshot(&state);
        assert!(
            snap.iter().all(|e| e.agent_id != "orchestrator"),
            "a seeded-but-unpublished pane must not show a phantom row",
        );

        // After publishing (no cli in the payload), the row appears with the
        // seeded cli.
        publish_message(&state, &make_status("orchestrator", "working"));
        let snap = agent_status_snapshot(&state);
        let entry = snap
            .iter()
            .find(|e| e.agent_id == "orchestrator")
            .expect("supervisor row appears once it publishes");
        assert_eq!(
            entry.cli, "claude-oss",
            "the published row carries the authoritatively-seeded cli",
        );
    }

    #[test]
    fn seeded_cli_wins_over_a_wrong_self_report() {
        // The launcher-authoritative seed (config/watch-target) must not be
        // clobbered by an agent's self-reported guess. The supervisor reported
        // `claude` while actually running `claude-oss`; the seeded value wins.
        let state = Arc::new(BrokerState::new(None).with_seeded_cli("orchestrator", "claude-oss"));
        let msg = BrokerMessage::Status {
            agent_id: "orchestrator".to_string(),
            payload: StatusPayload {
                status: "working".to_string(),
                modified_files: vec![],
                message: None,
                cli: Some("claude".to_string()),
                phase: None,
                detail: None,
                activity: None,
            },
        };
        publish_message(&state, &msg);

        let snap = agent_status_snapshot(&state);
        let entry = snap.iter().find(|e| e.agent_id == "orchestrator").unwrap();
        assert_eq!(
            entry.cli, "claude-oss",
            "the authoritative seed must win over a wrong self-reported cli",
        );
    }

    #[test]
    fn with_seeded_cli_ignores_blank_value() {
        // A missing config value must never clobber the map or mint a blank
        // row.
        let state = Arc::new(BrokerState::new(None).with_seeded_cli("orchestrator", ""));
        let snap = agent_status_snapshot(&state);
        assert!(
            snap.iter().all(|e| e.agent_id != "orchestrator"),
            "a blank seed must not create a supervisor row",
        );
    }

    #[test]
    fn snapshot_resolves_cli_from_seeded_map_when_status_omits_it() {
        // W15-15 fallback: when an agent's status payload has no `cli`, the
        // broker still shows the CLI seeded from the per-repo session JSON
        // (modelled here by the `agent_clis` map the watch-target seeding
        // fills at broker start).
        let state = fresh_state();
        {
            let mut inner = state.write();
            inner
                .agent_clis
                .insert("feat-seeded".to_string(), "claude-oss".to_string());
        }
        // A cli-less status (e.g. the filesystem watcher's auto-publish).
        publish_message(&state, &make_status("feat-seeded", "working"));

        let snap = agent_status_snapshot(&state);
        let entry = snap.iter().find(|e| e.agent_id == "feat-seeded").unwrap();
        assert_eq!(
            entry.cli, "claude-oss",
            "snapshot must fall back to the seeded cli when status omits it",
        );
    }

    // === Task 8: Log flush thread ===

    #[test]
    fn flush_writes_messages_to_disk() {
        let tmp = tempfile::tempdir().unwrap();
        let log_path = tmp.path().join("broker.log");
        let state = Arc::new(BrokerState::new(Some(log_path.clone())));

        publish_message(&state, &make_status("a", "working"));
        publish_message(&state, &make_status("b", "working"));
        publish_message(&state, &make_artifact("a", "done", &[]));

        let mut cursors = FlushCursors::default();
        flush_entries(&state, &mut cursors);

        let content = std::fs::read_to_string(&log_path).unwrap();
        let lines: Vec<&str> = content.lines().collect();
        assert_eq!(lines.len(), 3);
        assert!(lines[0].starts_with("[1]"));
        assert!(lines[2].starts_with("[3]"));
        assert_eq!(cursors.log, 3);
    }

    #[test]
    fn flush_only_writes_new_entries() {
        let tmp = tempfile::tempdir().unwrap();
        let log_path = tmp.path().join("broker.log");
        let state = Arc::new(BrokerState::new(Some(log_path.clone())));

        publish_message(&state, &make_status("a", "working"));
        publish_message(&state, &make_status("b", "working"));
        publish_message(&state, &make_artifact("a", "done", &[]));

        let mut cursors = FlushCursors::default();
        flush_entries(&state, &mut cursors);
        assert_eq!(cursors.log, 3);

        publish_message(&state, &make_artifact("b", "done", &[]));
        publish_message(&state, &make_artifact("a", "done", &[]));

        flush_entries(&state, &mut cursors);
        assert_eq!(cursors.log, 5);

        let content = std::fs::read_to_string(&log_path).unwrap();
        assert_eq!(content.lines().count(), 5);
    }

    #[test]
    fn final_flush_on_handle_drop() {
        let tmp = tempfile::tempdir().unwrap();
        let log_path = tmp.path().join("broker.log");
        let config = BrokerConfig {
            enabled: true,
            #[allow(clippy::cast_possible_truncation)]
            port: Some(19_300 + (std::process::id() as u16 % 100)),
            bind: "127.0.0.1".to_string(),
            ..Default::default()
        };
        let handle = start_broker(
            &config,
            BrokerState::new(Some(log_path.clone())),
            Vec::new(),
        );
        if let Ok(handle) = handle {
            publish_message(&handle.state, &make_status("a", "working"));
            publish_message(&handle.state, &make_artifact("a", "done", &[]));
            drop(handle);
            let content = std::fs::read_to_string(&log_path).unwrap();
            assert_eq!(content.lines().count(), 2);
        }
    }

    #[test]
    fn no_flush_thread_when_no_log_path() {
        let config = BrokerConfig {
            enabled: true,
            #[allow(clippy::cast_possible_truncation)]
            port: Some(19_400 + (std::process::id() as u16 % 100)),
            bind: "127.0.0.1".to_string(),
            ..Default::default()
        };
        if let Ok(handle) = start_broker(&config, BrokerState::new(None), Vec::new()) {
            assert!(handle.flush_thread.is_none());
            publish_message(&handle.state, &make_status("a", "working"));
            let inner = handle.state.read();
            assert!(inner.agents.contains_key("a"));
        }
    }

    #[test]
    fn disk_failure_does_not_affect_state() {
        let bad_path = std::path::PathBuf::from("/nonexistent/path/broker.log");
        let state = Arc::new(BrokerState::new(Some(bad_path.clone())));

        publish_message(&state, &make_status("a", "working"));
        publish_message(&state, &make_artifact("a", "done", &[]));

        let mut cursors = FlushCursors::default();
        flush_entries(&state, &mut cursors);

        // In-memory state is unaffected
        let inner = state.read();
        assert_eq!(inner.message_log.len(), 2);
        assert!(inner.agents.contains_key("a"));
    }

    // === Event record (session record `events.jsonl`) ===

    fn event_lines(path: &std::path::Path) -> Vec<crate::broker::wire::LogEntry> {
        std::fs::read_to_string(path)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).expect("each line is a log entry"))
            .collect()
    }

    #[test]
    fn published_messages_are_recorded_in_order() {
        let tmp = tempfile::tempdir().unwrap();
        let (log_path, events) = (
            tmp.path().join("broker.log"),
            tmp.path().join("events.jsonl"),
        );
        let published = [
            make_status("a", "working"),
            make_artifact("b", "done", &["src/x.rs"]),
            make_status("a", "idle"),
        ];

        // The same messages flushed without an event record, for comparison.
        let plain_log = tmp.path().join("plain.log");
        let plain = Arc::new(BrokerState::new(Some(plain_log.clone())));
        let recorded_events = events.clone();
        let state = Arc::new(
            BrokerState::new(Some(log_path.clone()))
                .with_event_record(move || Some(recorded_events.clone())),
        );
        for message in &published {
            publish_message(&state, message);
            publish_message(&plain, message);
        }
        flush_entries(&state, &mut FlushCursors::default());
        flush_entries(&plain, &mut FlushCursors::default());

        let lines = event_lines(&events);
        let seqs: Vec<u64> = lines.iter().map(|e| e.seq).collect();
        assert_eq!(seqs, [1, 2, 3]);
        let messages: Vec<_> = lines.into_iter().map(|e| e.message).collect();
        assert_eq!(messages, published);
        // `broker.log` is exactly what it is without an event record, apart
        // from the publish timestamps.
        let strip_ts = |p: &std::path::Path| -> Vec<String> {
            std::fs::read_to_string(p)
                .unwrap()
                .lines()
                .map(|l| {
                    let mut parts = l.splitn(3, ' ');
                    let seq = parts.next().unwrap_or_default();
                    let _ts = parts.next();
                    format!("{seq} {}", parts.next().unwrap_or_default())
                })
                .collect()
        };
        assert_eq!(strip_ts(&log_path), strip_ts(&plain_log));
        let mode = std::os::unix::fs::PermissionsExt::mode(
            &std::fs::metadata(&events).unwrap().permissions(),
        );
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn entries_wait_until_the_event_record_resolves() {
        let tmp = tempfile::tempdir().unwrap();
        let events = tmp.path().join("events.jsonl");
        let ready = Arc::new(AtomicBool::new(false));
        let (flag, path) = (Arc::clone(&ready), events.clone());
        let state = Arc::new(
            BrokerState::new(Some(tmp.path().join("broker.log")))
                .with_event_record(move || flag.load(Ordering::Acquire).then(|| path.clone())),
        );
        let mut cursors = FlushCursors::default();

        publish_message(&state, &make_status("a", "working"));
        flush_entries(&state, &mut cursors);
        assert!(!events.exists());

        ready.store(true, Ordering::Release);
        publish_message(&state, &make_status("a", "idle"));
        flush_entries(&state, &mut cursors);
        flush_entries(&state, &mut cursors);
        let seqs: Vec<u64> = event_lines(&events).iter().map(|e| e.seq).collect();
        assert_eq!(seqs, [1, 2]);
    }

    #[test]
    fn a_broker_host_restart_appends() {
        let tmp = tempfile::tempdir().unwrap();
        let events = tmp.path().join("events.jsonl");
        let host = |events: &std::path::Path| {
            let path = events.to_path_buf();
            Arc::new(BrokerState::new(None).with_event_record(move || Some(path.clone())))
        };

        let first = host(&events);
        publish_message(&first, &make_status("a", "working"));
        publish_message(&first, &make_status("b", "working"));
        flush_entries(&first, &mut FlushCursors::default());

        // The restarted host numbers its messages from 1 again.
        let second = host(&events);
        publish_message(&second, &make_status("c", "working"));
        flush_entries(&second, &mut FlushCursors::default());

        let lines = event_lines(&events);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[2].message, make_status("c", "working"));
    }

    #[test]
    fn shutdown_flushes_pending_entries_to_the_event_record() {
        let tmp = tempfile::tempdir().unwrap();
        let events = tmp.path().join("events.jsonl");
        let config = BrokerConfig {
            enabled: true,
            #[allow(clippy::cast_possible_truncation)]
            port: Some(19_500 + (std::process::id() as u16 % 100)),
            bind: "127.0.0.1".to_string(),
            ..Default::default()
        };
        let path = events.clone();
        let state = BrokerState::new(None).with_event_record(move || Some(path.clone()));
        if let Ok(handle) = start_broker(&config, state, Vec::new()) {
            publish_message(&handle.state, &make_status("a", "working"));
            drop(handle);
            assert_eq!(event_lines(&events).len(), 1);
        }
    }

    // === recent_messages function ===

    #[test]
    fn recent_messages_returns_empty_when_no_messages() {
        let state = fresh_state();
        let messages = recent_messages(&state, 10);
        assert!(messages.is_empty());
    }

    #[test]
    fn recent_messages_returns_messages_in_reverse_order() {
        let state = fresh_state();
        publish_message(&state, &make_status("a", "working")); // seq 1
        publish_message(&state, &make_status("b", "working")); // seq 2
        publish_message(&state, &make_artifact("a", "done", &[])); // seq 3

        let messages = recent_messages(&state, 10);
        assert_eq!(messages.len(), 3);
        // Should be in reverse order (newest first)
        assert_eq!(messages[0].0, 3); // seq 3
        assert_eq!(messages[1].0, 2); // seq 2
        assert_eq!(messages[2].0, 1); // seq 1
    }

    #[test]
    fn recent_messages_respects_limit() {
        let state = fresh_state();
        for i in 0..5 {
            publish_message(&state, &make_status(&format!("agent-{i}"), "working"));
        }

        let messages = recent_messages(&state, 3);
        assert_eq!(messages.len(), 3);
        // Should get the 3 most recent (seqs 5, 4, 3)
        assert_eq!(messages[0].0, 5);
        assert_eq!(messages[1].0, 4);
        assert_eq!(messages[2].0, 3);
    }

    #[test]
    fn recent_messages_includes_all_types() {
        let state = fresh_state();
        publish_message(&state, &make_status("a", "working"));
        publish_message(&state, &make_artifact("b", "done", &[]));
        publish_message(&state, &make_blocked("c", "types", "b"));
        publish_message(&state, &make_verified("d", "orchestrator", None));
        publish_message(&state, &make_feedback("e", "orchestrator", &["error"]));
        publish_message(&state, &make_question("f", "question?"));

        let messages = recent_messages(&state, 10);
        assert_eq!(messages.len(), 6);
        // Verify all types are present by checking message variants
        let has_status = messages
            .iter()
            .any(|(_, _, msg)| matches!(msg, BrokerMessage::Status { .. }));
        let has_artifact = messages
            .iter()
            .any(|(_, _, msg)| matches!(msg, BrokerMessage::Artifact { .. }));
        let has_blocked = messages
            .iter()
            .any(|(_, _, msg)| matches!(msg, BrokerMessage::Blocked { .. }));
        let has_verified = messages
            .iter()
            .any(|(_, _, msg)| matches!(msg, BrokerMessage::Verified { .. }));
        let has_feedback = messages
            .iter()
            .any(|(_, _, msg)| matches!(msg, BrokerMessage::Feedback { .. }));
        let has_question = messages
            .iter()
            .any(|(_, _, msg)| matches!(msg, BrokerMessage::Question { .. }));

        assert!(has_status, "Should contain Status message");
        assert!(has_artifact, "Should contain Artifact message");
        assert!(has_blocked, "Should contain Blocked message");
        assert!(has_verified, "Should contain Verified message");
        assert!(has_feedback, "Should contain Feedback message");
        assert!(has_question, "Should contain Question message");
    }

    // === Sequence number correctness ===

    #[test]
    fn first_message_gets_sequence_one() {
        let state = fresh_state();
        publish_message(&state, &make_status("a", "working"));
        publish_message(&state, &make_status("b", "working"));
        publish_message(&state, &make_artifact("a", "done", &[])); // seq 3

        let inner = state.read();
        assert_eq!(inner.message_log[0].0, 1);
    }

    #[test]
    fn sequence_numbers_are_globally_monotonic() {
        let state = fresh_state();
        publish_message(&state, &make_status("a", "working")); // seq 1
        publish_message(&state, &make_status("b", "working")); // seq 2
        publish_message(&state, &make_artifact("a", "done", &[])); // seq 3 -> b's inbox
        publish_message(&state, &make_artifact("b", "done", &[])); // seq 4 -> a's inbox

        let inner = state.read();
        let b_inbox_seq = inner.queues["b"][0].0; // should be 3
        let a_inbox_seq = inner.queues["a"][0].0; // should be 4
        assert!(b_inbox_seq < a_inbox_seq);
    }

    // === Terminal Status Protection Tests ===

    #[test]
    fn terminal_state_not_overwritten_by_non_terminal() {
        let state = fresh_state();
        // Set agent to terminal state "done"
        publish_message(&state, &make_artifact("feat-errors", "done", &[]));

        // Verify status is "done"
        assert_eq!(state.read().agents["feat-errors"].status, "done");

        // Try to overwrite with non-terminal state "working"
        publish_message(&state, &make_status("feat-errors", "working"));

        // Verify status remains "done" (protected)
        assert_eq!(state.read().agents["feat-errors"].status, "done");
    }

    #[test]
    fn terminal_state_not_overwritten_by_non_terminal_simple() {
        // Simplified version of the hanging test
        let state = fresh_state();

        // Set agent to terminal state "done"
        publish_message(&state, &make_artifact("feat-simple", "done", &[]));

        // Verify status is "done"
        assert_eq!(state.read().agents["feat-simple"].status, "done");

        // Try to overwrite with non-terminal state "working"
        publish_message(&state, &make_status("feat-simple", "working"));

        // Verify status remains "done" (protected)
        assert_eq!(state.read().agents["feat-simple"].status, "done");
    }

    #[test]
    fn terminal_state_can_be_overwritten_by_other_terminal() {
        let state = fresh_state();
        // Set agent to terminal state "done"
        publish_message(&state, &make_artifact("feat-errors", "done", &[]));

        // Overwrite with another terminal state "verified"
        publish_message(&state, &make_artifact("feat-errors", "verified", &[]));

        // Verify status changed to "verified"
        let inner = state.read();
        assert_eq!(inner.agents["feat-errors"].status, "verified");
    }

    #[test]
    fn non_terminal_state_can_be_overwritten_by_terminal() {
        let state = fresh_state();
        // Set agent to non-terminal state "working"
        publish_message(&state, &make_status("feat-errors", "working"));

        // Overwrite with terminal state "done"
        publish_message(&state, &make_artifact("feat-errors", "done", &[]));

        // Verify status changed to "done"
        let inner = state.read();
        assert_eq!(inner.agents["feat-errors"].status, "done");
    }

    #[test]
    fn all_terminal_states_are_protected() {
        // `committed` is intentionally excluded: bug 8 makes it transient — a
        // `working` status within the re-entry TTL re-enters working. The
        // committed-specific transitions are covered by the dedicated tests
        // below. `done` / `verified` / `blocked` remain fully terminal.
        let terminal_states = ["done", "verified", "blocked"];

        for &terminal_state in &terminal_states {
            // Create a unique agent for each terminal state
            let agent_id = format!("feat-{terminal_state}");
            let state = fresh_state(); // Use fresh_state() helper instead of Arc::new directly

            // Set agent to terminal state
            publish_message(&state, &make_artifact(&agent_id, terminal_state, &[]));

            // Try to overwrite with non-terminal state "working"
            publish_message(&state, &make_status(&agent_id, "working"));

            // Verify status remains protected
            let inner = state.read();
            assert_eq!(
                inner.agents[&agent_id].status, terminal_state,
                "Terminal state {terminal_state} should be protected from non-terminal overwrite"
            );
        }
    }

    #[test]
    fn terminal_status_protection_with_artifact_messages() {
        let state = fresh_state();
        // Set agent to terminal state via artifact
        publish_message(
            &state,
            &make_artifact("feat-config", "done", &["ConfigType"]),
        );

        // Try to overwrite with non-terminal status message
        publish_message(&state, &make_status("feat-config", "working"));

        // Verify status remains "done" (protected)
        let inner = state.read();
        assert_eq!(inner.agents["feat-config"].status, "done");
    }

    #[test]
    fn terminal_status_protection_with_blocked_messages() {
        let state = fresh_state();
        // Set agent to terminal state "blocked"
        publish_message(&state, &make_artifact("feat-ui", "blocked", &[]));

        // Try to overwrite with non-terminal status
        publish_message(&state, &make_status("feat-ui", "idle"));

        // Verify status remains "blocked" (protected)
        let inner = state.read();
        assert_eq!(inner.agents["feat-ui"].status, "blocked");
    }

    // === Bug 8: committed -> working re-entry within TTL ===

    #[test]
    fn committed_artifact_stamps_last_committed_at() {
        let state = fresh_state();
        publish_message(&state, &make_artifact("feat-x", "committed", &[]));
        let inner = state.read();
        let rec = inner.agents.get("feat-x").expect("record exists");
        assert_eq!(rec.status, "committed");
        assert!(
            rec.last_committed_at.is_some(),
            "committed artifact must stamp last_committed_at"
        );
    }

    #[test]
    fn committed_reenters_working_within_ttl() {
        // Default fresh_state TTL is 60s, so an immediate working re-enters.
        let state = fresh_state();
        publish_message(&state, &make_artifact("feat-x", "committed", &[]));
        assert_eq!(state.read().agents["feat-x"].status, "committed");

        publish_message(&state, &make_status("feat-x", "working"));
        assert_eq!(
            state.read().agents["feat-x"].status,
            "working",
            "a working status within the TTL must re-enter the working state"
        );
    }

    #[test]
    fn committed_stays_terminal_when_ttl_zero() {
        // TTL == 0 restores v0.5.0: committed is terminal against working.
        let state = fresh_state();
        state.set_republish_working_ttl(Duration::ZERO);
        publish_message(&state, &make_artifact("feat-x", "committed", &[]));
        publish_message(&state, &make_status("feat-x", "working"));
        assert_eq!(
            state.read().agents["feat-x"].status,
            "committed",
            "with TTL=0, committed must stay terminal (v0.5.0 model)"
        );
    }

    #[test]
    fn committed_does_not_reenter_after_ttl_window() {
        // A short TTL plus a back-dated committed timestamp simulates a write
        // that arrives after the window has elapsed.
        let state = fresh_state();
        state.set_republish_working_ttl(Duration::from_secs(5));
        publish_message(&state, &make_artifact("feat-x", "committed", &[]));
        {
            let mut inner = state.write();
            let rec = inner.agents.get_mut("feat-x").unwrap();
            rec.last_committed_at = Some(
                std::time::Instant::now()
                    .checked_sub(Duration::from_secs(90))
                    .unwrap(),
            );
        }
        publish_message(&state, &make_status("feat-x", "working"));
        assert_eq!(
            state.read().agents["feat-x"].status,
            "committed",
            "a working status past the TTL window must not re-enter working"
        );
    }

    // Maps to scenario `Question creates supervisor inbox when absent` from
    // v040-hardening. (test-coverage-v0-5-0 task 8.1)
    #[test]
    fn question_creates_supervisor_inbox_when_absent() {
        let state = fresh_state();
        // Register feat-x but no supervisor inbox.
        publish_message(&state, &make_status("feat-x", "working"));
        {
            let inner = state.read();
            assert!(
                !inner.queues.contains_key("orchestrator"),
                "supervisor inbox must be absent before publishing the question"
            );
        }

        publish_message(&state, &make_question("feat-x", "How should I proceed?"));

        {
            let inner = state.read();
            assert!(
                inner.queues.contains_key("orchestrator"),
                "publishing an agent.question must create the supervisor inbox; got queues: {:?}",
                inner.queues.keys().collect::<Vec<_>>()
            );
        }

        let (messages, last_seq) = poll_messages(&state, "orchestrator", 0);
        assert_eq!(
            messages.len(),
            1,
            "supervisor inbox should contain the published question"
        );
        assert!(
            matches!(&messages[0], BrokerMessage::Question { agent_id, payload }
                if agent_id == "feat-x" && payload.question == "How should I proceed?"),
            "supervisor inbox should hold the original question; got: {:?}",
            messages[0]
        );
        assert!(
            last_seq > 0,
            "poll_messages should return a non-zero cursor"
        );
    }

    // === supervisor.verify-now nudge (per-commit-verification-v0-6-x) ===

    fn nudge_state() -> Arc<BrokerState> {
        Arc::new(BrokerState::new(None).with_verify_on_commit_nudge(true))
    }

    fn supervisor_verify_now_branches(state: &Arc<BrokerState>) -> Vec<String> {
        let (msgs, _) = poll_messages(state, "orchestrator", 0);
        msgs.into_iter()
            .filter_map(|m| match m {
                BrokerMessage::VerifyNow { branch_id, .. } => Some(branch_id),
                _ => None,
            })
            .collect()
    }

    // Scenario: Nudge published on committed event.
    #[test]
    fn committed_artifact_publishes_verify_now_to_supervisor() {
        let state = nudge_state();
        publish_message(&state, &make_artifact("feat-foo", "committed", &[]));

        assert_eq!(
            supervisor_verify_now_branches(&state),
            vec!["feat-foo".to_string()],
            "a committed artifact must publish exactly one verify-now nudge carrying the branch"
        );
    }

    // Scenario: Default config enables the nudge — a default SupervisorConfig
    // resolves verify_on_commit_nudge to true, so a committed artifact through
    // a broker wired from that default publishes the nudge.
    #[test]
    fn default_config_enables_the_nudge() {
        let enabled = crate::config::SupervisorConfig::default().verify_on_commit_nudge_enabled();
        let state = Arc::new(BrokerState::new(None).with_verify_on_commit_nudge(enabled));
        publish_message(&state, &make_artifact("feat-foo", "committed", &[]));

        assert_eq!(
            supervisor_verify_now_branches(&state),
            vec!["feat-foo".to_string()],
            "the default config must enable the verify-now nudge"
        );
    }

    // Scenario: the nudge carries the committing branch verbatim, including the
    // slashed `feat/foo` form the post-commit hook may use.
    #[test]
    fn verify_now_carries_committing_branch_verbatim() {
        let state = nudge_state();
        publish_message(&state, &make_artifact("feat/foo", "committed", &[]));

        assert_eq!(
            supervisor_verify_now_branches(&state),
            vec!["feat/foo".to_string()]
        );
    }

    // Scenario: Nudge suppressed when disabled.
    #[test]
    fn committed_artifact_suppresses_nudge_when_disabled() {
        // `fresh_state()` leaves verify_on_commit_nudge at its `false` default.
        let state = fresh_state();
        publish_message(&state, &make_artifact("feat-foo", "committed", &[]));

        assert!(
            supervisor_verify_now_branches(&state).is_empty(),
            "no verify-now nudge may be published when the feature is disabled"
        );
    }

    // === verification-lifecycle: nudge triggers, freeze, merge check ===

    fn artifact_at(agent_id: &str, status: &str, sha: Option<&str>) -> BrokerMessage {
        BrokerMessage::Artifact {
            agent_id: agent_id.to_string(),
            payload: crate::broker::messages::ArtifactPayload {
                status: status.to_string(),
                exports: Vec::new(),
                modified_files: Vec::new(),
                sha: sha.map(str::to_string),
            },
        }
    }

    /// Every verify nudge in the orchestrator inbox as `(branch, trigger, sha)`.
    fn nudges(state: &Arc<BrokerState>) -> Vec<(String, Option<String>, Option<String>)> {
        let (msgs, _) = poll_messages(state, "orchestrator", 0);
        msgs.into_iter()
            .filter_map(|m| match m {
                BrokerMessage::VerifyNow {
                    branch_id,
                    trigger,
                    sha,
                } => Some((branch_id, trigger, sha)),
                _ => None,
            })
            .collect()
    }

    // Scenario: A committed artifact nudges with trigger commit.
    // Scenario: A done artifact nudges with trigger complete.
    #[test]
    fn committed_and_done_artifacts_nudge_with_their_trigger_and_tip() {
        for (status, trigger, sha) in [
            ("committed", "commit", "abc123"),
            ("done", "complete", "def456"),
        ] {
            let state = nudge_state();
            publish_message(&state, &artifact_at("feat-x", status, Some(sha)));
            assert_eq!(
                nudges(&state),
                vec![(
                    "feat-x".to_string(),
                    Some(trigger.to_string()),
                    Some(sha.to_string())
                )],
                "{status}"
            );
        }
    }

    // A `done` without a sha (code-less work in a commit-less worktree) still
    // nudges; the nudge simply carries no tip.
    #[test]
    fn a_done_artifact_without_a_sha_nudges_without_a_tip() {
        let state = nudge_state();
        publish_message(&state, &artifact_at("feat-x", "done", None));
        assert_eq!(
            nudges(&state),
            vec![("feat-x".to_string(), Some("complete".to_string()), None)]
        );
    }

    // Scenario: A rewrite draws no nudge; disabling the nudge suppresses both
    // triggers.
    #[test]
    fn rewritten_and_disabled_draw_no_nudge() {
        for (enabled, status) in [(true, "rewritten"), (false, "committed"), (false, "done")] {
            let state = Arc::new(BrokerState::new(None).with_verify_on_commit_nudge(enabled));
            publish_message(&state, &artifact_at("feat-x", status, Some("abc123")));
            assert!(
                nudges(&state).is_empty(),
                "enabled={enabled} status={status}"
            );
        }
    }

    fn freeze(agent_id: &str, sha: &str) -> BrokerMessage {
        BrokerMessage::Freeze {
            agent_id: agent_id.to_string(),
            sha: sha.to_string(),
        }
    }

    fn verified_at(agent_id: &str, sha: Option<&str>) -> BrokerMessage {
        BrokerMessage::Verified {
            agent_id: agent_id.to_string(),
            payload: VerifiedPayload {
                verified_by: "orchestrator".to_string(),
                message: None,
                sha: sha.map(str::to_string),
            },
        }
    }

    // Scenario: A freeze reaches only its agent.
    #[test]
    fn a_freeze_reaches_only_its_agent_and_is_recorded() {
        let state = fresh_state();
        publish_message(&state, &make_status("feat-x", "working"));
        publish_message(&state, &make_status("feat-y", "working"));

        publish_message(&state, &freeze("feat-x", "abc123"));

        let has_freeze = |agent: &str| {
            poll_messages(&state, agent, 0)
                .0
                .iter()
                .any(|m| matches!(m, BrokerMessage::Freeze { .. }))
        };
        assert!(has_freeze("feat-x"));
        assert!(!has_freeze("feat-y"));
        assert!(!has_freeze("orchestrator"));
        assert_eq!(
            state.read().frozen.get("feat-x").map(String::as_str),
            Some("abc123")
        );
        assert_eq!(state.read().agents["feat-x"].status, "working");
    }

    // Scenario: A verdict clears the freeze — verified and orchestrator
    // feedback do; feedback from another sender does not.
    #[test]
    fn a_verdict_clears_the_freeze() {
        for (verdict, clears) in [
            (verified_at("feat-x", None), true),
            (make_feedback("feat-x", "orchestrator", &["fix it"]), true),
            (
                make_feedback("feat-x", "branch-guard", &["wrong branch"]),
                false,
            ),
        ] {
            let state = fresh_state();
            publish_message(&state, &freeze("feat-x", "abc123"));
            publish_message(&state, &verdict);
            assert_eq!(
                !state.read().frozen.contains_key("feat-x"),
                clears,
                "{verdict:?}"
            );
        }
    }

    // Scenario: The verified tip is recorded; a verified without sha records
    // no tip.
    #[test]
    fn verified_records_its_tip_only_when_it_carries_one() {
        let state = fresh_state();
        publish_message(&state, &verified_at("feat-y", None));
        publish_message(&state, &verified_at("feat-x", Some("aaa111")));
        let inner = state.read();
        assert_eq!(
            inner.verified_shas.get("feat-x").map(String::as_str),
            Some("aaa111")
        );
        assert!(!inner.verified_shas.contains_key("feat-y"));
    }

    fn advanced_main_at(merged_branch: &str, merged_sha: Option<&str>) -> BrokerMessage {
        let BrokerMessage::AdvancedMain { mut payload } =
            make_advanced_main("orchestrator", merged_branch)
        else {
            unreachable!()
        };
        payload.merged_sha = merged_sha.map(str::to_string);
        BrokerMessage::AdvancedMain { payload }
    }

    fn merge_checks(state: &Arc<BrokerState>) -> Vec<String> {
        poll_messages(state, "orchestrator", 0)
            .0
            .into_iter()
            .filter_map(|m| match m {
                BrokerMessage::Question { payload, .. }
                    if payload.question.starts_with("[merge-check]") =>
                {
                    Some(payload.question)
                }
                _ => None,
            })
            .collect()
    }

    // Scenario: Merging a newer tip than the verified one is flagged.
    #[test]
    fn merging_a_newer_tip_than_the_verified_one_is_flagged() {
        let state = fresh_state();
        publish_message(&state, &verified_at("feat-x", Some("aaa111")));
        publish_message(&state, &advanced_main_at("feat/x", Some("bbb222")));

        let checks = merge_checks(&state);
        assert_eq!(checks.len(), 1, "{checks:?}");
        assert!(
            poll_messages(&state, "orchestrator", 0)
                .0
                .iter()
                .any(|m| matches!(
                    m,
                    BrokerMessage::Question { agent_id, .. } if agent_id == MERGE_CHECK_SENDER
                )),
            "the merge check is the broker's question, not the worker's"
        );
        for needle in ["feat/x", "aaa111", "bbb222"] {
            assert!(checks[0].contains(needle), "{needle} in {}", checks[0]);
        }
    }

    // A merge with no verified tip recorded is flagged too.
    #[test]
    fn merging_without_a_recorded_verified_tip_is_flagged() {
        let state = fresh_state();
        publish_message(&state, &advanced_main_at("feat/x", Some("bbb222")));
        let checks = merge_checks(&state);
        assert_eq!(checks.len(), 1, "{checks:?}");
        assert!(checks[0].contains("feat/x") && checks[0].contains("bbb222"));
    }

    // Scenario: Merging the verified tip raises nothing (an abbreviated tip
    // names the same commit); Scenario: An advanced-main without merged_sha is
    // unchanged.
    #[test]
    fn merging_the_verified_tip_or_no_tip_raises_nothing() {
        for merged in [Some("aaa111"), Some("aaa111f00d"), None] {
            let state = fresh_state();
            publish_message(&state, &make_status("feat-y", "working"));
            publish_message(&state, &verified_at("feat-x", Some("aaa111")));
            publish_message(&state, &advanced_main_at("feat/x", merged));
            assert!(merge_checks(&state).is_empty(), "{merged:?}");
            assert!(
                poll_messages(&state, "feat-y", 0)
                    .0
                    .iter()
                    .any(|m| matches!(m, BrokerMessage::AdvancedMain { .. })),
                "advanced-main still broadcasts ({merged:?})"
            );
        }
    }

    // The nudge must not perturb the committing agent's record: its sticky
    // `committed` status and its own `last_message` are preserved.
    #[test]
    fn nudge_does_not_overwrite_committing_agent_record() {
        let state = nudge_state();
        publish_message(&state, &make_artifact("feat-foo", "committed", &["api_fn"]));

        let inner = state.read();
        let record = inner
            .agents
            .get("feat-foo")
            .expect("committing record exists");
        assert_eq!(record.status, "committed", "status must remain committed");
        assert!(
            matches!(record.last_message, Some(BrokerMessage::Artifact { .. })),
            "last_message must remain the committing artifact, not the nudge"
        );
    }

    // The nudge is logged with its own sequence number after the artifact.
    #[test]
    fn nudge_appears_in_message_log_after_artifact() {
        let state = nudge_state();
        publish_message(&state, &make_artifact("feat-foo", "committed", &[]));

        let inner = state.read();
        assert_eq!(inner.message_log.len(), 2, "artifact + nudge");
        assert!(matches!(
            inner.message_log[0].2,
            BrokerMessage::Artifact { .. }
        ));
        assert!(matches!(
            inner.message_log[1].2,
            BrokerMessage::VerifyNow { .. }
        ));
        assert!(
            inner.message_log[0].0 < inner.message_log[1].0,
            "nudge sequence number must follow the artifact's"
        );
    }

    /// A finished rebase's `rewritten` artifact leaves the agent's status as
    /// it was and draws no verify nudge.
    #[test]
    fn a_rewritten_artifact_keeps_the_status_and_draws_no_nudge() {
        let state = Arc::new(BrokerState::new(None).with_verify_on_commit_nudge(true));
        for prior in ["working", "idle"] {
            let agent = format!("feat-{prior}");
            publish_message(&state, &make_status(&agent, prior));
            publish_message(&state, &make_artifact(&agent, "rewritten", &[]));
            assert_eq!(state.read().agents[&agent].status, prior);
        }
        assert!(
            !state
                .read()
                .message_log
                .iter()
                .any(|(_, _, m)| matches!(m, BrokerMessage::VerifyNow { .. })),
            "rewritten draws no verify-now"
        );
        publish_message(&state, &make_artifact("feat-new", "rewritten", &[]));
        assert_eq!(
            state.read().agents["feat-new"].status,
            "working",
            "a first-seen rebasing agent is working, not blank"
        );
    }
}
