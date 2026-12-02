//! Which record and which agent a `git paw replay` invocation means: pure
//! functions over the record enumeration and a record's agents.

use crate::domain::BranchName;
use crate::error::PawError;
use crate::logging::RecordInfo;

/// The record `session` names, or the newest record when it is `None`.
///
/// `records` is the enumeration, newest first. A value matching a record's
/// directory name selects that record; otherwise the newest record of the
/// session with that name is selected.
///
/// # Errors
/// Returns [`PawError::ReplayError`] when there is no record at all
/// (suggesting logging may not be enabled), or none matches `session`
/// (suggesting `--list`).
pub fn select_record<'a>(
    records: &'a [RecordInfo],
    session: Option<&str>,
) -> Result<&'a RecordInfo, PawError> {
    let Some(newest) = records.first() else {
        return Err(PawError::ReplayError(
            "no session records found under .git-paw/logs/. Session logging may not be \
             enabled: set `enabled = true` under [logging] in .git-paw/config.toml."
                .to_string(),
        ));
    };
    let Some(wanted) = session else {
        return Ok(newest);
    };
    records
        .iter()
        .find(|r| r.name == wanted)
        .or_else(|| records.iter().find(|r| r.session_name == wanted))
        .ok_or_else(|| {
            PawError::ReplayError(format!(
                "no session record or session named '{wanted}'. Run `git paw replay --list` \
                 to see the available records."
            ))
        })
}

/// Whether `query` names the agent on `branch`: its branch name, its agent
/// id, or its capture-file stem. A partial name does not match.
#[must_use]
pub fn agent_matches(query: &str, branch: &str) -> bool {
    let name = BranchName::new(branch);
    query == branch || query == name.agent_id().as_str() || query == name.log_file_stem()
}

/// The first of `branches` that `query` names (see [`agent_matches`]).
///
/// # Errors
/// Returns [`PawError::ReplayError`] naming `record` and listing its agents
/// when none matches.
pub fn match_agent<'a>(
    branches: impl IntoIterator<Item = &'a str> + Clone,
    query: &str,
    record: &str,
) -> Result<&'a str, PawError> {
    branches
        .clone()
        .into_iter()
        .find(|b| agent_matches(query, b))
        .ok_or_else(|| {
            let mut listed: Vec<String> = Vec::new();
            for branch in branches {
                let line = format!(
                    "  {branch}  (agent id {})",
                    BranchName::new(branch).agent_id()
                );
                if !listed.contains(&line) {
                    listed.push(line);
                }
            }
            let available = if listed.is_empty() {
                "  (none)".to_string()
            } else {
                listed.join("\n")
            };
            PawError::ReplayError(format!(
                "no agent matching '{query}' in session record '{record}'. Its agents:\n{available}"
            ))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    fn record(name: &str, session: &str, secs: u64) -> RecordInfo {
        RecordInfo {
            name: name.to_string(),
            session_name: session.to_string(),
            started_at: SystemTime::UNIX_EPOCH + Duration::from_secs(secs),
            legacy: false,
        }
    }

    /// Newest first, as the enumeration lists them.
    fn records() -> Vec<RecordInfo> {
        vec![
            record("paw-other-20261018T090000Z", "paw-other", 300),
            record("paw-myproject-20261017T090000Z", "paw-myproject", 200),
            record("paw-myproject-20261017T080000Z", "paw-myproject", 100),
        ]
    }

    #[test]
    fn most_recent_session_selected() {
        let records = records();
        assert_eq!(
            select_record(&records, None).unwrap().name,
            "paw-other-20261018T090000Z"
        );
    }

    #[test]
    fn explicit_session() {
        let records = records();
        assert_eq!(
            select_record(&records, Some("paw-myproject-20261017T080000Z"))
                .unwrap()
                .name,
            "paw-myproject-20261017T080000Z"
        );
    }

    #[test]
    fn session_name_selects_its_latest_record() {
        let records = records();
        assert_eq!(
            select_record(&records, Some("paw-myproject")).unwrap().name,
            "paw-myproject-20261017T090000Z"
        );
    }

    #[test]
    fn specified_session_does_not_exist() {
        let msg = select_record(&records(), Some("nonexistent"))
            .unwrap_err()
            .to_string();
        assert!(
            msg.contains("nonexistent") && msg.contains("--list"),
            "{msg}"
        );
    }

    #[test]
    fn no_records_suggests_logging_is_off() {
        let msg = select_record(&[], None).unwrap_err().to_string();
        assert!(msg.contains("logging"), "{msg}");
    }

    const BRANCHES: [&str; 2] = ["feat/add-auth", "main"];

    #[test]
    fn match_by_original_branch_name() {
        assert_eq!(
            match_agent(BRANCHES, "feat/add-auth", "r").unwrap(),
            "feat/add-auth"
        );
    }

    #[test]
    fn match_by_agent_id() {
        assert_eq!(
            match_agent(BRANCHES, "feat-add-auth", "r").unwrap(),
            "feat/add-auth"
        );
    }

    #[test]
    fn match_by_sanitized_name() {
        assert_eq!(
            match_agent(BRANCHES, "feat--add-auth", "r").unwrap(),
            "feat/add-auth"
        );
    }

    #[test]
    fn no_matching_branch() {
        let msg = match_agent(BRANCHES, "nonexistent", "rec")
            .unwrap_err()
            .to_string();
        assert!(msg.contains("nonexistent"), "{msg}");
        assert!(
            msg.contains("feat/add-auth") && msg.contains("main"),
            "{msg}"
        );
    }

    #[test]
    fn a_partial_name_does_not_match() {
        assert!(match_agent(BRANCHES, "add-auth", "r").is_err());
    }
}
