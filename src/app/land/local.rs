//! Local mode: rebase where the branch is, gate the rebased commit, and move
//! the target only by fast-forward.

use std::collections::BTreeMap;
use std::path::PathBuf;

use super::attempt::{Journaled, Want, prepare, stop_on_signal, submodules};
use super::plan::{Item, Plan};
use super::{Outcome, Went, each, on_merged, replaced_for, short, tip_before};
use crate::app::Env;
use crate::app::records::{BranchRec, Landed, LandedRec};
use crate::app::worktree::{gone, stopped};
use crate::args::LandArgs;
use crate::core::land::Ending;
use crate::error::Result;
use crate::output::Output;
use crate::ports::Sha;

const NO_GATE: &str = "no gate configured, so a rebased commit can't land: set `[verify] gate` to the checks that must pass (`gate = []` for none)";

/// Lands each branch in the plan's order.
pub(super) fn land(env: &Env, args: &LandArgs, plan: &Plan, out: &mut Output) -> Result<Went> {
    each(
        env,
        plan,
        &mut |item, j, from, out| one(env, args, item, j, from, out),
        out,
    )
}

/// Where the target is checked out, or the hold when it can't move there from
/// `from` to `to`: a rebase of it is under way, or files that changes have
/// uncommitted changes.
fn in_the_way(
    env: &Env,
    item: &Item,
    from: &str,
    to: &str,
) -> Result<std::result::Result<Option<PathBuf>, Outcome>> {
    let target = Some(&item.target);
    let Some(at) = env
        .git
        .worktrees()?
        .into_iter()
        .find(|w| w.branch.as_ref() == target || w.stopped.as_ref() == target)
    else {
        return Ok(Ok(None));
    };
    let why = match (at.prunable, &at.stopped) {
        (true, _) => Some(gone(&at.path)),
        (_, Some(_)) => Some(stopped(&at.path)),
        _ => None,
    };
    if let Some(why) = why {
        let why = format!("{} can't move: {why}", item.target);
        return Ok(Err(Outcome::held(&item.branch, why)));
    }
    let mut dirty = env.git.dirty_paths(&at.path, false)?;
    if !dirty.is_empty() {
        let changes = env.git.changed_paths(from, to)?;
        dirty.retain(|d| changes.contains(d));
    }
    Ok(if dirty.is_empty() {
        Ok(Some(at.path))
    } else {
        Err(blocked(env, item, &at.path, dirty))
    })
}

fn blocked(env: &Env, item: &Item, at: &std::path::Path, files: Vec<String>) -> Outcome {
    let mut o = Outcome::held(
        &item.branch,
        format!(
            "{} is checked out in {} with uncommitted changes to files this landing changes; commit or set them aside, then land again{}",
            item.target,
            at.display(),
            submodules(env, at, &files)
        ),
    );
    o.files = files;
    o
}

/// Fast-forwards the target from `was` to `tip`, where it is checked out or as
/// a ref; the inner error is the hold.
fn forward(
    env: &Env,
    item: &Item,
    was: &Sha,
    tip: &Sha,
) -> Result<std::result::Result<(), Outcome>> {
    let target_ref = format!("refs/heads/{}", item.target);
    let done = match in_the_way(env, item, was, tip)? {
        Err(o) => return Ok(Err(o)),
        Ok(Some(at)) => env.git.merge_ff(&at, tip),
        Ok(None) => env.git.update_ref(&target_ref, tip, Some(was)),
    };
    let Err(e) = done else { return Ok(Ok(())) };
    let why = if env.git.tip(&target_ref)?.as_ref() == Some(was) {
        format!("{} couldn't be fast-forwarded: {e}", item.target)
    } else {
        format!("{} moved while its checks ran; land again", item.target)
    };
    Ok(Err(Outcome::held(&item.branch, why)))
}

fn one<'e>(
    env: &'e Env,
    args: &LandArgs,
    item: &Item,
    j: &mut Journaled<'e>,
    from: &BTreeMap<String, Sha>,
    out: &mut Output,
) -> Result<Outcome> {
    let cfg = env.loaded.require()?;
    let b = item.branch.as_str();
    let old = env.tip_of(b)?.unwrap_or_default();
    let target_ref = format!("refs/heads/{}", item.target);
    let Some(target_tip) = env.git.tip(&target_ref)? else {
        return Ok(Outcome::held(
            b,
            format!("its target {} doesn't exist", item.target),
        ));
    };
    // The target may have every commit of it under other ids, such as through
    // a child that landed first.
    if env.git.is_ancestor(&old, &target_tip)? || has_all(env, &target_tip, &old)? {
        let replaced = replaced_for(env, b, &old)?;
        record_landed(env, item, &old, (None, replaced), "already in target")?;
        return Ok(Outcome::new(
            b,
            "landed",
            format!("{} already has it", item.target),
            Ending::Done,
        ));
    }
    // Known before the gate runs, so nobody waits for it in vain.
    let base = env.git.merge_base(&target_tip, &old)?;
    if let Err(o) = in_the_way(env, item, base.as_deref().unwrap_or(&old), &old)? {
        return super::hold_as_is(env, o, &old);
    }
    // Rebase onto the target unless the branch already sits on it; a stacked
    // branch whose parent was rebased here skips the parent's old commits.
    let mut parent_old = None;
    if let Some(p) = &item.parent {
        parent_old = match from.get(p) {
            Some(was) if env.git.is_ancestor(was, &old)? => Some(was.clone()),
            // It went on since, or was rebased by hand.
            _ => tip_before(env, p, b, &old)?,
        };
    }
    if parent_old.is_none() {
        parent_old = landed_under(env, item, from, &old, &target_tip)?;
    }
    let rebase = parent_old.is_some() || !env.git.is_ancestor(&target_tip, &old)?;
    let want = Want {
        old: &old,
        onto: rebase.then_some((target_tip.as_str(), item.target.as_str())),
        upstream: parent_old.as_deref(),
        checks: cfg.gate_for(item.branch_type.as_deref()),
        no_gate: NO_GATE,
        force: args.force,
    };
    let a = match prepare(env, item, j, want, out)? {
        Ok(a) => a,
        Err(o) => return Ok(o),
    };
    let tip = a.tip.clone();
    // Slow after many amends: once the target moved, a stop would lose it.
    let replaced = replaced_for(env, b, &tip)?;
    stop_on_signal(env)?;
    let moved = forward(env, item, &target_tip, &tip)?;
    if let Err(mut o) = moved {
        o.detail
            .push_str(" (the branch stays rebased, and its gate's result is kept)");
        return a.leave(o, out);
    }
    a.landed(out)?;
    let before = (tip != old).then(|| old.clone());
    record_landed(env, item, &tip, (before, replaced), "fast-forward")?;
    let mut o = Outcome::new(
        b,
        "landed",
        format!("{} fast-forwarded to {}", item.target, short(&tip)),
        Ending::Done,
    );
    let copy = format!("{}/{b}", cfg.land.remote);
    if env
        .git
        .tip(&format!("refs/remotes/{copy}"))?
        .is_some_and(|r| r != tip)
    {
        o.next.push(if tip == old {
            format!("its remote copy {copy} is behind it")
        } else {
            format!(
                "its remote copy {copy} is now stale: it has the commits from before the rebase"
            )
        });
    }
    o.tip = Some(tip);
    Ok(o)
}

/// The newest commit under a branch that is in one `land` rebased and landed: up
/// to there its commits are that branch's, which the target has already. Of a
/// branch that had more commits by then, that goes for this run only (`from`
/// has the tips it rebased): later, the target may have undone them.
pub(super) fn landed_under(
    env: &Env,
    item: &Item,
    from: &BTreeMap<String, Sha>,
    old: &str,
    target: &str,
) -> Result<Option<Sha>> {
    let within = |a: &str, b: &str| env.git.is_ancestor(a, b).unwrap_or(false);
    let all = Landed::load(&*env.store)?.list;
    let before = all
        .into_iter()
        .rev()
        .filter(|l| l.target == item.target)
        .take(50);
    let own = env.git.commits(old, &[target.to_string()])?;
    let its = env
        .git
        .past()?
        .remove(&item.branch)
        .unwrap_or_default()
        .made;
    let mut found: Vec<Sha> = Vec::new();
    for l in before {
        // A rebase of the target gives what landed there other ids.
        let there = within(&l.tip, target);
        let counts = if there {
            !within(&l.tip, old)
        } else {
            // Of a squash no commit tells whether the target took it back.
            own.contains(&l.tip)
                && (l.how == "squashed" || env.git.lacking(target, &l.tip, None)? == 0)
        };
        if !counts {
            continue;
        }
        // What this one made itself stays, whoever amended it since.
        let was = l.replaced.into_iter().filter(|sha| !its.contains(sha));
        let tips = was.chain([l.tip]);
        let mut starts: Vec<Sha> = tips.filter(|was| own.contains(was)).collect();
        if let Some(was) = l.from
            && let Some(at) = env.git.merge_base(&was, old)?
            && (at == was || from.values().any(|f| *f == was))
            && !within(&at, target)
        {
            starts.push(at);
        }
        found.extend(starts);
    }
    found.extend(on_merged(env, &item.branch, old, (&item.target, target))?);
    let mut newest: Option<Sha> = None;
    for at in found.into_iter().filter(|at| at != old) {
        if newest.as_ref().is_none_or(|n| within(n, &at)) {
            newest = Some(at);
        }
    }
    Ok(newest)
}

/// Whether a target has each commit up to `tip`, under any id, and all of that
/// work still.
fn has_all(env: &Env, target: &str, tip: &str) -> Result<bool> {
    let with = |x: &str| env.git.merge_tree(target, x).map(|m| m.tree);
    Ok(env.git.lacking(target, tip, None)? == 0 && with(tip)? == with(target)?)
}

/// Records a landing at `tip`, with the tip before its rebase and those
/// replaced earlier.
fn record_landed(
    env: &Env,
    item: &Item,
    tip: &str,
    (from, (replaced, given_up)): (Option<Sha>, (Vec<Sha>, Vec<Sha>)),
    how: &str,
) -> Result<()> {
    let mut rec = BranchRec::load(&*env.store, &item.branch)?;
    (rec.landed, rec.cleaned) = (true, false);
    rec.landed_tip = Some(tip.to_string());
    (rec.hold, rec.into) = (None, None);
    rec.target = Some(item.target.clone());
    rec.save(&*env.store)?;
    Landed::add(
        &*env.store,
        LandedRec {
            branch: item.branch.clone(),
            tip: tip.to_string(),
            from,
            replaced,
            given_up,
            target: item.target.clone(),
            stacked: false,
            how: how.to_string(),
            request: None,
            at: env.clock.now(),
        },
    )
}
