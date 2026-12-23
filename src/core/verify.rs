//! Which checks run, when a kept result still counts, when setup runs again,
//! and whether a failure is the branch's or the base's.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::util::glob_match;

/// How one check ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    /// Exit 0.
    Pass,
    /// Any other exit.
    Fail,
    /// Ran past `[verify] timeout`.
    Timeout,
}

/// One check's kept result on one commit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckResult {
    /// How it ended.
    pub outcome: Outcome,
    /// Seconds it took.
    pub secs: u64,
    /// The argument list it ran.
    pub argv: Vec<String>,
    /// `[verify] setup`'s argument list at the time, if any.
    pub setup: Option<Vec<String>>,
    /// Its saved output, relative to the state folder.
    pub log: String,
    /// When it ran, in seconds since the epoch.
    pub at: u64,
}

/// The results kept for one commit.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitResults {
    /// The record's version.
    pub version: u32,
    /// The commit.
    pub commit: String,
    /// Results by check name.
    pub checks: BTreeMap<String, CheckResult>,
    /// When the last run of its checks started.
    #[serde(default)]
    pub started: u64,
}

/// Whether a kept result still counts: it ran with these exact argument
/// lists, for the check and for setup.
pub fn reusable(r: &CheckResult, argv: &[String], setup: Option<&[String]>) -> bool {
    r.argv == argv && r.setup.as_deref() == setup
}

/// The checks to run, in order, with their argument lists: `only` alone, or
/// every check in `gate`.
pub fn checks_to_run(
    gate: Option<&[String]>,
    only: Option<&str>,
    checks: &BTreeMap<String, Vec<String>>,
) -> Result<Vec<(String, Vec<String>)>, String> {
    let names: Vec<String> = match (only, gate) {
        (Some(o), _) => vec![o.to_string()],
        (None, Some(g)) => g.to_vec(),
        (None, None) => {
            return Err("no gate configured: set `[verify] gate` to the checks that must pass, or `gate = []` for none".into());
        }
    };
    names
        .into_iter()
        .map(|n| match checks.get(&n) {
            Some(argv) if !argv.is_empty() => Ok((n, argv.clone())),
            _ => Err(format!("check `{n}` has no command under [verify.checks]")),
        })
        .collect()
}

/// Whether setup runs before the next check in a worktree: it never ran
/// there, ran with another argument list, or a rebase changed a file
/// `setup_on` names.
pub fn needs_setup(
    last: Option<&[String]>,
    setup: &[String],
    changed: &[String],
    setup_on: &[String],
) -> bool {
    last != Some(setup)
        || changed
            .iter()
            .any(|p| setup_on.iter().any(|g| glob_match(g, p)))
}

/// Whether a branch's failing check fails on the base too, so the base is
/// broken: only when the base's result is a failure with setup having passed.
pub fn base_broken(on_base: Option<&CheckResult>, base_setup_passed: bool) -> bool {
    base_setup_passed && on_base.is_some_and(|r| r.outcome != Outcome::Pass)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn res(outcome: Outcome, argv: &[&str], setup: Option<&[&str]>) -> CheckResult {
        CheckResult {
            outcome,
            secs: 1,
            argv: argv.iter().map(|s| (*s).to_string()).collect(),
            setup: setup.map(|s| s.iter().map(|x| (*x).to_string()).collect()),
            log: String::new(),
            at: 0,
        }
    }

    fn v(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| (*x).to_string()).collect()
    }

    #[test]
    fn a_result_counts_only_with_the_same_argument_lists() {
        let r = res(Outcome::Pass, &["just", "test"], Some(&["just", "setup"]));
        assert!(reusable(
            &r,
            &v(&["just", "test"]),
            Some(&v(&["just", "setup"]))
        ));
        assert!(!reusable(
            &r,
            &v(&["just", "test", "-v"]),
            Some(&v(&["just", "setup"]))
        ));
        assert!(!reusable(
            &r,
            &v(&["just", "test"]),
            Some(&v(&["npm", "ci"]))
        ));
        assert!(!reusable(&r, &v(&["just", "test"]), None));
    }

    #[test]
    fn chooses_the_checks_and_names_missing_ones() {
        let mut checks = BTreeMap::new();
        checks.insert("lint".to_string(), v(&["just", "lint"]));
        checks.insert("test".to_string(), v(&["just", "test"]));
        let gate = v(&["lint", "test"]);
        assert_eq!(checks_to_run(Some(&gate), None, &checks).unwrap().len(), 2);
        assert_eq!(
            checks_to_run(Some(&gate), Some("test"), &checks).unwrap()[0].0,
            "test"
        );
        assert!(checks_to_run(Some(&[]), None, &checks).unwrap().is_empty());
        assert!(
            checks_to_run(None, None, &checks)
                .unwrap_err()
                .contains("[verify] gate")
        );
        assert!(
            checks_to_run(Some(&v(&["spec"])), None, &checks)
                .unwrap_err()
                .contains("spec")
        );
    }

    #[test]
    fn setup_runs_again_only_when_needed() {
        let setup = v(&["npm", "ci"]);
        let on = v(&["package-lock.json"]);
        assert!(needs_setup(None, &setup, &[], &on));
        assert!(!needs_setup(Some(&setup), &setup, &v(&["src/a.rs"]), &on));
        assert!(needs_setup(
            Some(&setup),
            &setup,
            &v(&["web/package-lock.json"]),
            &on
        ));
        assert!(needs_setup(Some(&v(&["npm", "install"])), &setup, &[], &on));
    }

    #[test]
    fn the_base_is_broken_only_after_setup_passed_there() {
        let fail = res(Outcome::Fail, &["t"], None);
        assert!(base_broken(Some(&fail), true));
        assert!(!base_broken(Some(&fail), false));
        assert!(!base_broken(Some(&res(Outcome::Pass, &["t"], None)), true));
        assert!(!base_broken(None, true));
    }
}
