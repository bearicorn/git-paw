//! `git paw verify`: runs the gate's checks on branches, one at a time, where
//! `land` would run them, and names each check that fails.

use std::path::PathBuf;

use serde::Serialize;

use crate::app::Env;
use crate::app::checks::{GateInput, GateRun, Ran, kept, run_gate, word};
use crate::app::records::WorktreeRec;
use crate::app::worktree::{Place, gone, new_location, place, scratch, set_up, stopped, tear_down};
use crate::args::VerifyArgs;
use crate::core::verify::{base_broken, checks_to_run, reusable};
use crate::error::{Exit, PawError, Result};
use crate::output::Output;

#[derive(Serialize)]
struct BranchDoc {
    branch: String,
    commit: String,
    worktree: String,
    target: String,
    passed: bool,
    checks: Vec<Ran>,
    setup_failed: Option<String>,
    base_broken: Vec<String>,
}

#[derive(Serialize)]
struct Doc {
    passed: bool,
    branches: Vec<BranchDoc>,
}

/// Runs `verify`.
pub fn run(env: &Env, args: &VerifyArgs, out: &mut Output) -> Result<Exit> {
    env.print_notes(out);
    let cfg = env.loaded.require()?;
    let base = env.loaded.base_name()?;
    let branches = if args.branches.is_empty() {
        vec![env.current_branch()?]
    } else {
        args.branches.clone()
    };
    // Refuse before running anything: a missing branch or one with uncommitted changes.
    let mut places = Vec::new();
    for b in &branches {
        let tip = env
            .tip_of(b)?
            .ok_or_else(|| PawError::refused(format!("no branch `{b}`")))?;
        match place(env, b)? {
            Place::Dirty(wt, files) => {
                return Err(PawError::refused(format!(
                    "{b} has uncommitted changes in {} ({}); a result must belong to a commit: commit them, then verify",
                    wt.display(),
                    crate::util::names(&files)
                )));
            }
            Place::Untracked(wt, files) => {
                return Err(PawError::refused(format!(
                    "{b} has untracked files in {} ({}), which the checks would see and the commit wouldn't have: commit, ignore or delete them, then verify",
                    wt.display(),
                    crate::util::names(&files)
                )));
            }
            Place::Gone(wt) => {
                return Err(PawError::refused(format!("{b}: {}", gone(&wt))));
            }
            Place::Stopped(wt) => {
                return Err(PawError::refused(format!("{b}: {}", stopped(&wt))));
            }
            p => places.push((b.clone(), tip, p)),
        }
    }
    let mut docs = Vec::new();
    for (b, tip, p) in places {
        let kind = env.kind_of(&b)?.unwrap_or(None);
        let target = cfg.land_target(kind.as_deref(), &base);
        let gate = cfg.gate_for(kind.as_deref());
        let checks = checks_to_run(gate.as_deref(), args.check.as_deref(), &cfg.verify.checks)
            .map_err(PawError::refused)?;
        let (wt, scratch_rec) = if let Place::Clean(wt) = p {
            (wt, None)
        } else {
            let rec = scratch(env, &b)?;
            (PathBuf::from(&rec.path), Some(rec))
        };
        let vars = env.check_vars(&b, kind.as_deref(), &target);
        let input = GateInput {
            wt: &wt,
            branch: &b,
            commit: &tip,
            checks: &checks,
            vars: vars.clone(),
            changed: &[],
            reuse_fail: false,
        };
        let result = run_gate(env, &input, out);
        if let Some(rec) = &scratch_rec {
            tear_down(env, rec, true, None)?;
        }
        let run = result?;
        let broken = if run.passed() || run.setup_failed.is_some() {
            Vec::new()
        } else {
            on_base(env, &target, &run, &checks, &vars, out)?
        };
        print_branch(&b, &tip, &wt, &run, &broken, out);
        docs.push(BranchDoc {
            branch: b,
            commit: tip,
            worktree: wt.display().to_string(),
            target,
            passed: run.passed(),
            setup_failed: run.setup_failed.clone(),
            checks: run.checks,
            base_broken: broken,
        });
    }
    let passed = docs.iter().all(|d| d.passed);
    out.doc(&Doc {
        passed,
        branches: docs,
    });
    Ok(if passed {
        Exit::Done
    } else {
        Exit::StoppedShort
    })
}

/// The failed checks that fail on the target's tip too: from a kept result,
/// else run there in a scratch worktree.
fn on_base(
    env: &Env,
    target: &str,
    run: &GateRun,
    checks: &[(String, Vec<String>)],
    vars: &crate::config::template::Vars,
    out: &mut Output,
) -> Result<Vec<String>> {
    // The target as `land` sees it: the remote's copy in host mode.
    let Some(tip) = env
        .git
        .tip(&crate::app::land::plan::target_ref(env, target))?
    else {
        return Ok(Vec::new());
    };
    let failed = run.failed();
    let cfg = env.loaded.require()?;
    let setup = cfg
        .verify
        .setup
        .as_ref()
        .map(|s| crate::config::template::expand(s, vars, &env.main).0);
    let have = kept(env, &tip)?;
    let missing: Vec<(String, Vec<String>)> = checks
        .iter()
        .filter(|(n, argv)| {
            failed.contains(n)
                && !have.checks.get(n).is_some_and(|k| {
                    reusable(
                        k,
                        &crate::config::template::expand(argv, vars, &env.main).0,
                        setup.as_deref(),
                    )
                })
        })
        .cloned()
        .collect();
    let mut setup_passed = true;
    if !missing.is_empty() {
        out.note(&format!(
            "checking whether {} fails on {target} too",
            missing
                .iter()
                .map(|c| c.0.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
        let (id, path) = new_location(env, target, "scratch-base-")?;
        env.git.worktree_add(&path, None, Some(&tip))?;
        let rec = WorktreeRec {
            id,
            path: path.display().to_string(),
            branch: target.to_string(),
            purpose: "scratch".into(),
            made_worktree: true,
            at: env.clock.now(),
            pid: Some(env.procs.own_pid()),
            ..WorktreeRec::default()
        };
        let result = set_up(env, rec.clone()).and_then(|_| {
            let input = GateInput {
                wt: &path,
                branch: target,
                commit: &tip,
                checks: &missing,
                vars: vars.clone(),
                changed: &[],
                reuse_fail: true,
            };
            run_gate(env, &input, out)
        });
        tear_down(env, &rec, true, None)?;
        setup_passed = result?.setup_failed.is_none();
    }
    let have = kept(env, &tip)?;
    Ok(failed
        .into_iter()
        .filter(|n| base_broken(have.checks.get(n), setup_passed))
        .collect())
}

fn print_branch(
    b: &str,
    tip: &str,
    wt: &std::path::Path,
    run: &GateRun,
    broken: &[String],
    out: &mut Output,
) {
    let short = &tip[..tip.len().min(10)];
    if let Some(why) = &run.setup_failed {
        out.line(&format!("{b} at {short}: {why}"));
        return;
    }
    if run.checks.is_empty() {
        out.line(&format!(
            "{b} at {short}: no checks in the gate (`gate = []`)"
        ));
        return;
    }
    let parts: Vec<String> = run
        .checks
        .iter()
        .map(|c| {
            format!(
                "{} {}{}",
                c.name,
                word(c.outcome),
                if c.reused { " (kept result)" } else { "" }
            )
        })
        .collect();
    out.line(&format!(
        "{b} at {short} in {}: {}",
        wt.display(),
        parts.join(", ")
    ));
    for c in run
        .checks
        .iter()
        .filter(|c| c.outcome != crate::core::verify::Outcome::Pass)
    {
        let note = if broken.contains(&c.name) {
            " — fails on the base too: base broken"
        } else {
            ""
        };
        out.line(&format!("  {} output: {}{note}", c.name, c.log));
    }
}

#[cfg(test)]
mod tests {
    use crate::args::VerifyArgs;
    use crate::testing::{Fakes, GATED, Repo, exits, text};

    #[test]
    fn a_half_done_rebase_is_no_commit_to_check() {
        let r = Repo::new();
        r.config(GATED);
        r.branch("feat/x", "same.txt", "x\n");
        let wt = r.tmp.path().join("wt");
        r.git(&["worktree", "add", "-q", wt.to_str().unwrap(), "feat/x"]);
        r.write("same.txt", "main\n");
        r.commit_all("base moves");
        let f = Fakes::default();
        let env = r.env(&f);
        let onto = r.tip("main");
        env.git.rebase(&wt, &onto, None).unwrap();
        let (mut out, _cap) = text();
        let args = VerifyArgs {
            branches: vec!["feat/x".into()],
            ..VerifyArgs::default()
        };
        let err = super::run(&env, &args, &mut out).unwrap_err();
        assert!(err.to_string().contains("under way"), "{err}");
        assert!(f.procs.ran(&["run-tests"]).is_empty());
    }

    fn verify(r: &Repo, f: &Fakes) {
        let (mut out, _cap) = text();
        let args = VerifyArgs {
            branches: vec!["feat/x".into()],
            ..VerifyArgs::default()
        };
        super::run(&r.env(f), &args, &mut out).unwrap();
    }

    fn checked_out() -> (Repo, std::path::PathBuf) {
        let r = Repo::new();
        r.config(GATED);
        r.branch("feat/x", "x.txt", "x\n");
        let wt = r.tmp.path().join("wt");
        r.git(&["worktree", "add", "-q", wt.to_str().unwrap(), "feat/x"]);
        (r, wt)
    }

    #[test]
    fn a_result_is_not_kept_when_a_file_was_edited_while_the_checks_ran() {
        let (r, wt) = checked_out();
        let f = Fakes::default();
        let file = wt.join("x.txt");
        f.procs.on(&["run-tests"], move |_, _| {
            std::fs::write(&file, "typed\n").unwrap();
            exits(0, "")
        });
        verify(&r, &f);
        r.git_in(&wt, &["checkout", "-q", "--", "x.txt"]);
        verify(&r, &f);
        assert_eq!(f.procs.ran(&["run-tests"]).len(), 2);
    }

    #[test]
    fn a_result_is_not_kept_when_a_commit_was_made_while_the_checks_ran() {
        let (r, wt) = checked_out();
        let old = r.tip("feat/x");
        let r = std::rc::Rc::new(r);
        let f = Fakes::default();
        let repo = std::rc::Rc::clone(&r);
        let dir = wt.clone();
        f.procs.on(&["run-tests"], move |_, _| {
            repo.git_in(&dir, &["commit", "-q", "--allow-empty", "-m", "late"]);
            exits(0, "")
        });
        verify(&r, &f);
        assert_ne!(r.tip("feat/x"), old);
        r.git_in(&wt, &["reset", "-q", "--hard", &old]);
        verify(&r, &f);
        assert_eq!(f.procs.ran(&["run-tests"]).len(), 2);
    }

    #[test]
    fn the_committed_config_says_which_checks_run() {
        let (r, _wt) = checked_out();
        let edited = GATED.replace("gate = [\"test\"]", "gate = []");
        assert_ne!(edited, GATED);
        r.write(".git-paw/config.toml", &edited);
        let f = Fakes::default();
        verify(&r, &f);
        assert_eq!(f.procs.ran(&["run-tests"]).len(), 1);
    }
}
