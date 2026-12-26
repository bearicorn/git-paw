//! Deleted branches, whose last commit stays for a while as
//! `refs/paw/deleted/<when>/<branch>`, so a mistake can be undone.

use crate::app::Env;
use crate::error::Result;
use crate::util::arg;

const KEPT: &str = "refs/paw/deleted/";
const DAY: u64 = 86_400;

/// Deletes a branch at `tip` and gives, in words, how to bring it back; nothing
/// when `[land] keep_deleted_days` is 0.
pub fn delete(env: &Env, b: &str, tip: &str) -> Result<Option<String>> {
    let days = env.loaded.config.land.keep_deleted_days;
    if days > 0 {
        let name = format!("{KEPT}{}/{b}", env.clock.now());
        env.git.update_ref(&name, tip, None)?;
    }
    env.git.delete_branch(b)?;
    let short = &tip[..tip.len().min(10)];
    Ok((days > 0).then(|| {
        format!(
            "for {days} days `git branch {} {short}` brings it back",
            arg(b)
        )
    }))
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
            dropped += 1;
        }
    }
    Ok(dropped)
}
