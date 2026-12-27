//! Deleted branches, whose last commit stays for a while as
//! `refs/paw/deleted/<when>/<branch>`, so a mistake can be undone.

use crate::app::Env;
use crate::app::land::own::{cut, known};
use crate::error::Result;
use crate::util::arg;

const KEPT: &str = "refs/paw/deleted/";
const DAY: u64 = 86_400;
/// After a branch's name: as it was before `--base` left a part of it out.
const WHOLE: &str = ".whole";

/// Deletes a branch at `tip` and gives, in words, how to bring it back, and what
/// a `--base` left out of it; nothing when `[land] keep_deleted_days` is 0.
pub fn delete(env: &Env, b: &str, tip: &str) -> Result<Option<String>> {
    let days = env.loaded.config.land.keep_deleted_days;
    let whole = known(env, b)?.filter(cut).map(|k| k.tip);
    let whole = whole.filter(|at| at != tip && env.git.tip(at).is_ok_and(|t| t.is_some()));
    let name = format!("{KEPT}{}/{b}", env.clock.now());
    if days > 0 {
        env.git.update_ref(&name, tip, None)?;
        if let Some(at) = &whole {
            env.git.update_ref(&format!("{name}{WHOLE}"), at, None)?;
        }
    }
    env.git.delete_branch(b)?;
    let make = |b: &str, at: &str| format!("`git branch {} {}`", arg(b), &at[..at.len().min(10)]);
    let mut back = format!("for {days} days {} brings it back", make(b, tip));
    if let Some(at) = &whole {
        let whole = make(&format!("{b}{WHOLE}"), at);
        back = format!("{back}, and {whole} what `--base` left out of it");
    }
    Ok((days > 0).then_some(back))
}

/// Lets go of the commits kept for longer than that; returns of how many
/// branches.
pub fn drop_old(env: &Env) -> Result<usize> {
    let keep = u64::from(env.loaded.config.land.keep_deleted_days) * DAY;
    let mut dropped = 0;
    for name in env.git.refs(KEPT)? {
        let when = name[KEPT.len()..].split('/').next();
        let when: Option<u64> = when.and_then(|w| w.parse().ok());
        if when.is_some_and(|at| at.saturating_add(keep) <= env.clock.now()) {
            env.git.delete_ref(&name)?;
            dropped += usize::from(!name.ends_with(WHOLE));
        }
    }
    Ok(dropped)
}
