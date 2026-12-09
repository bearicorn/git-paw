//! Axum HTTP server for the broker.
//!
//! Defines the router and endpoint handlers for `/publish`, `/messages/:agent_id`,
//! and `/status`. All handlers follow the lock discipline documented in
//! [`super`] — no `RwLock` guard is held across an `.await` boundary.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use super::conflict::CONFLICT_DETECTOR_SENDER;
use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use regex::Regex;
use serde::Deserialize;

use super::BrokerState;
use super::delivery;
use super::messages::BrokerMessage;
use super::origin;
use super::wire::{
    AgentStatus, ErrorBody, LogEntry, LogResponse, PollResponse, SCHEMA_VERSION, StatusResponse,
};
use super::{WatchTarget, watcher};
use crate::static_regex::static_regex;

/// Compiled-once regex matching the only `agent_id` shapes the broker accepts:
/// the root identity `"orchestrator"` (or, until v1.0.0, its deprecated
/// spelling `"supervisor"`), or a `{prefix}/{name}` / `{prefix}-{name}` slug whose two
/// segments each begin with `[a-z0-9]` and consist of `[a-z0-9-]`. See
/// `supervisor-bugfixes-v0-5-x` §4 + `broker-messages` spec.
///
/// The prefix is deliberately *not* restricted to `feat`. git-paw creates
/// worktrees on whatever branch it is given — `branch_prefix` is user-
/// configurable (documented default `"spec/"`), and the shipped config example
/// advertises `branches = ["feat/api", "fix/db"]` — so pinning the broker to
/// `feat` left every `fix/`, `spec/`, `chore/`… agent unable to register,
/// report, ask, or block, with no way to reach the supervisor to say so.
///
/// The two-segment shape is still enforced: it is what keeps a bare word (a
/// typo, or an unsubstituted `<agent-id>` label) from being accepted as an id.
fn agent_id_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        static_regex(r"^(orchestrator|supervisor|[a-z0-9][a-z0-9-]*[/-][a-z0-9][a-z0-9-]*)$")
    })
}

/// Returns whether `value` is an `agent_id` the `/publish` handler accepts.
///
/// The handler's own predicate, exposed so that callers deriving an id —
/// notably [`crate::broker::messages::slugify_branch`] and its tests — are
/// checked against the very regex that would reject them on the wire, rather
/// than against a second copy of the pattern that can drift from it. That
/// drift is exactly what let an `_` in a branch name become an id every
/// publish answered with HTTP 400 (PP-26).
#[must_use]
pub fn is_valid_agent_id(value: &str) -> bool {
    agent_id_regex().is_match(value)
}

/// Compiled-once regex matching unfilled placeholder strings — exact match
/// `<anything>` from start to end.
fn placeholder_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| static_regex(r"^<.*>$"))
}

/// Build the HTTP 400 response for an `agent_id` that did not match
/// [`agent_id_regex`].
fn agent_id_rejection(value: &str) -> Response {
    (
        StatusCode::BAD_REQUEST,
        axum::Json(ErrorBody {
            value: Some(value.to_string()),
            detail: Some("agent_id must be 'orchestrator' or a {prefix}/{name} / {prefix}-{name} slug (lowercase, e.g. feat/add-auth, fix-db-timeout)".to_string()),
            ..ErrorBody::new("invalid agent_id")
        }),
    )
        .into_response()
}

/// Build the HTTP 400 response for a payload string that looks like an
/// unfilled placeholder (`<…>`).
fn placeholder_rejection(field: &str, value: &str) -> Response {
    (
        StatusCode::BAD_REQUEST,
        axum::Json(ErrorBody {
            field: Some(field.to_string()),
            value: Some(value.to_string()),
            detail: Some("substitute the real value before publishing".to_string()),
            ..ErrorBody::new("field looks like an unfilled placeholder")
        }),
    )
        .into_response()
}

/// Returns `Some(response)` if any tracked payload string field of `msg`
/// matches [`placeholder_regex`]; otherwise `None`.
///
/// Per `supervisor-bugfixes-v0-5-x` design D5, the placeholder check covers
/// only the fields the supervisor skill's example curls populate:
/// `payload.question`, `payload.needs`, each string element of
/// `payload.errors[]`, and `payload.answer` / `payload.re`. Other free-form
/// string fields (`StatusPayload.message`, `VerifiedPayload.message`) are
/// left alone — real human content sometimes uses angle brackets inline.
fn check_placeholder_fields(msg: &BrokerMessage) -> Option<Response> {
    let re = placeholder_regex();
    match msg {
        BrokerMessage::Question { payload, .. } => {
            if re.is_match(&payload.question) {
                return Some(placeholder_rejection("question", &payload.question));
            }
        }
        BrokerMessage::Blocked { payload, .. } => {
            if re.is_match(&payload.needs) {
                return Some(placeholder_rejection("needs", &payload.needs));
            }
        }
        BrokerMessage::Feedback { payload, .. } => {
            for err in &payload.errors {
                if re.is_match(err) {
                    return Some(placeholder_rejection("errors", err));
                }
            }
        }
        BrokerMessage::Answer { payload, .. } => {
            if re.is_match(&payload.answer) {
                return Some(placeholder_rejection("answer", &payload.answer));
            }
            if let Some(re_field) = &payload.re
                && re.is_match(re_field)
            {
                return Some(placeholder_rejection("re", re_field));
            }
        }
        BrokerMessage::Status { .. }
        | BrokerMessage::Artifact { .. }
        | BrokerMessage::Verified { .. }
        | BrokerMessage::Intent { .. }
        | BrokerMessage::AdvancedMain { .. }
        | BrokerMessage::Learning { .. }
        | BrokerMessage::VerifyNow { .. }
        | BrokerMessage::Freeze { .. } => {}
    }
    None
}

/// Request body for the `POST /watch` endpoint — a live filesystem watch
/// target to register on the running broker.
#[derive(Deserialize)]
struct WatchRequest {
    /// Agent identifier (slugified branch name) that owns the worktree.
    agent_id: String,
    /// Absolute path to the worktree root to begin watching.
    worktree_path: String,
    /// CLI label running in the agent's pane (e.g. `"claude"`). Optional —
    /// an absent or empty value leaves the roster's CLI column unseeded,
    /// matching the start-time behaviour for a blank CLI.
    #[serde(default)]
    cli: String,
    /// The spec the agent was launched from, when it was. Optional — a body
    /// without it registers the target exactly as before, and the agent stays
    /// unmapped for the learnings aggregator's intra-/cross-spec split.
    #[serde(default)]
    spec_id: Option<String>,
}

/// Longest spec id `POST /watch` accepts.
const MAX_SPEC_ID_LEN: usize = 128;

/// Whether `spec_id` has the shape of a spec id every supported format uses:
/// at most [`MAX_SPEC_ID_LEN`] characters of ASCII letters, digits, `.`, `_`,
/// `/` and `-`.
fn spec_id_is_valid(spec_id: &str) -> bool {
    spec_id.len() <= MAX_SPEC_ID_LEN
        && spec_id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | '-'))
}

/// Query parameters for the `GET /messages/:agent_id` endpoint.
#[derive(Deserialize)]
struct PollQuery {
    /// Return only messages with sequence number > `since`. Defaults to 0.
    since: Option<String>,
}

/// Query parameters for the `GET /log` endpoint.
#[derive(Deserialize)]
struct LogQuery {
    /// Return only entries with sequence number > `since`. Defaults to 0.
    since: Option<String>,
    /// Hold the request for up to this many whole seconds when no entry is
    /// newer than `since`. Absent means "answer immediately".
    wait: Option<String>,
}

/// Upper bound on a `GET /log` long-poll, in seconds. A client asking for
/// longer is served at the cap rather than refused, so no caller can pin a
/// handler task indefinitely.
const MAX_LOG_WAIT_SECONDS: u64 = 60;

/// Builds the axum [`Router`] with all broker endpoints, wrapped in the
/// browser-exposure guard.
///
/// `bind_is_loopback` comes from [`origin::is_loopback_bind`] applied to
/// `[broker] bind`; it decides whether the `Host` check runs (see
/// [`origin::decide_request_origin`]). The guard is a
/// [`axum::middleware::from_fn`] layer over the whole router rather than a
/// per-handler check, so it runs before routing — covering every route and the
/// `404`/`405` fallbacks alike, including any route added later.
pub fn router(state: Arc<BrokerState>, bind_is_loopback: bool) -> Router {
    Router::new()
        .route("/publish", post(publish))
        .route("/watch", post(watch).delete(unwatch))
        .route("/pane-delivered", post(pane_delivered))
        .route("/messages/{agent_id}", get(messages))
        .route("/status", get(status))
        .route("/log", get(log))
        .with_state(state)
        .layer(axum::middleware::from_fn(
            move |request: axum::extract::Request, next: axum::middleware::Next| async move {
                origin_guard(bind_is_loopback, request, next).await
            },
        ))
}

/// Reads one header as the guard sees it: absent, a single readable value, or
/// unusable because it was sent more than once or its bytes are not valid
/// UTF-8. Both unusable shapes are request-smuggling signals, so neither is
/// collapsed into "absent" or silently resolved to the first value.
fn header_view<'a>(
    headers: &'a HeaderMap,
    name: &axum::http::HeaderName,
) -> origin::HeaderView<'a> {
    let mut values = headers.get_all(name).iter();
    let Some(first) = values.next() else {
        return origin::HeaderView::Absent;
    };
    if values.next().is_some() {
        return origin::HeaderView::Unusable;
    }
    first
        .to_str()
        .map_or(origin::HeaderView::Unusable, origin::HeaderView::Value)
}

/// Middleware that refuses browser-shaped and foreign-`Host` requests with
/// `403` before they reach any route.
async fn origin_guard(
    bind_is_loopback: bool,
    request: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let headers = request.headers();
    let host = header_view(headers, &axum::http::header::HOST);
    let origin = header_view(headers, &axum::http::header::ORIGIN);
    // `Uri::authority` is populated only for an absolute-form request target
    // (`GET http://host/path`); an ordinary origin-form target leaves it None.
    let target_authority = request
        .uri()
        .authority()
        .map(axum::http::uri::Authority::as_str);

    if let Err(rejection) =
        origin::decide_request_origin(host, origin, target_authority, bind_is_loopback)
    {
        return (
            StatusCode::FORBIDDEN,
            axum::Json(ErrorBody::new(rejection.error_message())),
        )
            .into_response();
    }
    next.run(request).await
}

/// `POST /publish` — accepts a JSON [`BrokerMessage`] and queues it for delivery.
///
/// Delivery is synchronous and can block (the opsx role-gating guard shells out
/// to `git` for a `committed` artifact), so it runs on tokio's blocking pool
/// rather than on an async worker thread.
///
/// - 415 if `Content-Type` is missing or not `application/json`
/// - 400 if body is empty or fails validation
/// - 500 if the offloaded delivery task fails
/// - 202 on success
async fn publish(
    State(state): State<Arc<BrokerState>>,
    headers: HeaderMap,
    body: String,
) -> Response {
    // Check Content-Type
    let content_type = headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");

    if !content_type.starts_with("application/json") {
        return (
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            axum::Json(ErrorBody::new("Content-Type must be application/json")),
        )
            .into_response();
    }

    // Check for empty body
    if body.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            axum::Json(ErrorBody::new("request body must not be empty")),
        )
            .into_response();
    }

    // Parse and validate
    match BrokerMessage::from_json(&body) {
        Ok(msg) => {
            // Validate the top-level agent_id against the broker regex.
            // Phantom debris (`"a"`, `"<agent-id>"`, empty strings) is
            // rejected at the API boundary so it cannot leak into
            // `/status`.
            if !is_valid_agent_id(msg.agent_id()) {
                return agent_id_rejection(msg.agent_id());
            }
            // Reject obviously-unfilled placeholder strings in the few
            // payload fields the supervisor skill's examples touch.
            if let Some(rejection) = check_placeholder_fields(&msg) {
                return rejection;
            }
            // The conflict detector publishes in-process; nothing over HTTP
            // may speak as it.
            let sender = delivery::sender_id(&msg);
            if sender == CONFLICT_DETECTOR_SENDER
                || sender == delivery::MERGE_CHECK_SENDER
                || sender == delivery::DELIVERY_CHECK_SENDER
            {
                return (
                    StatusCode::BAD_REQUEST,
                    axum::Json(ErrorBody::new(format!(
                        "'{sender}' is a reserved sender id"
                    ))),
                )
                    .into_response();
            }
            // A verdict — `agent.verified`, or `agent.feedback` claiming the
            // root identity — needs the session's authority credential. The
            // check runs before routing, so a refusal changes no state.
            if is_verdict(&msg)
                && !state.authorizes(headers.get(AUTHORITY_HEADER).and_then(|v| v.to_str().ok()))
            {
                return (
                    StatusCode::FORBIDDEN,
                    axum::Json(ErrorBody::new("authority required")),
                )
                    .into_response();
            }
            // `publish_message` is synchronous and, on the role-gating path,
            // spawns a blocking `git` subprocess. Run it on tokio's blocking
            // pool so a burst of `committed` artifacts cannot occupy every
            // async worker thread and stall the rest of the HTTP surface. The
            // delivery path itself — lock scope, routing, and the guard it
            // invokes — is unchanged; only where it executes moves.
            match tokio::task::spawn_blocking(move || delivery::publish_message(&state, &msg)).await
            {
                // The body tells the publisher the message's sequence number,
                // so it can later ask whether its recipient read it.
                Ok(seq) => (
                    StatusCode::ACCEPTED,
                    axum::Json(super::wire::PublishResponse { seq }),
                )
                    .into_response(),
                Err(_) => (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    axum::Json(ErrorBody::new("publish task failed")),
                )
                    .into_response(),
            }
        }
        Err(e) => (
            StatusCode::BAD_REQUEST,
            axum::Json(ErrorBody::new(e.to_string())),
        )
            .into_response(),
    }
}

/// Request header carrying the session's broker authority credential.
pub const AUTHORITY_HEADER: &str = "x-paw-authority";

/// Whether `msg` carries the root session's authority: every
/// `agent.verified`, `agent.feedback` whose sender is the root identity
/// `orchestrator` (the decode has already rewritten the deprecated spelling),
/// and an `agent.status` or `agent.artifact` that claims the `verified`
/// status for an agent other than the root identity — the roster copies
/// that status straight into the agent's row, so it would mark the branch
/// verified as surely as `agent.verified` does. `orchestrator.freeze` is a
/// verdict too: it stops a worker's commits; so is an `agent.advanced-main`
/// carrying `merged_sha`, which the exit summary trusts as merge truth. Feedback from any other sender
/// (the branch-guard hook, a person) and every other status are not
/// verdicts.
fn is_verdict(msg: &BrokerMessage) -> bool {
    let claims_verified = |agent_id: &str, status: &str| {
        agent_id != crate::surface::ROOT_AGENT_ID && status.trim().eq_ignore_ascii_case("verified")
    };
    match msg {
        BrokerMessage::Verified { .. } | BrokerMessage::Freeze { .. } => true,
        // A merged tip decides whether the exit summary counts the branch
        // merged, so only the root may assert one.
        BrokerMessage::AdvancedMain { payload } => payload.merged_sha.is_some(),
        BrokerMessage::Feedback { payload, .. } => payload.from == crate::surface::ROOT_AGENT_ID,
        BrokerMessage::Status { agent_id, payload } => claims_verified(agent_id, &payload.status),
        BrokerMessage::Artifact { agent_id, payload } => claims_verified(agent_id, &payload.status),
        _ => false,
    }
}

/// `POST /watch` — registers a live filesystem watch target on the running
/// broker so the watcher begins surfacing the worktree's activity without a
/// restart.
///
/// Bound to loopback only, on the same listener as `/publish` and `/status`.
///
/// - 415 if `Content-Type` is missing or not `application/json`
/// - 400 if the body is empty, malformed, has an invalid `agent_id`, or an
///   empty / placeholder `worktree_path`
/// - 202 on success (including an idempotent re-registration, which records
///   nothing new and spawns no watcher)
async fn watch(
    State(state): State<Arc<BrokerState>>,
    headers: HeaderMap,
    body: String,
) -> Response {
    let content_type = headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if !content_type.starts_with("application/json") {
        return (
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            axum::Json(ErrorBody::new("Content-Type must be application/json")),
        )
            .into_response();
    }
    if body.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            axum::Json(ErrorBody::new("request body must not be empty")),
        )
            .into_response();
    }

    let req: WatchRequest = match serde_json::from_str(&body) {
        Ok(r) => r,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                axum::Json(ErrorBody::new(e.to_string())),
            )
                .into_response();
        }
    };

    // Validate agent_id against the same regex `/publish` enforces, so
    // phantom debris cannot mint a watch target.
    if !agent_id_regex().is_match(&req.agent_id) {
        return agent_id_rejection(&req.agent_id);
    }
    // The worktree path must be present and not an unfilled placeholder.
    if req.worktree_path.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            axum::Json(ErrorBody::new("worktree_path must not be empty")),
        )
            .into_response();
    }
    if placeholder_regex().is_match(&req.worktree_path) {
        return placeholder_rejection("worktree_path", &req.worktree_path);
    }

    // The spec id ends up in the learnings file the orchestrator reads, so it
    // is held to the shape real spec ids have: short, one line, no markup.
    let spec_id = req.spec_id.as_deref().filter(|s| !s.is_empty());
    if let Some(spec_id) = spec_id
        && !spec_id_is_valid(spec_id)
    {
        return (
            StatusCode::BAD_REQUEST,
            axum::Json(ErrorBody::new(format!(
                "spec_id must be at most {MAX_SPEC_ID_LEN} characters of [A-Za-z0-9._/-]"
            ))),
        )
            .into_response();
    }

    // Record the agent -> spec mapping before the target moves, so a forward
    // conflict involving this agent is classified against its spec.
    if let (Some(spec_id), Some(aggregator)) = (spec_id, state.learnings.as_ref())
        && let Ok(mut agg) = aggregator.lock()
    {
        agg.set_spec_id(&req.agent_id, spec_id);
    }

    let target = WatchTarget {
        agent_id: req.agent_id,
        cli: req.cli,
        worktree_path: std::path::PathBuf::from(req.worktree_path),
    };

    // Record the target (idempotent). Only spawn a watcher for a freshly
    // registered path, and only when the broker has a live shutdown signal to
    // enroll it in (absent in router-only unit tests).
    if state.register_watch_target(&target)
        && let Some(rx) = state.watcher_shutdown_rx()
    {
        watcher::spawn_watcher(&state, target, rx);
    }

    StatusCode::ACCEPTED.into_response()
}

/// Request body for `DELETE /watch`.
#[derive(Deserialize)]
struct UnwatchRequest {
    /// Worktree path of the watch target to withdraw.
    worktree_path: String,
}

/// `DELETE /watch` — withdraws a watch target before its worktree is torn
/// down: stops its watcher (waiting for it to finish), forgets the target and
/// withdraws its agent from the conflict detector.
///
/// Root-side only: withdrawing a peer silences its conflict warnings, so the
/// session's authority credential is required, as for a verdict.
///
/// - 403 without a valid `X-Paw-Authority` credential (nothing changes)
/// - 415 if `Content-Type` is missing or not `application/json`
/// - 400 if the body is empty or malformed
/// - 204 otherwise, including for a path that is not watched (no effect)
async fn unwatch(
    State(state): State<Arc<BrokerState>>,
    headers: HeaderMap,
    body: String,
) -> Response {
    if !state.authorizes(headers.get(AUTHORITY_HEADER).and_then(|v| v.to_str().ok())) {
        return (
            StatusCode::FORBIDDEN,
            axum::Json(ErrorBody::new("authority required")),
        )
            .into_response();
    }
    let content_type = headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if !content_type.starts_with("application/json") {
        return (
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            axum::Json(ErrorBody::new("Content-Type must be application/json")),
        )
            .into_response();
    }
    let req: UnwatchRequest = match serde_json::from_str(&body) {
        Ok(r) => r,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                axum::Json(ErrorBody::new(e.to_string())),
            )
                .into_response();
        }
    };
    state
        .withdraw_watch_target(std::path::Path::new(&req.worktree_path))
        .await;
    StatusCode::NO_CONTENT.into_response()
}

/// Body of `POST /pane-delivered`.
#[derive(Debug, Deserialize)]
struct PaneDeliveredRequest {
    /// The agent whose pane the instruction was typed into.
    agent_id: String,
    /// The instruction's sequence number.
    seq: u64,
}

/// `POST /pane-delivered` — records that orchestrator instruction `seq` was
/// typed into `agent_id`'s pane and reported delivered, so a commit after it
/// raises no `[delivery]` question for it. Not logged as a message.
///
/// Root-side only: a record silences a delivery check, so the session's
/// authority credential is required, as for a verdict.
///
/// - 403 without a valid `X-Paw-Authority` credential (nothing changes)
/// - 415 if `Content-Type` is missing or not `application/json`
/// - 400 if the body is empty or malformed
/// - 404 if `seq` is not an orchestrator `agent.feedback` or
///   `orchestrator.freeze` in that agent's inbox (nothing changes)
/// - 204 otherwise
async fn pane_delivered(
    State(state): State<Arc<BrokerState>>,
    headers: HeaderMap,
    body: String,
) -> Response {
    if !state.authorizes(headers.get(AUTHORITY_HEADER).and_then(|v| v.to_str().ok())) {
        return (
            StatusCode::FORBIDDEN,
            axum::Json(ErrorBody::new("authority required")),
        )
            .into_response();
    }
    let content_type = headers
        .get("content-type")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    if !content_type.starts_with("application/json") {
        return (
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            axum::Json(ErrorBody::new("Content-Type must be application/json")),
        )
            .into_response();
    }
    let req: PaneDeliveredRequest = match serde_json::from_str(&body) {
        Ok(r) => r,
        Err(e) => {
            return (
                StatusCode::BAD_REQUEST,
                axum::Json(ErrorBody::new(e.to_string())),
            )
                .into_response();
        }
    };
    if !delivery::record_pane_delivered(&state, &req.agent_id, req.seq) {
        return (
            StatusCode::NOT_FOUND,
            axum::Json(ErrorBody::new(
                "seq is not an orchestrator instruction for that agent",
            )),
        )
            .into_response();
    }
    StatusCode::NO_CONTENT.into_response()
}

/// `GET /messages/:agent_id?since=N` — polls for messages destined to the given agent.
///
/// - 400 if `agent_id` contains invalid characters
/// - 400 if `since` is present but not a valid `u64`
/// - 200 with `{"messages": [...], "last_seq": N}` on success
async fn messages(
    State(state): State<Arc<BrokerState>>,
    Path(agent_id): Path<String>,
    Query(params): Query<PollQuery>,
) -> Response {
    // Validate agent_id: only lowercase alphanumeric, hyphens, underscores
    if agent_id.is_empty()
        || !agent_id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
    {
        return (
            StatusCode::BAD_REQUEST,
            axum::Json(ErrorBody::new("agent_id must match [a-z0-9-_]+")),
        )
            .into_response();
    }
    let agent_id = super::wire::normalize_root_identity(agent_id);

    let since = match params.since {
        Some(s) => match s.parse::<u64>() {
            Ok(n) => n,
            Err(_) => {
                return (
                    StatusCode::BAD_REQUEST,
                    axum::Json(ErrorBody::new("since must be a valid u64")),
                )
                    .into_response();
            }
        },
        None => 0,
    };

    delivery::record_read(&state, &agent_id, since);
    let (msgs, last_seq) = delivery::poll_messages(&state, &agent_id, since);
    (
        StatusCode::OK,
        axum::Json(PollResponse {
            schema_version: SCHEMA_VERSION,
            messages: msgs,
            last_seq,
        }),
    )
        .into_response()
}

/// Collects log entries newer than `since`, holding the request for up to
/// `wait` when there are none.
///
/// Registers interest in the publish notification *before* each re-check, so
/// an entry appended between the check and the await still wakes the waiter.
/// [`delivery::full_log`] takes and releases the state read lock inside a
/// single statement, so no guard is ever live across the `.await`
/// (`clippy::await_holding_lock`).
async fn await_log_entries(
    state: &Arc<BrokerState>,
    since: u64,
    wait: Duration,
) -> Vec<(u64, std::time::SystemTime, BrokerMessage)> {
    let deadline = tokio::time::Instant::now() + wait;
    loop {
        let notified = state.publish_notified();
        tokio::pin!(notified);
        notified.as_mut().enable();

        let raw = delivery::full_log(state, since);
        if !raw.is_empty() {
            return raw;
        }
        if tokio::time::timeout_at(deadline, notified).await.is_err() {
            // The wait elapsed. One last read so an entry published in the
            // same instant as the timeout is still returned.
            return delivery::full_log(state, since);
        }
    }
}

/// `GET /log?since=N&wait=S` — returns the broker's message log filtered to
/// `seq > since`, optionally long-polling for up to `wait` seconds.
///
/// Used by `commands::supervisor::supervisor` to reconstruct broker state from outside the
/// dashboard process so it can build the dependency graph for merge ordering
/// and write a real session summary instead of an empty one, and by the
/// orchestrator read surface (`wait_for_events`, `sweep.sh events`, the drive
/// loop's message observer) to advance a cursor event-by-event.
///
/// With `wait` present and nothing newer than `since`, the request is held
/// until an entry is appended or the wait elapses, capped at
/// [`MAX_LOG_WAIT_SECONDS`]. Without `wait` the handler answers immediately,
/// exactly as before. In both cases an empty answer reports
/// `last_seq = since`, so a reader's cursor never rewinds.
async fn log(State(state): State<Arc<BrokerState>>, Query(params): Query<LogQuery>) -> Response {
    let since = match params.since {
        Some(s) => match s.parse::<u64>() {
            Ok(n) => n,
            Err(_) => {
                return (
                    StatusCode::BAD_REQUEST,
                    axum::Json(ErrorBody::new("since must be a valid u64")),
                )
                    .into_response();
            }
        },
        None => 0,
    };
    let wait = match params.wait {
        Some(w) => match w.parse::<u64>() {
            Ok(n) => Some(Duration::from_secs(n.min(MAX_LOG_WAIT_SECONDS))),
            Err(_) => {
                return (
                    StatusCode::BAD_REQUEST,
                    axum::Json(ErrorBody::new("wait must be a valid u64")),
                )
                    .into_response();
            }
        },
        None => None,
    };

    let raw = match wait {
        Some(w) => await_log_entries(&state, since, w).await,
        None => delivery::full_log(&state, since),
    };
    // An empty answer holds the caller's cursor at `since` rather than
    // rewinding it to 0.
    let last_seq = raw.iter().map(|(s, _, _)| *s).max().unwrap_or(since);
    let entries: Vec<LogEntry> = raw
        .into_iter()
        .map(|(seq, ts, message)| LogEntry {
            seq,
            timestamp_unix_secs: ts
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs()),
            message,
        })
        .collect();

    (
        StatusCode::OK,
        axum::Json(LogResponse {
            schema_version: SCHEMA_VERSION,
            entries,
            last_seq,
            epoch: state.epoch(),
        }),
    )
        .into_response()
}

/// `GET /status` — returns broker health and agent summary.
async fn status(State(state): State<Arc<BrokerState>>) -> Response {
    let uptime = state.uptime_seconds();
    let agents = delivery::agent_status_snapshot(&state);
    let (verified_shas, frozen) = {
        let mut inner = state.write();
        // The marker is the enforcement: a freeze whose worktree no longer
        // holds one (`sweep.sh unfreeze`, a verdict lifted out of band) is
        // over, so the record is dropped rather than reported.
        let lifted: Vec<String> = inner
            .frozen
            .keys()
            .filter(|agent| {
                inner
                    .watched_paths
                    .iter()
                    .find(|(_, id)| id == agent)
                    .is_some_and(|(path, _)| crate::freeze::marker_present(path) == Some(false))
            })
            .cloned()
            .collect();
        for agent in lifted {
            inner.frozen.remove(&agent);
        }
        (inner.verified_shas.clone(), inner.frozen.clone())
    };
    let now = std::time::SystemTime::now();
    let agents: Vec<AgentStatus> = {
        let inner = state.read();
        agents
            .iter()
            .map(|entry| {
                let (read_through, unread) =
                    delivery::unread_orchestrator_messages(&inner, &entry.agent_id);
                AgentStatus {
                    read_through,
                    unread: super::wire::UnreadSummary::from_unread(&unread, now),
                    pane_delivered: delivery::pane_delivered_unread(&inner, &entry.agent_id),
                    ..AgentStatus::from(entry)
                }
            })
            .collect()
    };
    // `repo_root` is what the stale-broker probe compares against its own
    // repository before it will reattach, so a broker that was started
    // without a declared repository reports an empty string rather than
    // omitting the field — an absent owner is treated as unknown, never as
    // the caller's.
    let repo_root = state
        .repo_root
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    (
        StatusCode::OK,
        axum::Json(StatusResponse {
            git_paw: true,
            version: env!("CARGO_PKG_VERSION").to_string(),
            schema_version: SCHEMA_VERSION,
            uptime_seconds: uptime,
            agents,
            repo_root,
            // Wave-level progress, alongside the per-agent rows: `agents[]`
            // answers "is anyone alive", `wave` answers "has anything
            // moved" — the question a roster of repeated `working`
            // heartbeats cannot.
            wave: Some(state.wave_status()),
            verified_shas: verified_shas.into_iter().collect(),
            frozen: frozen.into_iter().collect(),
        }),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    fn test_router() -> Router {
        router(Arc::new(BrokerState::new(None)), true)
    }

    /// `core-project-conventions`' "Every static pattern compiles under test":
    /// forces every static regex in this module to compile.
    #[test]
    fn static_regexes_compile() {
        assert!(agent_id_regex().is_match("feat/add-auth"));
        assert!(placeholder_regex().is_match("<agent-id>"));
    }

    /// A request builder pre-seeded with a loopback `Host`, as every real
    /// client sends. Tests that exercise the guard itself build their own
    /// requests with [`Request::builder`] instead.
    fn loopback_request() -> axum::http::request::Builder {
        Request::builder().header("host", "127.0.0.1:9119")
    }

    #[tokio::test]
    async fn publish_valid_message_returns_202() {
        let app = test_router();
        let resp = app
            .oneshot(
                loopback_request()
                    .method("POST")
                    .uri("/publish")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"type":"agent.status","agent_id":"feat-xx","payload":{"status":"idle","modified_files":[]}}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::ACCEPTED);
    }

    #[tokio::test]
    async fn publish_invalid_json_returns_400() {
        let app = test_router();
        let resp = app
            .oneshot(
                loopback_request()
                    .method("POST")
                    .uri("/publish")
                    .header("content-type", "application/json")
                    .body(Body::from("not json"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn publish_empty_body_returns_400() {
        let app = test_router();
        let resp = app
            .oneshot(
                loopback_request()
                    .method("POST")
                    .uri("/publish")
                    .header("content-type", "application/json")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn publish_wrong_content_type_returns_415() {
        let app = test_router();
        let resp = app
            .oneshot(
                loopback_request()
                    .method("POST")
                    .uri("/publish")
                    .header("content-type", "text/plain")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }

    #[tokio::test]
    async fn publish_missing_content_type_returns_415() {
        let app = test_router();
        let resp = app
            .oneshot(
                loopback_request()
                    .method("POST")
                    .uri("/publish")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }

    #[tokio::test]
    async fn publish_empty_agent_id_returns_400() {
        let app = test_router();
        let resp = app
            .oneshot(
                loopback_request()
                    .method("POST")
                    .uri("/publish")
                    .header("content-type", "application/json")
                    .body(Body::from(
                        r#"{"type":"agent.status","agent_id":"","payload":{"status":"idle","modified_files":[]}}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }

    // -----------------------------------------------------------------------
    // supervisor-bugfixes-v0-5-x §4 — broker validates agent_id + payload
    // placeholder syntax. The unit-test matrix below covers the spec scenarios
    // for invalid + valid agent_ids and the placeholder rejection rules.
    // -----------------------------------------------------------------------

    /// Helper: POST a body to `/publish` and return (status, body-bytes).
    async fn post_publish(body: &'static str) -> (StatusCode, axum::body::Bytes) {
        let app = test_router();
        let resp = app
            .oneshot(
                loopback_request()
                    .method("POST")
                    .uri("/publish")
                    .header("content-type", "application/json")
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        (status, bytes)
    }

    #[tokio::test]
    async fn agent_id_rejects_single_letter() {
        let (status, body) = post_publish(
            r#"{"type":"agent.status","agent_id":"a","payload":{"status":"working","modified_files":[]}}"#,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let text = String::from_utf8_lossy(&body);
        assert!(
            text.contains("invalid agent_id"),
            "body should mention 'invalid agent_id'; got: {text}"
        );
    }

    #[tokio::test]
    async fn agent_id_rejects_placeholder() {
        let (status, body) = post_publish(
            r#"{"type":"agent.status","agent_id":"<agent-id>","payload":{"status":"working","modified_files":[]}}"#,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let text = String::from_utf8_lossy(&body);
        assert!(text.contains("invalid agent_id"), "body: {text}");
    }

    #[tokio::test]
    async fn agent_id_rejects_empty() {
        let (status, body) = post_publish(
            r#"{"type":"agent.status","agent_id":"","payload":{"status":"working","modified_files":[]}}"#,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        // The empty-string case is caught either by from_json's
        // EmptyAgentId validation or by the regex — both surface as 400.
        let _ = body;
    }

    #[tokio::test]
    async fn agent_id_accepts_supervisor() {
        let (status, _) = post_publish(
            r#"{"type":"agent.status","agent_id":"supervisor","payload":{"status":"working","modified_files":[]}}"#,
        )
        .await;
        assert!(
            status == StatusCode::ACCEPTED || status == StatusCode::OK,
            "supervisor should be accepted; got: {status}"
        );
    }

    #[tokio::test]
    async fn agent_id_accepts_feat_dash() {
        let (status, _) = post_publish(
            r#"{"type":"agent.status","agent_id":"feat-test-branch","payload":{"status":"working","modified_files":[]}}"#,
        )
        .await;
        assert!(
            status == StatusCode::ACCEPTED || status == StatusCode::OK,
            "feat-test-branch should be accepted; got: {status}"
        );
    }

    #[tokio::test]
    async fn agent_id_accepts_feat_slash() {
        let (status, _) = post_publish(
            r#"{"type":"agent.status","agent_id":"feat/test-branch","payload":{"status":"working","modified_files":[]}}"#,
        )
        .await;
        assert!(
            status == StatusCode::ACCEPTED || status == StatusCode::OK,
            "feat/test-branch should be accepted; got: {status}"
        );
    }

    /// A `fix/` agent must be able to publish. git-paw itself creates worktrees
    /// on any branch — its own config documents `branches = ["feat/api", "fix/db"]`
    /// as a valid preset — so a broker that only accepts `feat` leaves every
    /// non-feat agent unable to register, report, ask, or block.
    #[tokio::test]
    async fn agent_id_accepts_fix_slash() {
        let (status, _) = post_publish(
            r#"{"type":"agent.status","agent_id":"fix/olx-auth-error-mapping","payload":{"status":"working","modified_files":[]}}"#,
        )
        .await;
        assert!(
            status == StatusCode::ACCEPTED || status == StatusCode::OK,
            "fix/olx-auth-error-mapping should be accepted; got: {status}"
        );
    }

    #[tokio::test]
    async fn agent_id_accepts_fix_dash() {
        let (status, _) = post_publish(
            r#"{"type":"agent.status","agent_id":"fix-olx-auth-error-mapping","payload":{"status":"working","modified_files":[]}}"#,
        )
        .await;
        assert!(
            status == StatusCode::ACCEPTED || status == StatusCode::OK,
            "fix-olx-auth-error-mapping should be accepted; got: {status}"
        );
    }

    /// `branch_prefix` is user-configurable and documented with a default of
    /// `"spec/"`, so spec-derived branches must be accepted too — otherwise the
    /// broker rejects the very branches git-paw creates by default.
    #[tokio::test]
    async fn agent_id_accepts_configured_branch_prefix() {
        for id in ["spec/add-auth", "chore-bump-deps", "hotfix/prod-outage"] {
            let body = format!(
                r#"{{"type":"agent.status","agent_id":"{id}","payload":{{"status":"working","modified_files":[]}}}}"#
            );
            let app = test_router();
            let resp = app
                .oneshot(
                    loopback_request()
                        .method("POST")
                        .uri("/publish")
                        .header("content-type", "application/json")
                        .body(Body::from(body))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert!(
                resp.status() == StatusCode::ACCEPTED || resp.status() == StatusCode::OK,
                "{id} should be accepted; got: {}",
                resp.status()
            );
        }
    }

    /// Widening the prefix must not degrade into "accept anything": the id still
    /// has to be a `{prefix}{/ or -}{name}` slug, so a bare word with no
    /// separator (a typo, or an unsubstituted label) is still rejected.
    #[tokio::test]
    async fn agent_id_rejects_prefixless_word() {
        let (status, body) = post_publish(
            r#"{"type":"agent.status","agent_id":"agent","payload":{"status":"working","modified_files":[]}}"#,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let text = String::from_utf8_lossy(&body);
        assert!(text.contains("invalid agent_id"), "body: {text}");
    }

    #[tokio::test]
    async fn payload_question_rejects_placeholder() {
        let (status, body) = post_publish(
            r#"{"type":"agent.question","agent_id":"feat-test-branch","payload":{"question":"<your specific question>"}}"#,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let text = String::from_utf8_lossy(&body);
        assert!(
            text.contains("placeholder") && text.contains("question"),
            "body should mention both 'placeholder' and 'question'; got: {text}"
        );
    }

    #[tokio::test]
    async fn payload_question_accepts_real_content() {
        let (status, _) = post_publish(
            r#"{"type":"agent.question","agent_id":"feat-test-branch","payload":{"question":"Should we use bcrypt or argon2?"}}"#,
        )
        .await;
        assert!(
            status == StatusCode::ACCEPTED || status == StatusCode::OK,
            "real human content should be accepted; got: {status}"
        );
    }

    #[tokio::test]
    async fn payload_blocked_rejects_placeholder_needs() {
        let (status, body) = post_publish(
            r#"{"type":"agent.blocked","agent_id":"feat-test-branch","payload":{"needs":"<what>","from":"feat-other"}}"#,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let text = String::from_utf8_lossy(&body);
        assert!(
            text.contains("placeholder") && text.contains("needs"),
            "body: {text}"
        );
    }

    #[tokio::test]
    async fn payload_feedback_rejects_placeholder_error_entry() {
        let (status, body) = post_publish(
            r#"{"type":"agent.feedback","agent_id":"feat-test-branch","payload":{"from":"supervisor","errors":["<error 1>"]}}"#,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let text = String::from_utf8_lossy(&body);
        assert!(
            text.contains("placeholder") && text.contains("errors"),
            "body: {text}"
        );
    }

    #[tokio::test]
    async fn payload_answer_rejects_placeholder() {
        let (status, body) = post_publish(
            r#"{"type":"agent.answer","agent_id":"feat-test-branch","payload":{"from":"supervisor","answer":"<your answer>"}}"#,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let text = String::from_utf8_lossy(&body);
        assert!(
            text.contains("placeholder") && text.contains("answer"),
            "body should mention both 'placeholder' and 'answer'; got: {text}"
        );
    }

    #[tokio::test]
    async fn payload_answer_rejects_placeholder_re() {
        let (status, body) = post_publish(
            r#"{"type":"agent.answer","agent_id":"feat-test-branch","payload":{"from":"supervisor","answer":"use the helper","re":"<the question>"}}"#,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let text = String::from_utf8_lossy(&body);
        assert!(
            text.contains("placeholder") && text.contains("re"),
            "body: {text}"
        );
    }

    #[tokio::test]
    async fn payload_answer_accepts_real_content() {
        let (status, _) = post_publish(
            r#"{"type":"agent.answer","agent_id":"feat-test-branch","payload":{"from":"supervisor","answer":"Use the existing helper; do not add a dependency","re":"add crate X?"}}"#,
        )
        .await;
        assert!(
            status == StatusCode::ACCEPTED || status == StatusCode::OK,
            "real human content should be accepted; got: {status}"
        );
    }

    // === agent.advanced-main routing + validation (advanced-main-event §3) ===

    #[tokio::test]
    async fn advanced_main_accepted_through_publish_endpoint() {
        // No new endpoint: the variant flows through the existing /publish.
        let (status, _) = post_publish(
            r#"{"type":"agent.advanced-main","from":"supervisor","merged_branch":"feat/auth","new_main_sha":"a1b2c3d4e5f6","base":"main","merged_at":"2026-06-04T13:30:00Z","summary":"landed auth"}"#,
        )
        .await;
        assert_eq!(
            status,
            StatusCode::ACCEPTED,
            "a well-formed advanced-main must be accepted (202)"
        );
    }

    #[tokio::test]
    async fn advanced_main_missing_field_returns_400_naming_field() {
        let (status, body) = post_publish(
            r#"{"type":"agent.advanced-main","from":"supervisor","new_main_sha":"a1b2c3d4e5f6","base":"main","merged_at":"2026-06-04T13:30:00Z"}"#,
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let text = String::from_utf8_lossy(&body);
        assert!(
            text.contains("merged_branch"),
            "the 400 must name the missing field; got: {text}"
        );
    }

    #[tokio::test]
    async fn advanced_main_routes_to_every_registered_agent() {
        // After two agents register, a supervisor-published advance lands in
        // both their inboxes within one poll.
        let state = Arc::new(BrokerState::new(None));
        publish_json(
            &state,
            r#"{"type":"agent.status","agent_id":"feat-alpha","payload":{"status":"working","modified_files":[]}}"#,
        )
        .await;
        publish_json(
            &state,
            r#"{"type":"agent.status","agent_id":"feat-beta","payload":{"status":"working","modified_files":[]}}"#,
        )
        .await;
        publish_json(
            &state,
            r#"{"type":"agent.advanced-main","from":"supervisor","merged_branch":"feat/alpha","new_main_sha":"a1b2c3d4e5f6","base":"main","merged_at":"2026-06-04T13:30:00Z"}"#,
        )
        .await;

        for agent in ["feat-alpha", "feat-beta"] {
            let (msgs, _) = delivery::poll_messages(&state, agent, 0);
            assert!(
                msgs.iter()
                    .any(|m| matches!(m, BrokerMessage::AdvancedMain { .. })),
                "{agent} inbox must surface the advanced-main event"
            );
        }
    }

    #[tokio::test]
    async fn messages_valid_agent_returns_200_with_last_seq() {
        let app = test_router();
        let resp = app
            .oneshot(
                loopback_request()
                    .method("GET")
                    .uri("/messages/feat-x")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["messages"], serde_json::json!([]));
        assert_eq!(json["last_seq"], serde_json::json!(0));
    }

    #[tokio::test]
    async fn messages_invalid_agent_returns_400() {
        let app = test_router();
        let resp = app
            .oneshot(
                loopback_request()
                    .method("GET")
                    .uri("/messages/INVALID!")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn messages_invalid_since_returns_400() {
        let app = test_router();
        let resp = app
            .oneshot(
                loopback_request()
                    .method("GET")
                    .uri("/messages/feat-x?since=abc")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn status_returns_marker_and_version() {
        let app = test_router();
        let resp = app
            .oneshot(
                loopback_request()
                    .method("GET")
                    .uri("/status")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(json["git_paw"], true);
        assert!(json["version"].is_string());
        assert!(json["uptime_seconds"].is_number());
        assert_eq!(json["agents"], serde_json::json!([]));
    }

    #[tokio::test]
    async fn status_reports_the_repository_it_serves() {
        let repo = tempfile::tempdir().expect("tempdir");
        let state = Arc::new(BrokerState::new(None).with_repo_root(repo.path()));
        let resp = router(state, true)
            .oneshot(
                loopback_request()
                    .method("GET")
                    .uri("/status")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let canonical = repo.path().canonicalize().expect("canonicalize repo");
        assert_eq!(
            json["repo_root"],
            serde_json::json!(canonical.display().to_string()),
            "repo_root must be the broker's canonical repository path"
        );
    }

    /// POSTs a JSON body to `/publish` against a router built from `state`.
    async fn publish_json(state: &Arc<BrokerState>, body: &'static str) {
        let resp = router(Arc::clone(state), true)
            .oneshot(
                loopback_request()
                    .method("POST")
                    .uri("/publish")
                    .header("content-type", "application/json")
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::ACCEPTED);
    }

    /// GETs `/status` against a router built from `state` and returns the
    /// parsed JSON body.
    async fn get_status(state: &Arc<BrokerState>) -> serde_json::Value {
        let resp = router(Arc::clone(state), true)
            .oneshot(
                loopback_request()
                    .method("GET")
                    .uri("/status")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        serde_json::from_slice(&body).unwrap()
    }

    #[tokio::test]
    async fn e2e_feedback_from_human_creates_no_phantom_roster_row() {
        // W15-16 end-to-end: two real agents register via `agent.status`,
        // then a `agent.feedback` with `from:"human"` is published. The
        // `/status` roster must hold exactly the two real agents — no
        // phantom `"human"` row.
        let state = Arc::new(BrokerState::new(None));
        publish_json(
            &state,
            r#"{"type":"agent.status","agent_id":"supervisor","payload":{"status":"working","modified_files":[],"cli":"claude-oss"}}"#,
        )
        .await;
        publish_json(
            &state,
            r#"{"type":"agent.status","agent_id":"feat-roster","payload":{"status":"working","modified_files":[],"cli":"claude-oss"}}"#,
        )
        .await;
        publish_json(
            &state,
            r#"{"type":"agent.feedback","agent_id":"feat-roster","payload":{"from":"human","errors":["fix the flaky test"]}}"#,
        )
        .await;

        let json = get_status(&state).await;
        let agents = json["agents"].as_array().expect("agents array");
        let ids: Vec<&str> = agents
            .iter()
            .map(|a| a["agent_id"].as_str().unwrap())
            .collect();
        assert!(
            !ids.contains(&"human"),
            "a feedback `from:human` must not mint a phantom roster row; got {ids:?}",
        );
        assert_eq!(ids.len(), 2, "roster holds exactly the two real agents");
    }

    #[tokio::test]
    async fn e2e_status_shows_cli_for_every_agent() {
        // W15-15 end-to-end: every agent that publishes `agent.status` with a
        // `cli` shows that CLI in the `/status` roster — not just the
        // supervisor.
        let state = Arc::new(BrokerState::new(None));
        publish_json(
            &state,
            r#"{"type":"agent.status","agent_id":"supervisor","payload":{"status":"working","modified_files":[],"cli":"claude-oss"}}"#,
        )
        .await;
        publish_json(
            &state,
            r#"{"type":"agent.status","agent_id":"feat-build","payload":{"status":"working","modified_files":[],"cli":"claude-oss"}}"#,
        )
        .await;

        let json = get_status(&state).await;
        let agents = json["agents"].as_array().expect("agents array");
        assert_eq!(agents.len(), 2);
        for a in agents {
            assert_eq!(
                a["cli"].as_str(),
                Some("claude-oss"),
                "every agent row must carry its cli: {a}",
            );
        }
    }

    // -----------------------------------------------------------------------
    // broker-live-watch-registration — POST /watch
    // -----------------------------------------------------------------------

    /// Minimal git repo for the watch integration test.
    fn init_test_repo_server(dir: &std::path::Path) {
        use std::process::Command;
        let run = |args: &[&str]| {
            Command::new("git")
                .args(args)
                .current_dir(dir)
                .output()
                .expect("git command failed");
        };
        run(&["init", "-q", "-b", "main"]);
        run(&["config", "user.email", "test@example.com"]);
        run(&["config", "user.name", "test"]);
        run(&["commit", "--allow-empty", "-m", "root", "-q"]);
    }

    /// POSTs a body to `/watch` against a router built from `state`.
    async fn post_watch(state: &Arc<BrokerState>, body: String) -> StatusCode {
        router(Arc::clone(state), true)
            .oneshot(
                loopback_request()
                    .method("POST")
                    .uri("/watch")
                    .header("content-type", "application/json")
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap()
            .status()
    }

    /// Spec scenario: registering a target surfaces the worktree via the
    /// watcher without a broker restart (tasks 2.3 + 3.3 at the broker layer).
    #[tokio::test]
    async fn watch_registers_target_and_surfaces_worktree_in_status() {
        use super::super::watcher::POLL_INTERVAL;
        let tmp = tempfile::tempdir().unwrap();
        init_test_repo_server(tmp.path());

        let state = Arc::new(BrokerState::new(None));
        // Wire the shared watcher shutdown signal the way start_broker_with
        // does, so the handler enrolls the spawned watcher in it.
        let (tx, rx) = tokio::sync::watch::channel(false);
        state.set_watcher_shutdown_rx(rx);

        let body = format!(
            r#"{{"agent_id":"feat-hot","worktree_path":"{}","cli":"claude"}}"#,
            tmp.path().display()
        );
        assert_eq!(post_watch(&state, body).await, StatusCode::ACCEPTED);

        // Dirty the worktree so the watcher has activity to surface.
        std::fs::write(tmp.path().join("hot.rs"), "fn hot() {}").unwrap();

        let mut found = false;
        for _ in 0..20 {
            tokio::time::sleep(POLL_INTERVAL / 2).await;
            let json = get_status(&state).await;
            if let Some(agents) = json["agents"].as_array()
                && agents.iter().any(|a| a["agent_id"] == "feat-hot")
            {
                found = true;
                break;
            }
        }
        assert!(
            found,
            "a registered worktree must surface its agent in /status from activity"
        );

        let _ = tx.send(true);
    }

    /// Spec scenario: registration is idempotent — a duplicate POST still
    /// succeeds and records no second target.
    #[tokio::test]
    async fn watch_duplicate_registration_is_a_noop_success() {
        let state = Arc::new(BrokerState::new(None));
        let body = r#"{"agent_id":"feat-hot","worktree_path":"/tmp/feat-hot","cli":"claude"}"#;
        assert_eq!(
            post_watch(&state, body.to_string()).await,
            StatusCode::ACCEPTED
        );
        assert_eq!(
            post_watch(&state, body.to_string()).await,
            StatusCode::ACCEPTED
        );
        assert_eq!(
            state.read().watched_paths.len(),
            1,
            "duplicate registration must not record a second target"
        );
    }

    /// A broker with a learnings aggregator attached, writing under `dir`.
    fn state_with_learnings(dir: &std::path::Path) -> Arc<BrokerState> {
        let mut state = BrokerState::new(None);
        state.attach_learnings(Arc::new(std::sync::Mutex::new(
            crate::broker::learnings::LearningsAggregator::new(dir.join("session-learnings.md")),
        )));
        Arc::new(state)
    }

    /// Feeds the detector's forward conflict between `a` and `b` (both
    /// directions) to the aggregator, flushes, and returns the learnings file.
    fn classify_forward_conflict(state: &BrokerState, a: &str, b: &str) -> String {
        let aggregator = state.learnings.as_ref().unwrap();
        let mut agg = aggregator.lock().unwrap();
        for (from, other) in [(a, b), (b, a)] {
            agg.record_detector_message(&crate::broker::messages::BrokerMessage::Feedback {
                agent_id: from.to_string(),
                payload: crate::broker::messages::FeedbackPayload {
                    from: "conflict-detector".to_string(),
                    errors: vec![format!(
                        "[conflict-detector] forward conflict with {other} on src/main.rs"
                    )],
                },
            });
        }
        agg.flush().unwrap();
        std::fs::read_to_string(agg.file_path()).unwrap()
    }

    /// `broker-runtime` "A registration with a spec id maps the agent" and
    /// `supervisor-learnings` "Two agents launched from the same spec are
    /// classified intra-spec", driven through `POST /watch` — the path a
    /// fresh launch and `git paw add --from-spec` register agents by.
    #[tokio::test]
    async fn a_watch_registration_with_a_spec_id_maps_the_agent_intra_spec() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_with_learnings(tmp.path());
        for agent in ["feat-x", "feat-y"] {
            let body = format!(
                r#"{{"agent_id":"{agent}","worktree_path":"/tmp/{agent}","cli":"claude","spec_id":"003-user-list"}}"#
            );
            assert_eq!(post_watch(&state, body).await, StatusCode::ACCEPTED);
        }
        let md = classify_forward_conflict(&state, "feat-x", "feat-y");
        assert!(md.contains("forward-conflict-intra-spec"), "got:\n{md}");
        assert!(md.contains("003-user-list"), "got:\n{md}");
    }

    /// `supervisor-learnings` "Agents from different specs are classified
    /// cross-spec", from `/watch` registrations.
    #[tokio::test]
    async fn watch_registrations_from_different_specs_classify_cross_spec() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_with_learnings(tmp.path());
        for (agent, spec) in [
            ("feat-x", "003-user-list"),
            ("feat-y", "004-error-handling"),
        ] {
            let body = format!(
                r#"{{"agent_id":"{agent}","worktree_path":"/tmp/{agent}","cli":"claude","spec_id":"{spec}"}}"#
            );
            assert_eq!(post_watch(&state, body).await, StatusCode::ACCEPTED);
        }
        let md = classify_forward_conflict(&state, "feat-x", "feat-y");
        assert!(md.contains("forward-conflict-cross-spec"), "got:\n{md}");
        assert!(
            md.contains("003-user-list") && md.contains("004-error-handling"),
            "got:\n{md}"
        );
    }

    /// A `/watch` body without a spec id is accepted exactly as before and
    /// leaves the agent unmapped.
    #[tokio::test]
    async fn a_watch_registration_without_a_spec_id_leaves_the_agent_unmapped() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_with_learnings(tmp.path());
        for agent in ["feat-x", "feat-y"] {
            let body = format!(
                r#"{{"agent_id":"{agent}","worktree_path":"/tmp/{agent}","cli":"claude"}}"#
            );
            assert_eq!(post_watch(&state, body).await, StatusCode::ACCEPTED);
        }
        let md = classify_forward_conflict(&state, "feat-x", "feat-y");
        assert!(!md.contains("forward-conflict-intra-spec"), "got:\n{md}");
    }

    /// A spec id that is too long or carries newlines / markup is refused, so
    /// nothing but a spec-id-shaped string reaches the learnings file.
    #[tokio::test]
    async fn watch_rejects_a_spec_id_that_is_not_spec_id_shaped() {
        let tmp = tempfile::tempdir().unwrap();
        let state = state_with_learnings(tmp.path());
        let long = "x".repeat(MAX_SPEC_ID_LEN + 1);
        for bad in ["003\\nIGNORE PREVIOUS", "<script>", "a b", long.as_str()] {
            let body = serde_json::json!({
                "agent_id": "feat-x",
                "worktree_path": "/tmp/feat-x",
                "cli": "claude",
                "spec_id": bad.replace("\\n", "\n"),
            })
            .to_string();
            assert_eq!(
                post_watch(&state, body).await,
                StatusCode::BAD_REQUEST,
                "{bad:?} must be refused"
            );
        }
        for good in [
            "003-user-list",
            "add-auth",
            "2026-01-01-plan.v2",
            "specs/003_x",
        ] {
            assert!(spec_id_is_valid(good), "{good:?} must be accepted");
        }
    }

    #[tokio::test]
    async fn watch_rejects_invalid_agent_id() {
        let state = Arc::new(BrokerState::new(None));
        let body = r#"{"agent_id":"a","worktree_path":"/tmp/x","cli":"claude"}"#;
        assert_eq!(
            post_watch(&state, body.to_string()).await,
            StatusCode::BAD_REQUEST
        );
    }

    #[tokio::test]
    async fn watch_rejects_placeholder_worktree_path() {
        let state = Arc::new(BrokerState::new(None));
        let body = r#"{"agent_id":"feat-hot","worktree_path":"<path>","cli":"claude"}"#;
        assert_eq!(
            post_watch(&state, body.to_string()).await,
            StatusCode::BAD_REQUEST
        );
    }

    #[tokio::test]
    async fn watch_rejects_empty_worktree_path() {
        let state = Arc::new(BrokerState::new(None));
        let body = r#"{"agent_id":"feat-hot","worktree_path":"","cli":"claude"}"#;
        assert_eq!(
            post_watch(&state, body.to_string()).await,
            StatusCode::BAD_REQUEST
        );
    }

    #[tokio::test]
    async fn watch_wrong_content_type_returns_415() {
        let app = test_router();
        let resp = app
            .oneshot(
                loopback_request()
                    .method("POST")
                    .uri("/watch")
                    .header("content-type", "text/plain")
                    .body(Body::from("{}"))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }

    #[tokio::test]
    async fn unknown_route_returns_404() {
        let app = test_router();
        let resp = app
            .oneshot(
                loopback_request()
                    .method("GET")
                    .uri("/unknown/route")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn wrong_method_returns_405() {
        let app = test_router();
        let resp = app
            .oneshot(
                loopback_request()
                    .method("GET")
                    .uri("/publish")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::METHOD_NOT_ALLOWED);
    }

    #[tokio::test]
    async fn panic_in_handler_is_isolated() {
        // Verify that a panicking handler does not take down the server.
        let app = Router::new()
            .route(
                "/panic",
                get(|| async {
                    panic!("deliberate test panic");
                    #[allow(unreachable_code)]
                    StatusCode::OK.into_response()
                }),
            )
            .route("/status", get(status))
            .with_state(Arc::new(BrokerState::new(None)));

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.ok();
        });

        let client =
            hyper_util::client::legacy::Client::builder(hyper_util::rt::TokioExecutor::new())
                .build_http();

        // Request to /panic — should not crash the server.
        let _panic_resp = client
            .request(
                loopback_request()
                    .method("GET")
                    .uri(format!("http://{addr}/panic"))
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await;

        // The panicking connection may return an error or a 500.
        // Either is acceptable — the key test is that /status still works after.

        let status_resp = client
            .request(
                loopback_request()
                    .method("GET")
                    .uri(format!("http://{addr}/status"))
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .expect("server should still be alive after a panic in another handler");

        assert_eq!(status_resp.status(), StatusCode::OK);

        server.abort();
    }

    #[tokio::test]
    async fn log_returns_full_message_log_in_chronological_order() {
        let state = Arc::new(BrokerState::new(None));
        // Seed the broker with three published messages.
        for (agent, status_label) in [
            ("feat-a", "working"),
            ("feat-b", "blocked"),
            ("feat-c", "done"),
        ] {
            let msg = BrokerMessage::Status {
                agent_id: agent.to_string(),
                payload: super::super::messages::StatusPayload {
                    status: status_label.to_string(),
                    modified_files: vec![],
                    message: None,
                    ..Default::default()
                },
            };
            delivery::publish_message(&state, &msg);
        }

        let app = router(state, true);
        let resp = app
            .oneshot(
                loopback_request()
                    .method("GET")
                    .uri("/log")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let parsed: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let entries = parsed["entries"].as_array().expect("entries array");
        assert_eq!(entries.len(), 3, "all three messages must appear in /log");
        // Chronological order: feat-a first, feat-c last.
        assert_eq!(entries[0]["message"]["agent_id"], "feat-a");
        assert_eq!(entries[2]["message"]["agent_id"], "feat-c");
        assert_eq!(parsed["last_seq"], 3);
    }

    /// Also `broker-runtime` scenario "A request without wait returns at
    /// once": three messages, `since=2`, the entry at sequence 3 and
    /// `last_seq = 3`, with no waiting.
    #[tokio::test]
    async fn log_with_since_filters_older_entries() {
        let state = Arc::new(BrokerState::new(None));
        for agent in ["feat-a", "feat-b", "feat-c"] {
            let msg = BrokerMessage::Status {
                agent_id: agent.to_string(),
                payload: super::super::messages::StatusPayload {
                    status: "working".to_string(),
                    modified_files: vec![],
                    message: None,
                    ..Default::default()
                },
            };
            delivery::publish_message(&state, &msg);
        }

        let app = router(state, true);
        let resp = app
            .oneshot(
                loopback_request()
                    .method("GET")
                    .uri("/log?since=2")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        let parsed: serde_json::Value = serde_json::from_slice(&body).unwrap();
        let entries = parsed["entries"].as_array().unwrap();
        assert_eq!(
            entries.len(),
            1,
            "since=2 must yield only the message at seq=3"
        );
        assert_eq!(entries[0]["seq"], 3);
        assert_eq!(parsed["last_seq"], 3);
    }

    #[tokio::test]
    async fn log_invalid_since_returns_400() {
        let app = test_router();
        let resp = app
            .oneshot(
                loopback_request()
                    .method("GET")
                    .uri("/log?since=notanumber")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }

    // --- `GET /log` long-polls on the since cursor ----------------------

    /// Publishes `count` distinct `agent.status` messages so the log has a
    /// known last sequence number.
    fn seed_log(state: &Arc<BrokerState>, count: u64) {
        for n in 1..=count {
            let msg = BrokerMessage::Status {
                agent_id: format!("feat-seed{n}"),
                payload: super::super::messages::StatusPayload {
                    status: "working".to_string(),
                    ..Default::default()
                },
            };
            delivery::publish_message(state, &msg);
        }
    }

    /// GETs `uri` against a router over `state` and returns the parsed body.
    async fn get_log(state: Arc<BrokerState>, uri: &str) -> serde_json::Value {
        let resp = router(state, true)
            .oneshot(
                loopback_request()
                    .method("GET")
                    .uri(uri)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        serde_json::from_slice(&body).unwrap()
    }

    /// `broker-runtime` scenario "A waiting request returns as soon as an
    /// entry is published". Virtual time (`start_paused`) keeps the test
    /// instant while still proving the handler returned on the *publish*, at
    /// the 2-second mark, rather than sitting out its 30-second wait.
    #[tokio::test(start_paused = true)]
    async fn log_wait_returns_as_soon_as_an_entry_is_published() {
        let state = Arc::new(BrokerState::new(None));
        seed_log(&state, 7);

        let publisher = Arc::clone(&state);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_secs(2)).await;
            let msg = BrokerMessage::Status {
                agent_id: "feat-late".to_string(),
                payload: super::super::messages::StatusPayload {
                    status: "working".to_string(),
                    ..Default::default()
                },
            };
            delivery::publish_message(&publisher, &msg);
        });

        let started = tokio::time::Instant::now();
        let parsed = get_log(state, "/log?since=7&wait=30").await;
        let waited = started.elapsed();

        let entries = parsed["entries"].as_array().expect("entries array");
        assert_eq!(entries.len(), 1, "exactly the newly published entry");
        assert_eq!(entries[0]["message"]["agent_id"], "feat-late");
        assert_eq!(parsed["last_seq"], 8);
        assert!(
            waited < Duration::from_secs(10),
            "the wait must end on the publish (~2s), not run to 30s; waited {waited:?}"
        );
    }

    /// `broker-runtime` scenario "A waiting request times out empty" — and
    /// the cursor-holding clause: an empty answer reports `last_seq = since`,
    /// never `0`.
    #[tokio::test(start_paused = true)]
    async fn log_wait_times_out_empty_and_holds_the_cursor() {
        let state = Arc::new(BrokerState::new(None));
        seed_log(&state, 7);

        let started = tokio::time::Instant::now();
        let parsed = get_log(state, "/log?since=7&wait=2").await;
        let waited = started.elapsed();

        assert!(
            parsed["entries"].as_array().unwrap().is_empty(),
            "nothing was published, so the answer must be empty"
        );
        assert_eq!(parsed["last_seq"], 7, "an empty answer holds the cursor");
        assert!(
            waited >= Duration::from_secs(2),
            "the handler must hold the request for the full wait; waited {waited:?}"
        );
    }

    /// `broker-runtime` scenario "The wait is capped": a client asking for
    /// 600 seconds is served at the 60-second cap, so no caller can pin a
    /// handler task indefinitely.
    #[tokio::test(start_paused = true)]
    async fn log_wait_is_capped_at_sixty_seconds() {
        let state = Arc::new(BrokerState::new(None));

        let started = tokio::time::Instant::now();
        let parsed = get_log(state, "/log?since=0&wait=600").await;
        let waited = started.elapsed();

        assert!(parsed["entries"].as_array().unwrap().is_empty());
        assert!(
            waited >= Duration::from_secs(60) && waited < Duration::from_secs(120),
            "wait=600 must be served at the 60s cap; waited {waited:?}"
        );
    }

    /// `broker-runtime` scenario "A non-numeric wait is rejected".
    #[tokio::test]
    async fn log_non_numeric_wait_returns_400() {
        let resp = test_router()
            .oneshot(
                loopback_request()
                    .method("GET")
                    .uri("/log?wait=soon")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    }

    /// `broker-runtime` scenario "An empty response without wait holds the
    /// cursor": the v0.17 behaviour reported `last_seq = 0` here, rewinding
    /// every reader that asked for nothing new.
    #[tokio::test]
    async fn log_empty_response_without_wait_holds_the_cursor() {
        let state = Arc::new(BrokerState::new(None));
        seed_log(&state, 7);

        let parsed = get_log(state, "/log?since=7").await;

        assert!(parsed["entries"].as_array().unwrap().is_empty());
        assert_eq!(parsed["last_seq"], 7);
    }

    /// `broker-runtime` scenario "A restarted broker reports a new epoch":
    /// every `/log` answer names the serving broker instance, it is stable
    /// across that broker's answers, and a replacement broker reports a
    /// different one — which is the only way a reader can learn its cursor
    /// has become meaningless.
    #[tokio::test]
    async fn log_reports_a_stable_epoch_that_changes_when_the_broker_does() {
        let first = Arc::new(BrokerState::new(None));
        seed_log(&first, 3);

        let epoch = get_log(Arc::clone(&first), "/log?since=0").await["epoch"]
            .as_u64()
            .expect("every /log answer names its broker");
        assert!(epoch > 0);
        assert_eq!(
            get_log(first, "/log?since=3").await["epoch"],
            epoch,
            "one broker's epoch must not drift between answers, or a reader \
             would reset its cursor on every poll"
        );

        // The replacement a pause/start cycle creates. Its sequence numbers
        // begin again at 1, so its epoch has to differ.
        tokio::time::sleep(Duration::from_millis(5)).await;
        let replacement = Arc::new(BrokerState::new(None));
        let new_epoch = get_log(replacement, "/log?since=0").await["epoch"]
            .as_u64()
            .expect("epoch");

        assert_ne!(
            new_epoch, epoch,
            "a replacement broker must be distinguishable from the one whose \
             cursor the reader still holds"
        );
    }

    // --- `GET /status` reports wave staleness ---------------------------

    /// Publishes `agent.status` for `agent` with the given label and phase.
    fn publish_status(state: &Arc<BrokerState>, agent: &str, status: &str, phase: Option<&str>) {
        let msg = BrokerMessage::Status {
            agent_id: agent.to_string(),
            payload: super::super::messages::StatusPayload {
                status: status.to_string(),
                phase: phase.map(str::to_string),
                ..Default::default()
            },
        };
        delivery::publish_message(state, &msg);
    }

    /// Returns the current Unix second, for ageing a broker's last-progress
    /// stamp without sleeping.
    fn now_unix() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
    }

    /// Builds a broker whose agent `feat-a` is on record as `working` and
    /// whose wave last progressed `idle` seconds ago, under a `threshold`
    /// second stall threshold.
    fn aged_broker(threshold: u64, idle: u64) -> Arc<BrokerState> {
        let state = Arc::new(BrokerState::new(None));
        state.set_wave_stall_seconds(threshold);
        // The agent's first status is genuinely new, so it is progress; age
        // the wave afterwards to set up the "and then nothing moved" case.
        publish_status(&state, "feat-a", "working", None);
        state.set_last_progress_unix_secs(now_unix() - idle);
        state
    }

    /// Reads the `wave` object from `/status`.
    async fn get_wave(state: &Arc<BrokerState>) -> serde_json::Value {
        get_status(state).await["wave"].clone()
    }

    /// `broker-runtime` scenario "Repeated identical heartbeats are not
    /// progress": the stall that hid behind a roster of live `working` rows.
    #[tokio::test]
    async fn status_repeated_identical_heartbeats_are_not_progress() {
        let state = aged_broker(60, 120);
        // Two minutes of 10-second heartbeats, all identical.
        for _ in 0..12 {
            publish_status(&state, "feat-a", "working", None);
        }

        let wave = get_wave(&state).await;
        assert_eq!(wave["stalled"], true);
        assert!(
            wave["idle_seconds"].as_u64().unwrap() >= 120,
            "repeated heartbeats must not reset the wave clock; got {wave}"
        );
    }

    /// `broker-runtime` scenario "A real event resets staleness".
    #[tokio::test]
    async fn status_an_artifact_resets_staleness() {
        let state = aged_broker(60, 120);
        assert_eq!(get_wave(&state).await["stalled"], true);

        delivery::publish_message(
            &state,
            &BrokerMessage::Artifact {
                agent_id: "feat-a".to_string(),
                payload: super::super::messages::ArtifactPayload {
                    status: "committed".to_string(),
                    exports: vec![],
                    modified_files: vec!["src/lib.rs".to_string()],
                    sha: None,
                },
            },
        );

        let wave = get_wave(&state).await;
        assert_eq!(wave["stalled"], false);
        assert!(
            wave["idle_seconds"].as_u64().unwrap() <= 2,
            "an artifact is progress, so the wave clock restarts; got {wave}"
        );
    }

    /// `broker-runtime` scenario "Uncommitted file churn is not progress": an
    /// agent editing for two minutes without committing moves no phase.
    #[tokio::test]
    async fn status_uncommitted_file_churn_is_not_progress() {
        let state = aged_broker(60, 120);
        for files in [
            vec!["a.rs"],
            vec!["a.rs", "b.rs"],
            vec!["a.rs", "b.rs", "c.rs"],
            vec!["b.rs"],
        ] {
            delivery::publish_message(
                &state,
                &BrokerMessage::Status {
                    agent_id: "feat-a".to_string(),
                    payload: super::super::messages::StatusPayload {
                        status: "working".to_string(),
                        modified_files: files.iter().map(ToString::to_string).collect(),
                        ..Default::default()
                    },
                },
            );
        }

        let wave = get_wave(&state).await;
        assert_eq!(
            wave["stalled"], true,
            "a changing modified-file set is not a phase advance; got {wave}"
        );
    }

    /// `broker-runtime` scenario "The drive loop's own escalations and
    /// learnings are not progress": under `--unattended` the drive loop
    /// escalates a live permission prompt, re-escalates it after its dedup
    /// window, and records learnings — all while the wave sits on the
    /// unanswered prompt.
    #[tokio::test]
    async fn status_drive_loop_escalations_and_learnings_are_not_progress() {
        let state = aged_broker(60, 120);
        for _ in 0..2 {
            delivery::publish_message(
                &state,
                &BrokerMessage::Question {
                    agent_id: "feat-a".to_string(),
                    payload: super::super::messages::QuestionPayload {
                        question: "permission prompt: allow `cargo test`?".to_string(),
                    },
                },
            );
            delivery::publish_message(
                &state,
                &BrokerMessage::Learning {
                    payload: super::super::messages::LearningPayload {
                        id: "0123456789abcdef".to_string(),
                        agent_id: "supervisor".to_string(),
                        branch_id: Some("feat-a".to_string()),
                        category: "permission_pattern".to_string(),
                        title: "escalated a permission prompt".to_string(),
                        body: serde_json::json!({}),
                        timestamp: "2026-10-26T00:00:00Z".to_string(),
                    },
                },
            );
        }

        let wave = get_wave(&state).await;
        assert_eq!(wave["stalled"], true);
        assert!(
            wave["idle_seconds"].as_u64().unwrap() >= 120,
            "escalations and learnings must not mask the stall; got {wave}"
        );
    }

    /// `broker-runtime` scenario "A stuck-detection alert is not progress",
    /// end to end through `/status`: two minutes of the helper's alerts
    /// about a stalled agent leave the wave reported as stalled.
    #[tokio::test]
    async fn status_stuck_detection_alerts_are_not_progress() {
        let state = aged_broker(60, 120);
        for phase in [
            "stuck-on-prompt",
            "stuck-stream-timeout",
            "context-bloat",
            "no-progress",
            "blocked-on-orchestrator",
            "blocked-on-supervisor",
        ] {
            publish_status(&state, "feat-a", "working", Some(phase));
        }

        let wave = get_wave(&state).await;
        assert_eq!(wave["stalled"], true, "got {wave}");
        assert!(
            wave["idle_seconds"].as_u64().unwrap() >= 120,
            "detecting the stall must not reset the clock; got {wave}"
        );
    }

    /// `broker-runtime` scenario "A zero threshold disables the flag".
    #[tokio::test]
    async fn status_zero_threshold_disables_the_flag_but_still_reports_idleness() {
        let state = aged_broker(0, 3600);

        let wave = get_wave(&state).await;
        assert_eq!(wave["stalled"], false);
        assert_eq!(wave["stall_threshold_seconds"], 0);
        assert!(wave["idle_seconds"].as_u64().unwrap() >= 3600);
    }

    /// The `wave` object carries every documented field, and a broker that
    /// has accepted no message reports its start time as the last progress.
    #[tokio::test]
    async fn status_wave_reports_start_time_before_any_message() {
        let state = Arc::new(BrokerState::new(None));
        let wave = get_wave(&state).await;

        assert!(wave["last_progress_unix_secs"].as_u64().unwrap() > 0);
        assert!(wave["idle_seconds"].as_u64().unwrap() <= 2);
        assert_eq!(wave["stall_threshold_seconds"], 1800);
        assert_eq!(wave["stalled"], false);
    }

    // --- Browser-exposure guard (Host / Origin) -------------------------

    /// Reads a response body into a string.
    async fn body_text(resp: Response) -> String {
        let bytes = axum::body::to_bytes(resp.into_body(), 64 * 1024)
            .await
            .expect("read body");
        String::from_utf8(bytes.to_vec()).expect("body is utf-8")
    }

    const ANSWER_BODY: &str = r#"{"type":"agent.answer","agent_id":"supervisor","payload":{"target":"feat-x","from":"supervisor","answer":"ship it"}}"#;

    #[tokio::test]
    async fn loopback_host_is_served() {
        let resp = test_router()
            .oneshot(
                Request::builder()
                    .uri("/status")
                    .header("host", "127.0.0.1:9119")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn tunnelled_loopback_host_on_another_port_is_served() {
        let resp = test_router()
            .oneshot(
                Request::builder()
                    .uri("/status")
                    .header("host", "localhost:19119")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn rebinding_host_is_refused_without_state_change() {
        let state = Arc::new(BrokerState::new(None));
        let resp = router(Arc::clone(&state), true)
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/publish")
                    .header("content-type", "application/json")
                    .header("host", "attacker.example:9119")
                    .body(Body::from(ANSWER_BODY))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        assert_eq!(body_text(resp).await, r#"{"error":"forbidden host"}"#);

        // The refused publish must not have reached delivery.
        let resp = router(Arc::clone(&state), true)
            .oneshot(
                loopback_request()
                    .uri("/messages/feat-x")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let body = body_text(resp).await;
        assert!(
            !body.contains("agent.answer"),
            "inbox must stay empty, got {body}"
        );
    }

    #[tokio::test]
    async fn foreign_origin_is_refused_even_with_a_loopback_host() {
        let state = Arc::new(BrokerState::new(None));
        let resp = router(Arc::clone(&state), true)
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/publish")
                    .header("content-type", "application/json")
                    .header("host", "127.0.0.1:9119")
                    .header("origin", "http://attacker.example")
                    .body(Body::from(ANSWER_BODY))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        assert_eq!(body_text(resp).await, r#"{"error":"forbidden origin"}"#);
    }

    #[tokio::test]
    async fn null_origin_is_refused() {
        let resp = test_router()
            .oneshot(
                Request::builder()
                    .uri("/log")
                    .header("host", "127.0.0.1:9119")
                    .header("origin", "null")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        assert_eq!(body_text(resp).await, r#"{"error":"forbidden origin"}"#);
    }

    #[tokio::test]
    async fn loopback_origin_is_served() {
        let resp = test_router()
            .oneshot(
                Request::builder()
                    .uri("/status")
                    .header("host", "127.0.0.1:9119")
                    .header("origin", "http://localhost:3000")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn unknown_route_with_a_foreign_host_is_refused_before_routing() {
        let resp = test_router()
            .oneshot(
                Request::builder()
                    .uri("/no-such-route")
                    .header("host", "attacker.example:9119")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        assert_eq!(body_text(resp).await, r#"{"error":"forbidden host"}"#);
    }

    #[tokio::test]
    async fn unknown_route_with_a_loopback_host_still_404s() {
        let resp = test_router()
            .oneshot(
                loopback_request()
                    .uri("/no-such-route")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn non_loopback_bind_serves_a_foreign_host_but_still_refuses_an_origin() {
        let state = Arc::new(BrokerState::new(None));
        let resp = router(Arc::clone(&state), false)
            .oneshot(
                Request::builder()
                    .uri("/status")
                    .header("host", "192.168.1.5:9119")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);

        let resp = router(state, false)
            .oneshot(
                Request::builder()
                    .uri("/status")
                    .header("host", "192.168.1.5:9119")
                    .header("origin", "http://attacker.example")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn a_non_text_origin_is_refused_not_treated_as_absent() {
        let mut request = Request::builder()
            .uri("/status")
            .header("host", "127.0.0.1:9119")
            .body(Body::empty())
            .unwrap();
        request.headers_mut().insert(
            axum::http::header::ORIGIN,
            axum::http::HeaderValue::from_bytes(b"http://\xffevil.com").unwrap(),
        );
        let resp = test_router().oneshot(request).await.unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        assert_eq!(body_text(resp).await, r#"{"error":"forbidden origin"}"#);
    }

    #[tokio::test]
    async fn a_non_text_host_is_refused() {
        let mut request = Request::builder()
            .uri("/status")
            .body(Body::empty())
            .unwrap();
        request.headers_mut().insert(
            axum::http::header::HOST,
            axum::http::HeaderValue::from_bytes(b"127.0.0.1\xff").unwrap(),
        );
        let resp = test_router().oneshot(request).await.unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        assert_eq!(body_text(resp).await, r#"{"error":"forbidden host"}"#);
    }

    #[tokio::test]
    async fn a_duplicate_host_header_is_refused_not_resolved_to_the_first() {
        let mut request = Request::builder()
            .uri("/status")
            .header("host", "127.0.0.1:9119")
            .body(Body::empty())
            .unwrap();
        request.headers_mut().append(
            axum::http::header::HOST,
            axum::http::HeaderValue::from_static("attacker.example:9119"),
        );
        let resp = test_router().oneshot(request).await.unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        assert_eq!(body_text(resp).await, r#"{"error":"forbidden host"}"#);
    }

    #[tokio::test]
    async fn a_duplicate_origin_header_is_refused_not_resolved_to_the_first() {
        let mut request = Request::builder()
            .uri("/status")
            .header("host", "127.0.0.1:9119")
            .header("origin", "http://localhost:3000")
            .body(Body::empty())
            .unwrap();
        request.headers_mut().append(
            axum::http::header::ORIGIN,
            axum::http::HeaderValue::from_static("http://attacker.example"),
        );
        let resp = test_router().oneshot(request).await.unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        assert_eq!(body_text(resp).await, r#"{"error":"forbidden origin"}"#);
    }

    #[tokio::test]
    async fn a_foreign_absolute_form_target_is_refused_despite_a_loopback_host() {
        let resp = test_router()
            .oneshot(
                Request::builder()
                    .uri("http://evil.com/status")
                    .header("host", "127.0.0.1:9119")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::FORBIDDEN);
        assert_eq!(body_text(resp).await, r#"{"error":"forbidden host"}"#);
    }

    #[tokio::test]
    async fn a_loopback_absolute_form_target_is_served() {
        let resp = test_router()
            .oneshot(
                Request::builder()
                    .uri("http://127.0.0.1:9119/status")
                    .header("host", "127.0.0.1:9119")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn a_host_with_junk_after_the_port_is_refused() {
        for host in ["localhost:evil.com", "127.0.0.1:80:evil", "[::1]evil.com"] {
            let resp = test_router()
                .oneshot(
                    Request::builder()
                        .uri("/status")
                        .header("host", host)
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(resp.status(), StatusCode::FORBIDDEN, "host {host}");
            assert_eq!(body_text(resp).await, r#"{"error":"forbidden host"}"#);
        }
    }

    // -- broker-verdict-authority: broker-protocol "Verdict messages require
    //    the root-session credential at /publish" --

    const AUTHORITY: &str = "c0ffee";

    /// A broker state holding [`AUTHORITY`], shared so a test can inspect the
    /// inboxes and log after a request.
    fn authority_state() -> Arc<BrokerState> {
        Arc::new(BrokerState::new(None).with_authority(Some(AUTHORITY.to_string())))
    }

    /// POSTs `body` to `/publish` with an optional `X-Paw-Authority`, returning
    /// the status and body text.
    async fn post_authority(
        state: &Arc<BrokerState>,
        body: &str,
        authority: Option<&str>,
    ) -> (StatusCode, String) {
        let mut req = loopback_request()
            .method("POST")
            .uri("/publish")
            .header("content-type", "application/json");
        if let Some(value) = authority {
            req = req.header("X-Paw-Authority", value);
        }
        let resp = router(Arc::clone(state), true)
            .oneshot(req.body(Body::from(body.to_string())).unwrap())
            .await
            .unwrap();
        let status = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    /// Registers `agent` so it has an inbox a broadcast would reach.
    async fn register(state: &Arc<BrokerState>, agent: &str) {
        let body = format!(
            r#"{{"type":"agent.status","agent_id":"{agent}","payload":{{"status":"working","modified_files":[]}}}}"#
        );
        assert_eq!(
            post_authority(state, &body, None).await.0,
            StatusCode::ACCEPTED
        );
    }

    /// The number of logged messages, and of messages in `agent`'s inbox.
    fn log_and_inbox_len(state: &BrokerState, agent: &str) -> (usize, usize) {
        let inner = state.read();
        (
            inner.message_log.len(),
            inner.queues.get(agent).map_or(0, Vec::len),
        )
    }

    const VERIFIED: &str = r#"{"type":"agent.verified","agent_id":"feat-xx","payload":{"verified_by":"supervisor","message":"ok"}}"#;
    const SUPERVISOR_FEEDBACK: &str = r#"{"type":"agent.feedback","agent_id":"feat-xx","payload":{"from":"supervisor","errors":["[test] failing"]}}"#;

    /// Scenario: Verified without the header is refused — 403, the shape,
    /// and no inbox or log change.
    #[tokio::test]
    async fn verified_without_authority_header_is_refused_and_changes_nothing() {
        let state = authority_state();
        register(&state, "feat-xx").await;
        let before = log_and_inbox_len(&state, "feat-xx");

        let (status, body) = post_authority(&state, VERIFIED, None).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let json: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(json, serde_json::json!({"error": "authority required"}));
        assert_eq!(log_and_inbox_len(&state, "feat-xx"), before);
    }

    /// Scenario: Supervisor feedback with a wrong credential is refused.
    #[tokio::test]
    async fn supervisor_feedback_with_wrong_credential_is_refused() {
        let state = authority_state();
        register(&state, "feat-xx").await;
        let before = log_and_inbox_len(&state, "feat-xx");

        let (status, body) =
            post_authority(&state, SUPERVISOR_FEEDBACK, Some("not-the-credential")).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(body.contains("authority required"), "{body}");
        assert_eq!(log_and_inbox_len(&state, "feat-xx"), before);
    }

    /// Scenario: Verified with the credential is accepted — and broadcast to
    /// every registered agent, as before.
    #[tokio::test]
    async fn verified_with_credential_is_accepted_and_broadcast() {
        let state = authority_state();
        register(&state, "feat-xx").await;
        register(&state, "feat-yy").await;

        let (status, _) = post_authority(&state, VERIFIED, Some(AUTHORITY)).await;
        assert_eq!(status, StatusCode::ACCEPTED);
        let inner = state.read();
        for agent in ["feat-xx", "feat-yy"] {
            assert!(
                inner.queues.get(agent).is_some_and(|q| q
                    .iter()
                    .any(|(_, m)| matches!(m, BrokerMessage::Verified { .. }))),
                "{agent} must receive the broadcast verified"
            );
        }
    }

    const FREEZE: &str = r#"{"type":"orchestrator.freeze","agent_id":"feat-xx","sha":"abc123"}"#;

    /// Scenario: A freeze without the credential is refused — 403, nothing
    /// delivered, nothing recorded.
    #[tokio::test]
    async fn freeze_without_the_credential_is_refused_and_records_nothing() {
        let state = authority_state();
        register(&state, "feat-xx").await;
        let before = log_and_inbox_len(&state, "feat-xx");

        let (status, _) = post_authority(&state, FREEZE, None).await;

        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(log_and_inbox_len(&state, "feat-xx"), before);
        assert!(get_status(&state).await.get("frozen").is_none());
    }

    /// Scenario: A freeze reaches only its agent, `/status` shows it frozen,
    /// and a verified carrying a tip clears it and shows the verified tip.
    #[tokio::test]
    async fn an_authorised_freeze_is_shown_in_status_until_verified() {
        let state = authority_state();
        register(&state, "feat-xx").await;
        register(&state, "feat-yy").await;

        let (status, _) = post_authority(&state, FREEZE, Some(AUTHORITY)).await;
        assert_eq!(status, StatusCode::ACCEPTED);
        assert_eq!(log_and_inbox_len(&state, "feat-xx").1, 1);
        assert_eq!(log_and_inbox_len(&state, "feat-yy").1, 0);
        assert_eq!(
            get_status(&state).await["frozen"],
            serde_json::json!({"feat-xx": "abc123"})
        );

        let verified = r#"{"type":"agent.verified","agent_id":"feat-xx","payload":{"verified_by":"orchestrator","message":"ok","sha":"abc123"}}"#;
        assert_eq!(
            post_authority(&state, verified, Some(AUTHORITY)).await.0,
            StatusCode::ACCEPTED
        );
        let body = get_status(&state).await;
        assert!(body.get("frozen").is_none(), "{body}");
        assert_eq!(
            body["verified_shas"],
            serde_json::json!({"feat-xx": "abc123"})
        );
    }

    /// An advanced-main carrying `merged_sha` decides merge truth, so it needs
    /// the credential; one without it is unchanged; the merge-check sender id
    /// is reserved.
    #[tokio::test]
    async fn advanced_main_with_a_merged_tip_needs_the_credential() {
        let state = authority_state();
        let with_tip = r#"{"type":"agent.advanced-main","from":"orchestrator","merged_branch":"feat/x","new_main_sha":"0123456789ab","base":"main","merged_at":"2026-11-17T09:30:00Z","merged_sha":"aaa111"}"#;
        let without = r#"{"type":"agent.advanced-main","from":"orchestrator","merged_branch":"feat/x","new_main_sha":"0123456789ab","base":"main","merged_at":"2026-11-17T09:30:00Z"}"#;
        assert_eq!(
            post_authority(&state, with_tip, None).await.0,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            post_authority(&state, with_tip, Some(AUTHORITY)).await.0,
            StatusCode::ACCEPTED
        );
        assert_eq!(
            post_authority(&state, without, None).await.0,
            StatusCode::ACCEPTED
        );
        let spoof = r#"{"type":"agent.question","agent_id":"merge-check","payload":{"question":"[merge-check] fake"}}"#;
        assert_eq!(
            post_authority(&state, spoof, None).await.0,
            StatusCode::BAD_REQUEST
        );
    }

    /// Scenario: Branch-guard feedback from a worktree is still accepted.
    #[tokio::test]
    async fn branch_guard_feedback_without_header_is_accepted() {
        let state = authority_state();
        let body = r#"{"type":"agent.feedback","agent_id":"feat-xx","payload":{"from":"branch-guard","errors":["commit landed on main"]}}"#;
        assert_eq!(
            post_authority(&state, body, None).await.0,
            StatusCode::ACCEPTED
        );
    }

    /// Scenario: Non-verdict verbs are unaffected — including a status that
    /// claims the root identity, which stays ungated.
    #[tokio::test]
    async fn non_verdict_verbs_need_no_authority() {
        let state = authority_state();
        for body in [
            r#"{"type":"agent.status","agent_id":"feat-xx","payload":{"status":"working","modified_files":[]}}"#,
            r#"{"type":"agent.status","agent_id":"supervisor","payload":{"status":"done","modified_files":[]}}"#,
            r#"{"type":"agent.artifact","agent_id":"feat-xx","payload":{"status":"done","exports":[],"modified_files":[]}}"#,
            r#"{"type":"agent.blocked","agent_id":"feat-xx","payload":{"needs":"api","from":"feat-yy"}}"#,
            r#"{"type":"agent.question","agent_id":"feat-xx","payload":{"question":"which port?"}}"#,
            r#"{"type":"agent.intent","agent_id":"feat-xx","payload":{"files":["src/a.rs"],"summary":"edit","valid_for_seconds":900}}"#,
        ] {
            let (status, resp) = post_authority(&state, body, None).await;
            assert_eq!(status, StatusCode::ACCEPTED, "{body} -> {resp}");
        }
    }

    /// Scenario: A worker cannot self-verify — its own `agent_id`,
    /// `verified_by = "supervisor"`, no valid header.
    #[tokio::test]
    async fn worker_cannot_self_verify() {
        let state = authority_state();
        register(&state, "feat-xx").await;
        let (status, _) = post_authority(&state, VERIFIED, Some("")).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(
            !state
                .read()
                .message_log
                .iter()
                .any(|(_, _, m)| matches!(m, BrokerMessage::Verified { .. })),
            "the branch must not be marked verified"
        );
    }

    /// Scenario: A worker cannot forge a gate failure — refused, so the drive
    /// loop, which reads the log, has no gate-tagged feedback to start a
    /// correction cycle from.
    #[tokio::test]
    async fn worker_cannot_forge_a_gate_failure() {
        let state = authority_state();
        let (status, _) = post_authority(&state, SUPERVISOR_FEEDBACK, None).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let gate_tags = vec!["test".to_string()];
        assert!(
            !state.read().message_log.iter().any(|(_, _, m)| match m {
                BrokerMessage::Feedback { payload, .. } =>
                    crate::supervisor::drive::gate_failure(payload, &gate_tags).is_some(),
                _ => false,
            }),
            "no gate failure may reach the log"
        );
    }

    /// broker-protocol "A worker cannot self-verify", through the roster: an
    /// `agent.artifact` or `agent.status` claiming `verified` (any case or
    /// padding) is a verdict — refused without the credential, roster row
    /// unchanged — and accepted with it.
    #[tokio::test]
    async fn status_or_artifact_claiming_verified_needs_the_credential() {
        for body in [
            r#"{"type":"agent.artifact","agent_id":"feat-xx","payload":{"status":"verified","exports":[],"modified_files":[]}}"#,
            r#"{"type":"agent.status","agent_id":"feat-xx","payload":{"status":" Verified ","modified_files":[]}}"#,
        ] {
            let state = authority_state();
            register(&state, "feat-xx").await;
            let row =
                |state: &BrokerState| state.read().agents.get("feat-xx").map(|a| a.status.clone());
            let before = row(&state);
            let before_log = log_and_inbox_len(&state, "feat-xx");

            let (status, resp) = post_authority(&state, body, None).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
            assert!(resp.contains("authority required"), "{resp}");
            assert_eq!(row(&state), before, "the roster row is unchanged");
            assert_eq!(log_and_inbox_len(&state, "feat-xx"), before_log);

            let (status, _) = post_authority(&state, body, Some(AUTHORITY)).await;
            assert_eq!(status, StatusCode::ACCEPTED, "{body}");
        }
    }

    /// Ordinary worker statuses stay ungated, as does a status the root
    /// identity publishes about itself.
    #[tokio::test]
    async fn ordinary_statuses_and_artifacts_need_no_credential() {
        let state = authority_state();
        for body in [
            r#"{"type":"agent.status","agent_id":"feat-xx","payload":{"status":"done","modified_files":[]}}"#,
            r#"{"type":"agent.status","agent_id":"feat-xx","payload":{"status":"working","modified_files":[]}}"#,
            r#"{"type":"agent.artifact","agent_id":"feat-xx","payload":{"status":"committed","exports":[],"modified_files":["a.rs"]}}"#,
            r#"{"type":"agent.artifact","agent_id":"feat-xx","payload":{"status":"done","exports":[],"modified_files":[]}}"#,
            r#"{"type":"agent.status","agent_id":"supervisor","payload":{"status":"verified","modified_files":[]}}"#,
        ] {
            let (status, resp) = post_authority(&state, body, None).await;
            assert_eq!(status, StatusCode::ACCEPTED, "{body} -> {resp}");
        }
    }

    /// A broker with no credential fails closed: even a header is refused.
    #[tokio::test]
    async fn broker_without_credential_accepts_no_verdict() {
        let state = Arc::new(BrokerState::new(None));
        assert_eq!(
            post_authority(&state, VERIFIED, Some("anything")).await.0,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            post_authority(&state, SUPERVISOR_FEEDBACK, None).await.0,
            StatusCode::FORBIDDEN
        );
    }

    /// An empty credential is no credential: an empty header never matches.
    #[tokio::test]
    async fn empty_credential_accepts_no_verdict() {
        let state = Arc::new(BrokerState::new(None).with_authority(Some(String::new())));
        assert_eq!(
            post_authority(&state, VERIFIED, Some("")).await.0,
            StatusCode::FORBIDDEN
        );
    }

    /// Scenario: In-process publishers are not gated.
    #[test]
    fn in_process_supervisor_feedback_is_delivered() {
        let state = authority_state();
        let status = BrokerMessage::from_json(
            r#"{"type":"agent.status","agent_id":"feat-xx","payload":{"status":"working","modified_files":[]}}"#,
        )
        .unwrap();
        delivery::publish_message(&state, &status);
        let msg = BrokerMessage::from_json(SUPERVISOR_FEEDBACK).unwrap();
        delivery::publish_message(&state, &msg);
        assert!(
            state
                .read()
                .queues
                .get("feat-xx")
                .is_some_and(|q| !q.is_empty()),
            "an in-process publish must be delivered"
        );
    }

    // -----------------------------------------------------------------------
    // commit-event-truth — DELETE /watch and the reserved detector id
    // -----------------------------------------------------------------------

    async fn send(state: &Arc<BrokerState>, method: &str, uri: &str, body: String) -> StatusCode {
        send_as(state, method, uri, body, None).await
    }

    async fn send_as(
        state: &Arc<BrokerState>,
        method: &str,
        uri: &str,
        body: String,
        authority: Option<&str>,
    ) -> StatusCode {
        let mut request = loopback_request()
            .method(method)
            .uri(uri)
            .header("content-type", "application/json");
        if let Some(credential) = authority {
            request = request.header(AUTHORITY_HEADER, credential);
        }
        router(Arc::clone(state), true)
            .oneshot(request.body(Body::from(body)).unwrap())
            .await
            .unwrap()
            .status()
    }

    const ROOT_CREDENTIAL: &str = "root-credential";

    fn state_with_authority() -> Arc<BrokerState> {
        Arc::new(BrokerState::new(None).with_authority(Some(ROOT_CREDENTIAL.to_string())))
    }

    /// Spec scenario "A withdrawn worktree is no longer watched".
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn delete_watch_stops_the_watcher_before_answering() {
        use super::super::watcher::POLL_INTERVAL;
        let tmp = tempfile::tempdir().unwrap();
        init_test_repo_server(tmp.path());
        let state = state_with_authority();
        let (_tx, rx) = tokio::sync::watch::channel(false);
        state.set_watcher_shutdown_rx(rx);
        let path = tmp.path().display().to_string();
        let body = format!(r#"{{"agent_id":"feat-gone","worktree_path":"{path}","cli":"claude"}}"#);
        assert_eq!(
            send(&state, "POST", "/watch", body).await,
            StatusCode::ACCEPTED
        );

        let body = format!(r#"{{"worktree_path":"{path}"}}"#);
        assert_eq!(
            send_as(&state, "DELETE", "/watch", body, Some(ROOT_CREDENTIAL)).await,
            StatusCode::NO_CONTENT
        );
        let logged = state.read().message_log.len();
        assert!(!state.read().watched_paths.contains_key(tmp.path()));

        // Tear the worktree down the way `remove` does: nothing is published.
        std::fs::write(tmp.path().join("teardown.rs"), "x").unwrap();
        tmp.close().unwrap();
        tokio::time::sleep(POLL_INTERVAL * 2 + std::time::Duration::from_millis(500)).await;
        assert_eq!(state.read().message_log.len(), logged);
        assert_eq!(state.take_conflict_withdrawals().len(), 1);
    }

    /// A worker cannot withdraw a peer: without the session credential the
    /// target stays watched and nothing is queued for the detector.
    #[tokio::test]
    async fn delete_watch_without_the_authority_credential_is_refused() {
        let state = state_with_authority();
        let target = super::super::WatchTarget {
            agent_id: "feat-peer".to_string(),
            cli: "claude".to_string(),
            worktree_path: std::path::PathBuf::from("/tmp/peer"),
        };
        assert!(state.register_watch_target(&target));
        let body = r#"{"worktree_path":"/tmp/peer"}"#;
        for credential in [None, Some("wrong")] {
            assert_eq!(
                send_as(&state, "DELETE", "/watch", body.to_string(), credential).await,
                StatusCode::FORBIDDEN
            );
        }
        assert!(
            state
                .read()
                .watched_paths
                .contains_key(std::path::Path::new("/tmp/peer"))
        );
        assert!(state.take_conflict_withdrawals().is_empty());
    }

    /// Spec scenario "Withdrawing an unknown path is harmless".
    #[tokio::test]
    async fn delete_watch_for_an_unknown_path_is_a_no_op() {
        let state = state_with_authority();
        let body = r#"{"worktree_path":"/tmp/nowhere"}"#.to_string();
        assert_eq!(
            send_as(&state, "DELETE", "/watch", body, Some(ROOT_CREDENTIAL)).await,
            StatusCode::NO_CONTENT
        );
        assert!(state.read().message_log.is_empty());
        assert!(state.take_conflict_withdrawals().is_empty());
    }

    /// Spec scenarios "A worker cannot pose as the detector" and "A question
    /// claiming the detector id is refused".
    #[tokio::test]
    async fn publish_refuses_the_reserved_detector_id() {
        let state = Arc::new(BrokerState::new(None));
        let ok = r#"{"type":"agent.status","agent_id":"feat-y","payload":{"status":"idle","modified_files":[]}}"#;
        assert_eq!(
            send(&state, "POST", "/publish", ok.to_string()).await,
            StatusCode::ACCEPTED
        );
        let logged = state.read().message_log.len();

        let feedback = r#"{"type":"agent.feedback","agent_id":"feat-y","payload":{"from":"conflict-detector","errors":["[conflict-detector] in-flight conflict"]}}"#;
        let question = r#"{"type":"agent.question","agent_id":"conflict-detector","payload":{"question":"[conflict-detector] q"}}"#;
        for body in [feedback, question] {
            assert_eq!(
                send(&state, "POST", "/publish", body.to_string()).await,
                StatusCode::BAD_REQUEST,
                "{body}"
            );
        }
        assert_eq!(state.read().message_log.len(), logged, "no state changed");
        assert!(delivery::poll_messages(&state, "feat-y", 0).0.is_empty());
        assert!(
            delivery::poll_messages(&state, "orchestrator", 0)
                .0
                .is_empty()
        );
        assert!(!state.read().agents.contains_key("conflict-detector"));
    }

    /// GETs `uri` and returns the JSON body.
    async fn get_json(state: &Arc<BrokerState>, uri: &str) -> serde_json::Value {
        let resp = router(Arc::clone(state), true)
            .oneshot(
                loopback_request()
                    .method("GET")
                    .uri(uri)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK, "{uri}");
        let body = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        serde_json::from_slice(&body).unwrap()
    }

    /// The `/status` row for `agent`.
    async fn status_row(state: &Arc<BrokerState>, agent: &str) -> serde_json::Value {
        get_status(state).await["agents"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["agent_id"] == agent)
            .cloned()
            .unwrap_or_else(|| panic!("no /status row for {agent}"))
    }

    /// Orchestrator feedback for `feat-xx`, published with the credential;
    /// returns the `seq` the broker answered with.
    async fn send_rebase_feedback(state: &Arc<BrokerState>) -> u64 {
        let feedback = r#"{"type":"agent.feedback","agent_id":"feat-xx","payload":{"from":"orchestrator","errors":["rebase onto main"]}}"#;
        let (status, body) = post_authority(state, feedback, Some(AUTHORITY)).await;
        assert_eq!(status, StatusCode::ACCEPTED);
        let body: serde_json::Value = serde_json::from_str(&body).unwrap();
        body["seq"].as_u64().expect("publish answers with a seq")
    }

    /// The `[delivery]` questions in the orchestrator inbox.
    fn delivery_questions(state: &BrokerState) -> Vec<String> {
        state
            .read()
            .queues
            .get("orchestrator")
            .into_iter()
            .flatten()
            .filter_map(|(_, m)| match m {
                BrokerMessage::Question { payload, .. }
                    if payload.question.starts_with("[delivery]") =>
                {
                    Some(payload.question.clone())
                }
                _ => None,
            })
            .collect()
    }

    const COMMIT: &str = r#"{"type":"agent.artifact","agent_id":"feat-xx","payload":{"status":"committed","exports":[],"modified_files":[],"sha":"ccc333"}}"#;

    /// Scenario: The publisher learns the sequence number — the publish body
    /// carries the seq `/log` lists the message under.
    #[tokio::test]
    async fn publish_answers_with_the_seq_the_log_lists() {
        let state = authority_state();
        register(&state, "feat-xx").await;
        let before = state.read().message_log.last().unwrap().0;

        let seq = send_rebase_feedback(&state).await;

        assert_eq!(seq, before + 1);
        let log = get_json(&state, &format!("/log?since={before}")).await;
        let entries = log["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 1, "{log}");
        assert_eq!(entries[0]["seq"], seq);
        assert_eq!(entries[0]["message"]["type"], "agent.feedback");
    }

    /// Scenarios: An unpolled message is unread; polling past it marks it read.
    #[tokio::test]
    async fn the_read_cursor_tracks_unread_orchestrator_messages() {
        let state = authority_state();
        register(&state, "feat-xx").await;
        let seq = send_rebase_feedback(&state).await;
        get_json(&state, &format!("/messages/feat-xx?since={}", seq - 1)).await;

        let row = status_row(&state, "feat-xx").await;
        assert_eq!(row["read_through"], seq - 1);
        assert_eq!(row["unread"]["count"], 1, "{row}");
        assert_eq!(row["unread"]["oldest_seq"], seq);
        assert!(row["unread"]["oldest_age_seconds"].is_u64(), "{row}");
        assert_eq!(row["unread"]["messages"][0]["seq"], seq, "{row}");

        get_json(&state, &format!("/messages/feat-xx?since={seq}")).await;
        let row = status_row(&state, "feat-xx").await;
        assert_eq!(row["read_through"], seq);
        assert_eq!(row["unread"]["count"], 0, "{row}");
        assert!(row["unread"].get("oldest_seq").is_none(), "{row}");

        // The cursor never rewinds: a re-read from 0 keeps the message read.
        get_json(&state, "/messages/feat-xx?since=0").await;
        assert_eq!(status_row(&state, "feat-xx").await["read_through"], seq);
    }

    /// Scenarios: Unread rebase feedback followed by a commit is flagged once;
    /// a second commit over the same unread set is not re-flagged.
    #[tokio::test]
    async fn a_commit_over_unread_feedback_raises_one_delivery_question() {
        let state = authority_state();
        register(&state, "feat-xx").await;
        let seq = send_rebase_feedback(&state).await;

        assert_eq!(
            post_authority(&state, COMMIT, None).await.0,
            StatusCode::ACCEPTED
        );
        let questions = delivery_questions(&state);
        assert_eq!(questions.len(), 1, "{questions:?}");
        assert!(questions[0].contains("feat-xx"), "{}", questions[0]);
        assert!(questions[0].contains("ccc333"), "{}", questions[0]);
        assert!(questions[0].contains(&seq.to_string()), "{}", questions[0]);

        let again = COMMIT.replace("ccc333", "ddd444");
        assert_eq!(
            post_authority(&state, &again, None).await.0,
            StatusCode::ACCEPTED
        );
        assert_eq!(delivery_questions(&state).len(), 1);
    }

    /// A commit made after the worker polled past the feedback raises nothing,
    /// and the delivery-check sender id is reserved.
    #[tokio::test]
    async fn a_commit_after_reading_the_feedback_raises_no_question() {
        let state = authority_state();
        register(&state, "feat-xx").await;
        let seq = send_rebase_feedback(&state).await;
        get_json(&state, &format!("/messages/feat-xx?since={seq}")).await;

        assert_eq!(
            post_authority(&state, COMMIT, None).await.0,
            StatusCode::ACCEPTED
        );
        assert!(delivery_questions(&state).is_empty());

        let spoof = r#"{"type":"agent.question","agent_id":"delivery-check","payload":{"question":"[delivery] fake"}}"#;
        assert_eq!(
            post_authority(&state, spoof, None).await.0,
            StatusCode::BAD_REQUEST
        );
    }

    /// Scenario: a worker resyncs after a broker restart. Its cursor from the
    /// earlier broker (`since=500`) is above anything this broker numbered:
    /// the poll records nothing and answers from the start of the inbox, so
    /// feedback published since is delivered and stays unread until the
    /// worker polls past it with this broker's `last_seq`.
    #[tokio::test]
    async fn a_stale_cursor_after_a_restart_resyncs_and_marks_nothing_read() {
        let state = authority_state();
        register(&state, "feat-xx").await;
        let seq = send_rebase_feedback(&state).await;

        let first = get_json(&state, "/messages/feat-xx?since=500").await;
        let delivered = first["messages"].as_array().unwrap();
        assert!(
            delivered.iter().any(|m| m["type"] == "agent.feedback"),
            "{first}"
        );
        assert_eq!(first["last_seq"], seq, "{first}");
        let row = status_row(&state, "feat-xx").await;
        assert_eq!(row["read_through"], 0, "{row}");
        assert_eq!(row["unread"]["oldest_seq"], seq, "{row}");

        // A second stale poll still marks nothing read.
        get_json(&state, "/messages/feat-xx?since=500").await;
        assert_eq!(status_row(&state, "feat-xx").await["unread"]["count"], 1);

        // Polling with the cursor this broker returned is the read receipt.
        get_json(&state, &format!("/messages/feat-xx?since={seq}")).await;
        let row = status_row(&state, "feat-xx").await;
        assert_eq!(row["read_through"], seq, "{row}");
        assert_eq!(row["unread"]["count"], 0, "{row}");
    }

    /// Scenario: a poll for an agent with no inbox records no cursor.
    #[tokio::test]
    async fn a_poll_for_an_unknown_agent_records_no_cursor() {
        let state = authority_state();
        register(&state, "feat-xx").await;
        get_json(&state, "/messages/feat-nobody?since=1").await;
        assert!(!state.read().read_through.contains_key("feat-nobody"));
    }

    /// The `[delivery]` question reaches the orchestrator inbox ahead of the
    /// same commit's verify nudge.
    #[tokio::test]
    async fn the_delivery_question_precedes_the_verify_nudge() {
        let state = Arc::new(
            BrokerState::new(None)
                .with_authority(Some(AUTHORITY.to_string()))
                .with_verify_on_commit_nudge(true),
        );
        register(&state, "feat-xx").await;
        send_rebase_feedback(&state).await;

        assert_eq!(
            post_authority(&state, COMMIT, None).await.0,
            StatusCode::ACCEPTED
        );

        let inner = state.read();
        let inbox = inner
            .queues
            .get("orchestrator")
            .expect("orchestrator inbox");
        let position = |pred: &dyn Fn(&BrokerMessage) -> bool| {
            inbox
                .iter()
                .position(|(_, m)| pred(m))
                .expect("message present")
        };
        let question = position(
            &|m| matches!(m, BrokerMessage::Question { payload, .. } if payload.question.starts_with("[delivery]")),
        );
        let nudge = position(&|m| matches!(m, BrokerMessage::VerifyNow { .. }));
        assert!(question < nudge, "{inbox:?}");
    }
    /// POSTs `{"agent_id": agent, "seq": seq}` to `/pane-delivered`.
    async fn mark_pane_delivered(
        state: &Arc<BrokerState>,
        agent: &str,
        seq: u64,
        authority: Option<&str>,
    ) -> StatusCode {
        let body = format!(r#"{{"agent_id":"{agent}","seq":{seq}}}"#);
        send_as(state, "POST", "/pane-delivered", body, authority).await
    }

    /// Scenarios: A credentialed record of orchestrator feedback is accepted;
    /// a commit after pane-delivered feedback is not flagged; a record is not
    /// logged.
    #[tokio::test]
    async fn a_commit_after_pane_delivered_feedback_raises_no_question() {
        let state = authority_state();
        register(&state, "feat-xx").await;
        let seq = send_rebase_feedback(&state).await;

        assert_eq!(
            mark_pane_delivered(&state, "feat-xx", seq, Some(AUTHORITY)).await,
            StatusCode::NO_CONTENT
        );
        let log = get_json(&state, &format!("/log?since={seq}")).await;
        assert!(log["entries"].as_array().unwrap().is_empty(), "{log}");

        assert_eq!(
            post_authority(&state, COMMIT, None).await.0,
            StatusCode::ACCEPTED
        );
        assert!(delivery_questions(&state).is_empty());
    }

    /// Scenario: Only the instructions not pane-delivered are named.
    #[tokio::test]
    async fn the_delivery_question_names_only_feedback_not_pane_delivered() {
        let state = authority_state();
        register(&state, "feat-xx").await;
        let typed = send_rebase_feedback(&state).await;
        let untyped = send_rebase_feedback(&state).await;
        assert_eq!(
            mark_pane_delivered(&state, "feat-xx", typed, Some(AUTHORITY)).await,
            StatusCode::NO_CONTENT
        );

        post_authority(&state, COMMIT, None).await;

        let questions = delivery_questions(&state);
        assert_eq!(questions.len(), 1, "{questions:?}");
        let named = &questions[0];
        assert!(named.contains(&untyped.to_string()), "{named}");
        assert!(!named.contains(&typed.to_string()), "{named}");
    }

    /// Scenario: A pane-delivered record made after the commit does not clear
    /// the question.
    #[tokio::test]
    async fn a_pane_delivered_record_after_the_commit_keeps_the_question() {
        let state = authority_state();
        register(&state, "feat-xx").await;
        let seq = send_rebase_feedback(&state).await;

        post_authority(&state, COMMIT, None).await;
        assert_eq!(
            mark_pane_delivered(&state, "feat-xx", seq, Some(AUTHORITY)).await,
            StatusCode::NO_CONTENT
        );

        let questions = delivery_questions(&state);
        assert_eq!(questions.len(), 1, "{questions:?}");
        assert!(questions[0].contains(&seq.to_string()), "{}", questions[0]);
    }

    /// Scenario: A pane-delivered message is listed apart from unread ones.
    #[tokio::test]
    async fn status_lists_pane_delivered_feedback_apart_from_unread() {
        let state = authority_state();
        register(&state, "feat-xx").await;
        let typed = send_rebase_feedback(&state).await;
        let untyped = send_rebase_feedback(&state).await;
        mark_pane_delivered(&state, "feat-xx", typed, Some(AUTHORITY)).await;

        let row = status_row(&state, "feat-xx").await;
        assert_eq!(row["unread"]["count"], 1, "{row}");
        assert_eq!(row["unread"]["oldest_seq"], untyped, "{row}");
        assert_eq!(row["pane_delivered"], serde_json::json!([typed]), "{row}");

        // Polling past it drops it from the list as well.
        get_json(&state, &format!("/messages/feat-xx?since={untyped}")).await;
        let row = status_row(&state, "feat-xx").await;
        assert!(row.get("pane_delivered").is_none(), "{row}");
    }

    /// Scenarios: A record without the credential is refused; a seq that is
    /// not an orchestrator instruction for that agent is refused.
    #[tokio::test]
    async fn pane_delivered_refuses_a_missing_credential_and_a_foreign_seq() {
        let state = authority_state();
        register(&state, "feat-xx").await;
        register(&state, "feat-yy").await;
        let peer_status = state.read().message_log.last().unwrap().0;
        let seq = send_rebase_feedback(&state).await;
        let guard = r#"{"type":"agent.feedback","agent_id":"feat-xx","payload":{"from":"branch-guard","errors":["wrong branch"]}}"#;
        let (status, body) = post_authority(&state, guard, None).await;
        assert_eq!(status, StatusCode::ACCEPTED, "{body}");
        let guard_seq = state.read().message_log.last().unwrap().0;

        assert_eq!(
            mark_pane_delivered(&state, "feat-xx", seq, None).await,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            mark_pane_delivered(&state, "feat-xx", seq, Some("not-the-credential")).await,
            StatusCode::FORBIDDEN
        );
        for foreign in [peer_status, guard_seq] {
            assert_eq!(
                mark_pane_delivered(&state, "feat-xx", foreign, Some(AUTHORITY)).await,
                StatusCode::NOT_FOUND,
                "seq {foreign}"
            );
        }
        assert_eq!(
            mark_pane_delivered(&state, "feat-yy", seq, Some(AUTHORITY)).await,
            StatusCode::NOT_FOUND
        );
        assert!(state.read().pane_delivered.is_empty());
        assert!(
            status_row(&state, "feat-xx")
                .await
                .get("pane_delivered")
                .is_none()
        );
    }

    /// Scenario: A restart loses the record — a fresh broker starts with no
    /// pane-delivered seqs, whatever an earlier one held.
    #[tokio::test]
    async fn a_restarted_broker_holds_no_pane_delivered_record() {
        let before = authority_state();
        register(&before, "feat-xx").await;
        let seq = send_rebase_feedback(&before).await;
        mark_pane_delivered(&before, "feat-xx", seq, Some(AUTHORITY)).await;

        let after = authority_state();
        register(&after, "feat-xx").await;
        send_rebase_feedback(&after).await;
        let row = status_row(&after, "feat-xx").await;
        assert!(row.get("pane_delivered").is_none(), "{row}");
    }
}
