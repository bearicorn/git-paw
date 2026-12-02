//! One-line summaries of broker messages, shared by every view that lists
//! them: the dashboard's broker log and `git paw replay`'s timeline.

use crate::broker::messages::BrokerMessage;

/// The short type label rendered in a row's type column.
#[must_use]
pub fn type_short(msg: &BrokerMessage) -> &'static str {
    match msg {
        BrokerMessage::Status { .. } => "status",
        BrokerMessage::Artifact { .. } => "artifact",
        BrokerMessage::Blocked { .. } => "blocked",
        BrokerMessage::Verified { .. } => "verified",
        BrokerMessage::Feedback { .. } => "feedback",
        BrokerMessage::Question { .. } => "question",
        BrokerMessage::Intent { .. } => "intent",
        BrokerMessage::VerifyNow { .. } => "verify-now",
        BrokerMessage::AdvancedMain { .. } => "advanced-main",
        BrokerMessage::Learning { .. } => "learning",
        BrokerMessage::Answer { .. } => "answer",
        BrokerMessage::Freeze { .. } => "freeze",
    }
}

/// Derives a one-line summary from a message body (task 4.2). One arm per
/// known variant; the row formatter truncates the result to fit the panel.
#[must_use]
pub fn derive_summary(msg: &BrokerMessage) -> String {
    match msg {
        BrokerMessage::Status { payload, .. } => {
            // The bare-status / `status: message` shapes are exactly what this
            // arm produced before `activity` existed; the phrase is appended
            // in parentheses only when the payload carries a non-blank one, so
            // a status without it renders byte-identically to before.
            let base = match &payload.message {
                Some(m) if !m.trim().is_empty() => format!("{}: {m}", payload.status),
                _ => payload.status.clone(),
            };
            match &payload.activity {
                Some(a) if !a.trim().is_empty() => format!("{base} ({a})"),
                _ => base,
            }
        }
        BrokerMessage::Artifact { payload, .. } => {
            if let Some(first) = payload.modified_files.first() {
                format!("{}: {first}", payload.status)
            } else if !payload.exports.is_empty() {
                format!("{}: exports {}", payload.status, payload.exports.join(", "))
            } else {
                payload.status.clone()
            }
        }
        BrokerMessage::Blocked { payload, .. } => {
            format!("needs {} from {}", payload.needs, payload.from)
        }
        BrokerMessage::Verified { payload, .. } => match &payload.message {
            Some(m) if !m.trim().is_empty() => format!("by {}: {m}", payload.verified_by),
            _ => format!("by {}", payload.verified_by),
        },
        BrokerMessage::Feedback { payload, .. } => {
            let n = payload.errors.len();
            let suffix = if n == 1 { "error" } else { "errors" };
            format!("from {}: {n} {suffix}", payload.from)
        }
        BrokerMessage::Question { payload, .. } => payload.question.clone(),
        BrokerMessage::Intent { payload, .. } => {
            // Surface the first declared region (if any) alongside the
            // human summary so region-scoped intents are distinguishable at
            // a glance. The row formatter truncates the combined string.
            let first_region = payload
                .files
                .iter()
                .find_map(|f| f.regions().and_then(<[_]>::first));
            match first_region {
                Some(region) => format!("{}: {region}", payload.summary),
                None => payload.summary.clone(),
            }
        }
        BrokerMessage::VerifyNow {
            branch_id,
            trigger,
            sha,
        } => {
            let trigger = trigger.as_deref().map(|t| format!(" ({t})"));
            let sha = sha.as_deref().map(|s| format!(" @ {s}"));
            format!(
                "verify {branch_id}{}{}",
                trigger.unwrap_or_default(),
                sha.unwrap_or_default()
            )
        }
        BrokerMessage::Freeze { sha, .. } => format!("frozen @ {sha}"),
        BrokerMessage::AdvancedMain { payload, .. } => match &payload.summary {
            Some(s) if !s.trim().is_empty() => s.clone(),
            _ => format!(
                "{} merged into {} @ {}",
                payload.merged_branch, payload.base, payload.new_main_sha
            ),
        },
        BrokerMessage::Learning { payload, .. } => {
            format!("{}: {}", payload.category, payload.title)
        }
        BrokerMessage::Answer { payload, .. } => match &payload.re {
            Some(re) if !re.trim().is_empty() => {
                format!("from {} (re: {re}): {}", payload.from, payload.answer)
            }
            _ => format!("from {}: {}", payload.from, payload.answer),
        },
    }
}

/// The identity that decides whether two adjacent rows are the same heartbeat
/// repeated: agent, status label, activity phrase, and message.
///
/// The key spans every payload field [`derive_summary`] renders, so a run
/// collapses only when the line a reader sees is identical — keying on less
/// would fold rows that display differently and lose their text. Returns
/// `None` for any message that is not a status; those never merge.
#[must_use]
pub fn heartbeat_key(msg: &BrokerMessage) -> Option<(&str, &str, Option<&str>, Option<&str>)> {
    match msg {
        BrokerMessage::Status { agent_id, payload } => Some((
            agent_id.as_str(),
            payload.status.as_str(),
            payload.activity.as_deref(),
            payload.message.as_deref(),
        )),
        _ => None,
    }
}
