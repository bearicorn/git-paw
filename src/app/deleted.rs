//! Deleted branches, whose last commit stays for a while as
//! `refs/paw/deleted/<when>/<branch>`, so a mistake can be undone. So does what a
//! `--base` left out of one, as `refs/paw/left-out/<when>/<branch>/<commit>` until
//! that is deleted.

use crate::app::Env;
use crate::app::records::Starts;
use crate::error::Result;
use crate::ports::Sha;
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

/// Deletes a branch at `tip` and gives, in words, how to bring it back, and what
/// a `--base` left out of it; nothing when `[land] keep_deleted_days` is 0.
pub fn delete(env: &Env, b: &str, tip: &str) -> Result<Option<String>> {
    let days = env.loaded.config.land.keep_deleted_days;
    let mut names = env.git.refs(LEFT)?;
    names.retain(|name| left_of(name).is_some_and(|(of, _)| of == b));
    let within = |a: &str, b: &str| env.git.is_ancestor(a, b).unwrap_or(false);
    let mut whole: Vec<Sha> = Vec::new();
    for (_, at) in names.iter().rev().filter_map(|name| left_of(name)) {
        if !within(at, tip) && !whole.iter().any(|later| within(at, later)) {
            whole.push(at.into());
        }
    }
    let make = |b: &str, at: &str| format!("`git branch {} {}`", arg(b), &at[..at.len().min(10)]);
    let mut back = format!("for {days} days {} brings it back", make(b, tip));
    if days > 0 {
        let name = format!("{KEPT}{}/{b}", env.clock.now());
        env.git.update_ref(&name, tip, None)?;
        for (n, at) in whole.iter().rev().enumerate() {
            let nth = if n > 0 {
                (n + 1).to_string()
            } else {
                String::new()
            };
            env.git
                .update_ref(&format!("{name}{WHOLE}{nth}"), at, None)?;
            let left = make(&format!("{b}{WHOLE}{nth}"), at);
            back = format!("{back}, and {left} what `--base` left out of it");
        }
    }
    env.git.delete_branch(b)?;
    Starts::forget(env, b)?;
    for name in &names {
        env.git.delete_ref(name)?;
    }
    Ok((days > 0).then_some(back))
}

/// Lets go of the commits kept for longer than that; returns of how many
/// branches.
pub fn drop_old(env: &Env) -> Result<usize> {
    let keep = u64::from(env.loaded.config.land.keep_deleted_days) * DAY;
    let old = |name: &String| {
        split(name).is_some_and(|(at, _)| at.saturating_add(keep) <= env.clock.now())
    };
    let mut dropped = 0;
    for name in env.git.refs(KEPT)?.iter().filter(|name| old(name)) {
        env.git.delete_ref(name)?;
        dropped += usize::from(!name.contains(WHOLE));
    }
    let here = env.git.branches()?;
    for name in env.git.refs(LEFT)?.iter().filter(|name| old(name)) {
        let there = |(b, _): (&str, &str)| here.iter().any(|x| x.name == b);
        if !left_of(name).is_some_and(there) {
            env.git.delete_ref(name)?;
        }
    }
    Ok(dropped)
}
