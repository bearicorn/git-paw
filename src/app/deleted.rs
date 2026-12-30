//! Deleted branches, whose last commit stays for a while as
//! `refs/paw/deleted/<when>/<branch>`, so a mistake can be undone. So does what a
//! `--base` left out of one, as `refs/paw/left-out/<when>/<branch>/<commit>` until
//! that is deleted.

use crate::app::Env;
use crate::app::records::{BranchRec, Starts};
use crate::error::Result;
use crate::util::arg;

const KEPT: &str = "refs/paw/deleted/";
const LEFT: &str = "refs/paw/left-out/";
const DAY: u64 = 86_400;
/// After a branch's name: as it was before `--base` left a part of it out.
const WHOLE: &str = ".whole";

/// Keeps `b`, at `tip`, as it is before a landing leaves a part of it out.
pub fn keep_whole(env: &Env, b: &str, tip: &str) -> Result<()> {
    if env.loaded.config.land.keep_deleted_days == 0 {
        return Ok(());
    }
    let name = format!("{LEFT}{}/{b}/{tip}", env.clock.now());
    env.git.update_ref(&name, tip, None)
}

/// A name under one of those two places: when that was, and the rest.
fn split(name: &str) -> Option<(u64, &str)> {
    let rest = [KEPT, LEFT].iter().find_map(|at| name.strip_prefix(at))?;
    let (when, rest) = rest.split_once('/')?;
    Some((when.parse().ok()?, rest))
}

/// The branch that a name under [`LEFT`] is of, and its commit.
fn left_of(name: &str) -> Option<(&str, &str)> {
    split(name)?.1.rsplit_once('/')
}

/// Deletes that kept copy when the branch still has all of it: the landing put it
/// back, or never got to it.
pub fn drop_whole(env: &Env, b: &str, tip: &str) -> Result<()> {
    let now = env.tip_of(b)?;
    if !now.is_some_and(|now| env.git.is_ancestor(tip, &now).unwrap_or(false)) {
        return Ok(());
    }
    for name in env.git.refs(LEFT)? {
        if left_of(&name) == Some((b, tip)) {
            env.git.delete_ref(&name)?;
        }
    }
    Ok(())
}

/// How to bring back what `--base` left out of `b`, one command for each time;
/// nothing when `[land] keep_deleted_days` is 0.
pub fn left_out(env: &Env, b: &str) -> Result<String> {
    if env.loaded.config.land.keep_deleted_days == 0 {
        return Ok(String::new());
    }
    let names = env.git.refs(LEFT)?;
    let of = names.iter().filter_map(|name| left_of(name));
    let say = |(n, (_, at)): (usize, (&str, &str))| {
        let nth = if n > 0 {
            (n + 1).to_string()
        } else {
            String::new()
        };
        let make = make(&format!("{b}{WHOLE}{nth}"), at);
        format!(", and {make} brings back what `--base` left out of it")
    };
    Ok(of.filter(|(of, _)| *of == b).enumerate().map(say).collect())
}

fn make(b: &str, at: &str) -> String {
    format!("`git branch {} {}`", arg(b), &at[..at.len().min(10)])
}

/// Moves what was left out of the branches that `goes` picks to where the last commits
/// of deleted branches are kept, or deletes it when those aren't kept.
fn move_left_out(env: &Env, goes: impl Fn(&str) -> bool) -> Result<()> {
    for name in env.git.refs(LEFT)? {
        let Some((b, at)) = left_of(&name).filter(|(b, _)| goes(b)) else {
            continue;
        };
        if env.loaded.config.land.keep_deleted_days > 0 {
            let to = format!("{KEPT}{}/{b}{WHOLE}-{at}", env.clock.now());
            env.git.update_ref(&to, at, None)?;
        }
        env.git.delete_ref(&name)?;
    }
    Ok(())
}

/// Deletes a branch at `tip` and gives, in words, how to bring it back, and what
/// a `--base` left out of it; nothing when `[land] keep_deleted_days` is 0.
pub fn delete(env: &Env, b: &str, tip: &str) -> Result<Option<String>> {
    let days = env.loaded.config.land.keep_deleted_days;
    let left = left_out(env, b)?;
    if days > 0 {
        let name = format!("{KEPT}{}/{b}", env.clock.now());
        env.git.update_ref(&name, tip, None)?;
    }
    Starts::forget(env, b)?;
    env.git.delete_branch(b)?;
    // Last, so that the next `clean` still names it when this one had to stop. It also
    // moves what can't be moved now.
    let _ = move_left_out(env, |of| of == b);
    let back = make(b, tip);
    Ok((days > 0).then(|| format!("for {days} days {back} brings it back{left}")))
}

/// Lets go of the commits kept for longer than that; returns of how many
/// branches. What was left out of a branch that is gone stays as long from now on;
/// one that git-paw still has a record of waits for the `clean` that names it.
pub fn drop_old(env: &Env) -> Result<usize> {
    let keep = u64::from(env.loaded.config.land.keep_deleted_days) * DAY;
    let here = env.git.branches()?;
    let known = |b: &str| BranchRec::exists(&*env.store, b).unwrap_or(true);
    move_left_out(env, |b| {
        keep == 0 || !(here.iter().any(|x| x.name == b) || known(b))
    })?;
    let old = |name: &String| {
        split(name).is_some_and(|(at, _)| at.saturating_add(keep) <= env.clock.now())
    };
    let mut dropped = 0;
    for name in env.git.refs(KEPT)?.iter().filter(|name| old(name)) {
        env.git.delete_ref(name)?;
        dropped += usize::from(!name.contains(WHOLE));
    }
    Ok(dropped)
}
