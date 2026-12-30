//! Runs a gate's checks in a worktree: setup first when needed, each check
//! in its own process group with the timeout in awake time, output saved per
//! check, every check run even after one fails, results kept per commit.

use std::path::Path;

use serde::Serialize;

use crate::app::Env;
use crate::app::records::{BranchRec, Worktrees, read, write};
use crate::config::template::{Vars, expand};
use crate::core::verify::{CheckResult, CommitResults, Outcome, needs_setup, reusable};
use crate::error::{PawError, Result};
use crate::output::Output;
use crate::ports::RunOpts;
use crate::util::format_duration;

/// One check's result in a gate run.
#[derive(Debug, Clone, Serialize)]
pub struct Ran {
    /// The check.
    pub name: String,
    /// How it ended.
    pub outcome: Outcome,
    /// Seconds it took.
    pub secs: u64,
    /// Its saved output.
    pub log: String,
    /// A kept result was reused.
    pub reused: bool,
}

/// A gate run on one commit.
#[derive(Debug, Clone, Default, Serialize)]
pub struct GateRun {
    /// The commit.
    pub commit: String,
    /// Each check.
    pub checks: Vec<Ran>,
    /// Setup failed, so no check ran.
    pub setup_failed: Option<String>,
    /// Files that changed or appeared while the checks ran: what they said
    /// isn't about the commit alone, so none of it is kept.
    pub disturbed: Vec<String>,
    /// Some of those are files git tracks.
    pub edited: bool,
}

impl GateRun {
    /// Whether every check passed.
    pub fn passed(&self) -> bool {
        self.setup_failed.is_none() && self.checks.iter().all(|c| c.outcome == Outcome::Pass)
    }

    /// The checks that didn't pass.
    pub fn failed(&self) -> Vec<String> {
        self.checks
            .iter()
            .filter(|c| c.outcome != Outcome::Pass)
            .map(|c| c.name.clone())
            .collect()
    }

    /// Seconds the whole run took.
    pub fn secs(&self) -> u64 {
        self.checks
            .iter()
            .filter(|c| !c.reused)
            .map(|c| c.secs)
            .sum()
    }
}

/// What a gate run needs.
pub struct GateInput<'a> {
    /// The worktree it runs in, at `commit`.
    pub wt: &'a Path,
    /// The branch, for the worktree record.
    pub branch: &'a str,
    /// The commit.
    pub commit: &'a str,
    /// The checks, by name, with their argument lists as configured.
    pub checks: &'a [(String, Vec<String>)],
    /// `{target}`, `{base}`, `{name}`.
    pub vars: Vars,
    /// Paths a rebase just changed, for `setup_on`.
    pub changed: &'a [String],
    /// Reuse a kept failure too, not only a pass.
    pub reuse_fail: bool,
}

fn record_rel(commit: &str) -> String {
    format!("verify/{commit}.json")
}

/// The kept results for a commit.
pub fn kept(env: &Env, commit: &str) -> Result<CommitResults> {
    Ok(
        read(&*env.store, &record_rel(commit))?.unwrap_or_else(|| CommitResults {
            version: 1,
            commit: commit.to_string(),
            ..CommitResults::default()
        }),
    )
}

/// Runs `[verify] setup` in a worktree when it needs it; `Err` text when it
/// failed.
fn setup_if_needed(
    env: &Env,
    input: &GateInput<'_>,
    setup: Option<&[String]>,
    out: &mut Output,
) -> Result<Option<String>> {
    let cfg = env.loaded.require()?;
    let Some(setup) = setup else { return Ok(None) };
    let wt_str = input.wt.display().to_string();
    let last = Worktrees::load(&*env.store)?
        .list
        .iter()
        .find(|w| w.path == wt_str)
        .and_then(|w| w.setup.clone());
    if !needs_setup(last.as_deref(), setup, input.changed, &cfg.verify.setup_on) {
        return Ok(None);
    }
    out.note(&format!(
        "setup: {} in {}",
        setup.join(" "),
        input.wt.display()
    ));
    let log = format!("verify/{}/setup.log", input.commit);
    env.store.append(&log, &format!("$ {}", setup.join(" ")))?;
    let r = env.procs.run(
        setup,
        &RunOpts {
            cwd: Some(input.wt.to_path_buf()),
            timeout: Some(cfg.verify.timeout()),
            log: Some(env.store.root().join(&log)),
            ..RunOpts::default()
        },
    )?;
    if let Some(sig) = env.procs.interrupted() {
        return Err(PawError::Interrupted(sig));
    }
    if !r.ok() {
        let why = if r.timed_out {
            "timed out".to_string()
        } else {
            format!("exit {}", r.code.unwrap_or(-1))
        };
        return Ok(Some(format!(
            "setup `{}` failed ({why}); its output: {}",
            setup.join(" "),
            env.store.root().join(&log).display()
        )));
    }
    Worktrees::update(&*env.store, |all| {
        if let Some(w) = all.list.iter_mut().find(|w| w.path == wt_str) {
            w.setup = Some(setup.to_vec());
        }
        Ok(())
    })?;
    Ok(None)
}

/// The files in a worktree that aren't as the commit has them: changed ones,
/// and ones git neither tracks nor ignores that weren't there `before`.
fn disturbed(env: &Env, wt: &Path, before: &[String]) -> Result<Vec<String>> {
    let mut files = env.git.dirty_paths(wt, false)?;
    for f in env.git.dirty_paths(wt, true)? {
        if !before.contains(&f) && !files.contains(&f) {
            files.push(f);
        }
    }
    Ok(files)
}

fn head_of(env: &Env, wt: &Path) -> Result<Option<String>> {
    let all = env.git.worktrees()?;
    Ok(all.into_iter().find(|w| w.path == wt).and_then(|w| w.head))
}

/// Runs the gate on `input.commit`, reusing kept results that still count.
pub fn run_gate(env: &Env, input: &GateInput<'_>, out: &mut Output) -> Result<GateRun> {
    let cfg = env.loaded.require()?;
    let setup = cfg
        .verify
        .setup
        .as_ref()
        .map(|s| expand(s, &input.vars, &env.main).0);
    let mut kept_now = kept(env, input.commit)?;
    let mut run = GateRun {
        commit: input.commit.to_string(),
        ..GateRun::default()
    };
    let (mut before, mut alone) = (None, true);
    for (name, argv) in input.checks {
        let (argv, _) = expand(argv, &input.vars, &env.main);
        if let Some(k) = kept_now.checks.get(name)
            && reusable(k, &argv, setup.as_deref())
            && (k.outcome == Outcome::Pass || input.reuse_fail)
        {
            run.checks.push(Ran {
                name: name.clone(),
                outcome: k.outcome,
                secs: k.secs,
                log: k.log.clone(),
                reused: true,
            });
            continue;
        }
        let had = if let Some(had) = &before {
            had
        } else {
            // Noted before anything runs, so output without a result to keep
            // goes with the rest once it is old.
            kept_now.started = env.clock.now();
            write(&*env.store, &record_rel(input.commit), &kept_now)?;
            if let Some(why) = setup_if_needed(env, input, setup.as_deref(), out)? {
                run.setup_failed = Some(why);
                return Ok(run);
            }
            before.insert(env.git.dirty_paths(input.wt, true)?)
        };
        out.note(&format!("check {name}: {}", argv.join(" ")));
        let log = format!("verify/{}/{}.log", input.commit, crate::util::slug(name));
        env.store.append(&log, &format!("$ {}", argv.join(" ")))?;
        let started = env.clock.awake();
        let r = env.procs.run(
            &argv,
            &RunOpts {
                cwd: Some(input.wt.to_path_buf()),
                timeout: Some(cfg.verify.timeout()),
                log: Some(env.store.root().join(&log)),
                ..RunOpts::default()
            },
        )?;
        if let Some(sig) = env.procs.interrupted() {
            return Err(PawError::Interrupted(sig));
        }
        let secs = env.clock.awake().saturating_sub(started).as_secs();
        let outcome = if r.timed_out {
            Outcome::Timeout
        } else if r.ok() {
            Outcome::Pass
        } else {
            Outcome::Fail
        };
        let log_path = env.store.root().join(&log).display().to_string();
        out.note(&format!(
            "check {name}: {} in {}",
            word(outcome),
            format_duration(std::time::Duration::from_secs(secs))
        ));
        run.disturbed = disturbed(env, input.wt, had)?;
        run.edited = !run.disturbed.is_empty() && !env.git.dirty_paths(input.wt, false)?.is_empty();
        // A result belongs to a commit: one from other files isn't kept.
        alone &=
            run.disturbed.is_empty() && head_of(env, input.wt)?.as_deref() == Some(input.commit);
        if alone {
            kept_now.checks.insert(
                name.clone(),
                CheckResult {
                    outcome,
                    secs,
                    argv: argv.clone(),
                    setup: setup.clone(),
                    log: log_path.clone(),
                    at: env.clock.now(),
                },
            );
            write(&*env.store, &record_rel(input.commit), &kept_now)?;
        }
        run.checks.push(Ran {
            name: name.clone(),
            outcome,
            secs,
            log: log_path,
            reused: false,
        });
    }
    Ok(run)
}

/// How long saved check output is kept once nothing refers to it.
const KEEP: u64 = 30 * 86_400;

/// Drops the results and output of checks that ran over thirty days ago, but
/// for the last gate of each branch still followed; returns for how many
/// commits.
pub fn drop_old(env: &Env) -> Result<usize> {
    let needed: Vec<String> = BranchRec::all(&*env.store)?
        .into_iter()
        .filter_map(|r| r.gate.map(|g| g.commit))
        .collect();
    let old = env.clock.now().saturating_sub(KEEP);
    let mut dropped = 0;
    for f in env.store.list("verify")? {
        let Some(commit) = f.strip_suffix(".json") else {
            continue;
        };
        let k = kept(env, commit)?;
        let recent = k.started >= old || k.checks.values().any(|c| c.at >= old);
        if !recent && !needed.iter().any(|n| n == commit) {
            env.store.remove(&format!("verify/{commit}"))?;
            env.store.remove(&format!("verify/{f}"))?;
            dropped += 1;
        }
    }
    Ok(dropped)
}

/// A word for an outcome.
pub fn word(o: Outcome) -> &'static str {
    match o {
        Outcome::Pass => "passed",
        Outcome::Fail => "failed",
        Outcome::Timeout => "timed out",
    }
}
