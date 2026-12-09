//! `git paw approvals` — reports the manually-approved command patterns for a
//! session.

use std::path::Path;

use crate::error::PawError;
use crate::git;
use crate::output::{self, ApprovalEntry, ApprovalsOutput};
use crate::session;

use super::{CommandContext, Output};

/// Options for [`approvals`]: the `git paw approvals` flags.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ApprovalsOptions {
    /// `--session`: the session to report on, else the repository's.
    pub session: Option<String>,
    /// `--limit`: report at most this many patterns.
    pub limit: Option<usize>,
    /// `--json`: render JSON instead of the text table.
    pub json: bool,
}

/// What [`approvals`] reported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalsOutcome {
    /// The session reported on.
    pub session_name: String,
    /// How many patterns were reported.
    pub patterns: usize,
}

/// Resolves which session's manual-approval log to read.
///
/// `--session` wins when present. Otherwise the active session for the current
/// repo is used. Unlike `replay`, a missing log file is not an error (the
/// session simply recorded no manual approvals), so this only needs to name a
/// session — it does not validate that a log exists.
fn resolve_approvals_session(
    repo_root: &Path,
    session_flag: Option<&str>,
) -> Result<crate::domain::SessionName, PawError> {
    if let Some(name) = session_flag {
        return Ok(crate::domain::SessionName::from_recorded(name.to_string()));
    }
    match session::find_session_for_repo(repo_root)? {
        Some(s) => Ok(s.session_name),
        None => Err(PawError::SessionError(
            "no active session for this repo; pass --session <NAME> to target one".to_string(),
        )),
    }
}

/// Reports the manually-approved command patterns for a session.
///
/// Reads the per-session manual-approval JSONL log, aggregates by pattern,
/// applies the promotion-target heuristic, sorts by descending count, and
/// renders either a text table (default) or JSON (`--json`). An empty/missing
/// log produces an empty result without error.
///
/// # Errors
///
/// Returns an error when no session can be named or the log cannot be read.
pub fn approvals(
    ctx: &CommandContext,
    opts: ApprovalsOptions,
    out: &mut dyn Output,
) -> Result<ApprovalsOutcome, PawError> {
    use crate::supervisor::manual_approvals::{self, AggregatedApproval, Suggestion};

    let ApprovalsOptions {
        session: session_flag,
        limit,
        json,
    } = opts;
    let session_flag = session_flag.as_deref();
    let repo_root = ctx.repo_root().to_path_buf();
    let session_name = resolve_approvals_session(&repo_root, session_flag)?;
    let project_name = git::project_name(&repo_root);

    let log_path = manual_approvals::log_path(&repo_root, &session_name);
    let mut rows = manual_approvals::aggregate(&log_path)
        .map_err(|e| PawError::SessionError(format!("failed to read manual-approvals log: {e}")))?;
    if let Some(n) = limit {
        rows.truncate(n);
    }

    // Pair each pattern with its promotion-target suggestion. Branch/worktree
    // context is per-agent and not retained by aggregation, so the report
    // leans on the project name plus the `./`-token rule.
    let classified: Vec<(AggregatedApproval, Suggestion)> = rows
        .into_iter()
        .map(|r| {
            let s = manual_approvals::suggest_target(&r.pattern, &project_name, "", None);
            (r, s)
        })
        .collect();
    let outcome = ApprovalsOutcome {
        session_name: session_name.to_string(),
        patterns: classified.len(),
    };

    if json {
        let doc = ApprovalsOutput {
            schema_version: output::SCHEMA_VERSION,
            session: session_name.into_string(),
            approvals: classified
                .iter()
                .map(|(r, s)| ApprovalEntry {
                    pattern: r.pattern.clone(),
                    count: r.count,
                    suggested_target: s.json_value(),
                    first_seen: r.first_seen.clone(),
                    last_seen: r.last_seen.clone(),
                })
                .collect(),
        };
        output::print_json(out, &doc, true)?;
        return Ok(outcome);
    }

    if classified.is_empty() {
        out.line(&format!(
            "no manual approvals recorded for session '{session_name}'"
        ));
        return Ok(outcome);
    }

    // Text table: PATTERN / COUNT / SUGGEST, columns sized to content.
    let pattern_w = classified
        .iter()
        .map(|(r, _)| r.pattern.len())
        .max()
        .unwrap_or(0)
        .max("PATTERN".len());
    let count_w = classified
        .iter()
        .map(|(r, _)| r.count.to_string().len())
        .max()
        .unwrap_or(0)
        .max("COUNT".len());

    out.line(&format!(
        "{:<pattern_w$}  {:>count_w$}  SUGGEST",
        "PATTERN", "COUNT"
    ));
    for (r, s) in &classified {
        out.line(&format!(
            "{:<pattern_w$}  {:>count_w$}  {}",
            r.pattern,
            r.count,
            s.label()
        ));
    }
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::CaptureOutput;
    use crate::supervisor::manual_approvals::{self, ManualApproval};

    /// Runs `approvals --session <session> --json` in `repo` and returns the
    /// one document it printed.
    fn json_report(repo: &Path, session: &str) -> serde_json::Value {
        let mut out = CaptureOutput::default();
        approvals(
            &CommandContext::new(repo.to_path_buf()),
            ApprovalsOptions {
                session: Some(session.to_string()),
                json: true,
                ..ApprovalsOptions::default()
            },
            &mut out,
        )
        .unwrap();
        assert!(out.warnings.is_empty(), "{:?}", out.warnings);
        serde_json::from_str(&out.lines.concat()).unwrap()
    }

    // cli-machine-output: the approvals document is versioned and each entry
    // carries pattern, count, suggested_target, first_seen and last_seen.
    #[test]
    fn json_aggregates_the_log_into_versioned_entries() {
        let repo = tempfile::tempdir().unwrap();
        let session = "paw-approvals";
        let log = manual_approvals::log_path(
            repo.path(),
            &crate::domain::SessionName::from_recorded(session.to_string()),
        );
        for ts in ["2026-11-01T10:00:00Z", "2026-11-02T09:00:00Z"] {
            manual_approvals::append_line(
                &ManualApproval {
                    timestamp: ts.to_string(),
                    agent_id: "feat-x".to_string(),
                    pattern: "cargo test".to_string(),
                    first_seen: true,
                    ..manual_approvals::test_support::manual_approval()
                },
                &log,
            )
            .unwrap();
        }

        let doc = json_report(repo.path(), session);
        assert_eq!(doc["schema_version"], 1);
        assert_eq!(doc["session"], session);
        let entries = doc["approvals"].as_array().unwrap();
        assert_eq!(entries.len(), 1, "{doc}");
        let entry = &entries[0];
        assert_eq!(entry["pattern"], "cargo test");
        assert_eq!(entry["count"], 2);
        for key in ["suggested_target", "first_seen", "last_seen"] {
            assert!(entry[key].is_string(), "`{key}` is a string: {entry}");
        }
    }

    #[test]
    fn json_with_no_log_is_an_empty_array() {
        let repo = tempfile::tempdir().unwrap();
        let doc = json_report(repo.path(), "paw-quiet");
        assert_eq!(
            doc,
            serde_json::json!({"schema_version": 1, "session": "paw-quiet", "approvals": []})
        );
    }
}
