//! Host mode: work from the remote, push with a lease, open one request per
//! branch, and on later runs notice merges, restack and retarget.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::Serialize;

use super::attempt::{Journaled, Want, prepare, stop_on_signal};
use super::own::{left_at, whose};
use super::plan::{Item, Plan, add_undone, lasting, on_record, only_tried, target_ref, targets};
use super::type_target;
use super::{Outcome, Went, each, has_work, hold, hold_as_is, short};
use crate::app::Env;
use crate::app::records::{BranchRec, Landed, LandedRec, ReqRec, know_login, logins};
use crate::app::worktree::{Place, gone, in_use, place, stopped, touched};
use crate::args::LandArgs;
use crate::config::HostChecks;
use crate::config::template::{Vars, expand};
use crate::core::land::{Ending, HostAction, HostFacts, host_action};
use crate::core::own::{lost, worked};
use crate::core::requests::{Known, Pick, Request, State, parse, pick};
use crate::error::{PawError, Result};
use crate::output::Output;
use crate::ports::{Lease, RunOpts, RunOutput, Sha};
use crate::util::{arg, strip_controls};

const NO_GATE: &str = "no gate configured, so a rebased commit can't be pushed: set `[verify] gate` (`gate = []` for none), or `[land] checks = \"none\"` when the request's CI is the gate";

/// How long a host command may take.
const HOST_TIMEOUT: Duration = Duration::from_mins(2);

/// Lands each branch in the plan's order.
pub(super) fn land(env: &Env, args: &LandArgs, plan: &Plan, out: &mut Output) -> Result<Went> {
    if env.loaded.require()?.land.state.is_none() {
        return Err(PawError::refused(
            "host mode needs `[land] state` to read requests: set `host = \"github\"` or `\"gitlab\"`, or the commands themselves",
        ));
    }
    each(
        env,
        plan,
        &mut |item, j, from, out| one(env, args, item, j, from, out),
        out,
    )
}

/// Runs a host command; the inner error is why it failed.
fn run_cmd(
    env: &Env,
    argv: &[String],
    branch: &str,
    target: &str,
) -> Result<std::result::Result<RunOutput, String>> {
    if env.host_silent.get() {
        return Ok(Err(format!("no answer in {} s", HOST_TIMEOUT.as_secs())));
    }
    let mut vars = Vars::new();
    vars.insert("branch", branch.to_string());
    vars.insert("target", target.to_string());
    let (argv, _) = expand(argv, &vars, &env.main);
    let ran = env.procs.run(
        &argv,
        &RunOpts {
            cwd: Some(env.main.clone()),
            timeout: Some(HOST_TIMEOUT),
            ..RunOpts::default()
        },
    );
    stop_on_signal(env)?;
    Ok(match ran {
        Ok(r) if r.ok() => Ok(r),
        Ok(r) if r.timed_out => {
            env.host_silent.set(true);
            Err(format!("no answer in {} s", HOST_TIMEOUT.as_secs()))
        }
        Ok(r) => {
            let said = [r.stderr.trim(), r.stdout.trim()];
            Err(match said.iter().find(|s| !s.is_empty()) {
                Some(s) => strip_controls(s),
                None => format!("`{}` said nothing", argv.join(" ")),
            })
        }
        Err(e) => Err(e.to_string()),
    })
}

/// The branch's request, from `[land] state`; the inner error is what to
/// tell the person. A request already recorded as merged is not read again:
/// the branch has had new work since.
pub fn request_of(
    env: &Env,
    b: &str,
    target: &str,
    rec: &BranchRec,
    tip: &str,
) -> Result<std::result::Result<Pick, String>> {
    read_request(env, b, target, rec, tip, false)
}

/// [`request_of`], and for a `below`, a branch another is built on, also a
/// request git-paw has no record of, such as one from another clone.
fn read_request(
    env: &Env,
    b: &str,
    target: &str,
    rec: &BranchRec,
    tip: &str,
    below: bool,
) -> Result<std::result::Result<Pick, String>> {
    let Some(state) = &env.loaded.config.land.state else {
        return Ok(Ok(Pick::None));
    };
    let r = match run_cmd(env, state, b, target)? {
        Ok(r) => r,
        Err(why) => return Ok(Err(format!("`[land] state` failed: {why}"))),
    };
    let mut reqs = match parse(&r.stdout) {
        Ok(l) => l,
        Err(e) => return Ok(Err(e)),
    };
    reqs.retain(|q| match &q.id {
        Some(id) => !rec.merged_requests.contains(id),
        None => !(rec.landed && q.state == State::Merged),
    });
    let followed = rec.request.as_ref().filter(|q| {
        q.id.as_ref()
            .is_none_or(|id| !rec.merged_requests.contains(id))
    });
    let me = logins(env)?;
    let mut pushed = rec.pushed.clone();
    let unsent = below && pushed.is_empty();
    if unsent {
        // A name can be used again: what is here has to hold that commit,
        // unless the remote copy, which would have brought it, is gone.
        if let Err(why) = env
            .git
            .fetch(&env.loaded.config.land.remote, &[b.to_string()])
        {
            stop_on_signal(env)?;
            return Ok(Err(format!("{b} couldn't be fetched: {why}")));
        }
        let copy = copy_of(env, b)?;
        let gone = copy.is_none();
        // Someone added to it before it merged. One with no work of its own
        // may be a new branch of that name.
        let base = target_ref(env, &env.loaded.base_name()?);
        let began = |h: &str, tip: &str| {
            let not = std::slice::from_ref(&base);
            env.git.is_ancestor(tip, h).unwrap_or(false)
                && env.git.commits(tip, not).is_ok_and(|c| !c.is_empty())
        };
        let mut here = vec![copy];
        here.push(Some(tip.to_string()).filter(|t| !t.is_empty()));
        here.retain(Option::is_some);
        let held = |h: &Sha| {
            let mut at = here.iter().flatten();
            here.is_empty()
                || (gone && !env.git.tip(h).is_ok_and(|t| t.is_some()))
                || at.any(|t| env.git.is_ancestor(h, t).unwrap_or(false))
                || (gone && began(h, tip))
        };
        // The newest comes first in a host's list, and last in this one.
        let own = reqs.iter().rev().filter(|q| q.fork != Some(true));
        pushed.extend(own.filter_map(|q| q.head.clone()).filter(held));
    }
    let known = Known {
        id: followed.and_then(|q| q.id.as_deref()),
        url: followed.and_then(|q| q.url.as_deref()),
        target: Some(target),
        pushed: &pushed,
        me: &me,
    };
    let copy = copy_of(env, b)?;
    // Another clone's push may have taken it past what is here.
    let in_history = |h: &str| {
        env.git.is_ancestor(h, tip).unwrap_or(false)
            || copy.as_deref() == Some(h) && env.git.is_ancestor(tip, h).unwrap_or(false)
    };
    let picked = pick(&reqs, &known, &in_history);
    reqs.retain(|q| q.fork != Some(true));
    Ok(Ok(match picked {
        // It has requests, though nothing tells which one is this branch's.
        Pick::None if unsent && !reqs.is_empty() => Pick::Several(reqs),
        p => p,
    }))
}

/// Which local commit a merged request took in, and how many commits the
/// branch gained since; `None` when nothing here tells. It goes by the
/// request's head, else, for one this clone never fetched, by the head last
/// seen on the host, else by the last commit that surely was pushed.
pub fn what_merged(
    env: &Env,
    rec: &BranchRec,
    req: &Request,
    local: &str,
    target_tip: Option<&str>,
) -> Result<Option<(Sha, usize)>> {
    let seen = rec.request.as_ref().filter(|q| q.is(req));
    let sent = rec
        .pushed
        .iter()
        .rev()
        .find(|p| rec.unsure.as_ref() != Some(p));
    let heads = [req.head.as_ref(), seen.and_then(|q| q.head.as_ref()), sent];
    for head in heads.into_iter().flatten() {
        if env.git.tip(head)?.is_none() {
            continue;
        }
        let mut since = env.git.lacking(head, local, target_tip)?;
        // Restacked elsewhere, it merged without its parent's commits.
        if let Some(under) = &rec.parent_tip
            && env.git.tip(under)?.is_some()
            && env.git.is_ancestor(under, local)?
        {
            since = since.min(env.git.lacking(head, local, Some(under))?);
        }
        return Ok(Some(if since == 0 || env.git.is_ancestor(local, head)? {
            (local.to_string(), 0)
        } else {
            (head.clone(), since)
        }));
    }
    Ok(None)
}

/// Whether a merge into `into` only takes the branch as far as that branch
/// goes itself: any branch but one the config names or a person chose for it.
fn passes_through(env: &Env, rec: &BranchRec, into: &str) -> bool {
    let chosen = rec.target.as_deref() == Some(into) && !rec.found && !rec.was_on(into);
    !chosen && !targets(env).contains(into)
}

/// Whether git-paw has nothing on record that says what `into` is.
fn unknown(env: &Env, rec: &BranchRec, into: &str) -> Result<bool> {
    let landed = Landed::load(&*env.store)?.list;
    Ok(!rec.was_on(into)
        && !BranchRec::exists(&*env.store, into)?
        && !landed.iter().any(|l| l.branch == into))
}

/// Whether `into`, which the branch's request merged into, is a parent rather
/// than a target: of a branch nothing here knows, only the host can tell, by a
/// request of its own. The inner error is why that isn't known.
pub(super) fn is_parent(
    env: &Env,
    rec: &BranchRec,
    into: &str,
) -> Result<std::result::Result<bool, String>> {
    if !passes_through(env, rec, into) {
        return Ok(Ok(false));
    }
    if !unknown(env, rec, into)? {
        return Ok(Ok(true));
    }
    let (base, none) = (env.loaded.base_name()?, BranchRec::load(&*env.store, into)?);
    let at = env.tip_of(into)?.unwrap_or_default();
    Ok(read_request(env, into, &base, &none, &at, true)?.map(|p| p != Pick::None))
}

/// Whether the work of a branch, now at `tip`, went on from the branch its
/// request merged into. On a target of its own it has arrived, and so it has on
/// a branch git-paw knows nothing of that has no request itself. Any other
/// branch, such as its parent, has to hold that work and go on itself. The
/// inner error is why that isn't known yet.
pub fn went_on(
    env: &Env,
    rec: &BranchRec,
    q: &Request,
    tip: &str,
) -> Result<std::result::Result<bool, String>> {
    follow(env, rec, q, tip, &mut Vec::new())
}

/// [`went_on`], past the branches in `seen`.
fn follow(
    env: &Env,
    rec: &BranchRec,
    q: &Request,
    tip: &str,
    seen: &mut Vec<String>,
) -> Result<std::result::Result<bool, String>> {
    let Some(into) = q.target.as_ref().or(rec.target.as_ref()) else {
        return Ok(Ok(true));
    };
    if !passes_through(env, rec, into) {
        return Ok(Ok(true));
    }
    let unknown = unknown(env, rec, into)?;
    if seen.contains(into) {
        return Ok(Err(format!(
            "it merged into {into}, which merged back into a branch on top of it"
        )));
    }
    seen.push(into.clone());
    let base = env.loaded.base_name()?;
    let (mut merged, mut open) = (false, false);
    let mut below = BranchRec::load(&*env.store, into)?;
    let landings = Landed::load(&*env.store)?.list;
    if let Some(l) = landings.iter().rev().find(|l| l.branch == *into) {
        // Its own record may be cleaned away.
        merged = true;
        below.landed_head = below.landed_head.or_else(|| Some(l.tip.clone()));
        below.target = below.target.or_else(|| Some(l.target.clone()));
    }
    let recorded = BranchRec::exists(&*env.store, into)?;
    if !below.landed && (recorded || !merged) {
        let at = env.tip_of(into)?.unwrap_or_default();
        match read_request(env, into, &base, &below, &at, true)? {
            Ok(Pick::One(r, _)) if r.state == State::Merged => {
                // What it merged into may be such a branch as well.
                match follow(env, &below, &r, &at, seen)? {
                    Ok(true) => merged = true,
                    Ok(false) => {
                        return Ok(Err(format!(
                            "it merged into {into}, whose own request led nowhere: {}",
                            land_first(env, into)?
                        )));
                    }
                    Err(why) => return Ok(Err(why)),
                }
                (below.target, below.landed_head) = (r.target, r.head);
            }
            Ok(Pick::One(r, _)) => (merged, open) = (false, r.state == State::Open),
            // One without a request of its own is where someone sent it.
            Ok(Pick::None) if unknown && copy_of(env, into)?.is_some() => return Ok(Ok(true)),
            // Pushed, and its request still to be opened.
            Ok(Pick::None) => (merged, open) = (false, recorded),
            Ok(_) => (merged, open) = (false, false),
            Err(why) => {
                return Ok(Err(format!(
                    "it merged into {into}, and whether that went on isn't known: {why}"
                )));
            }
        }
    }
    let mut ends = vec![base];
    ends.extend(below.target.clone().filter(|_| merged));
    ends.extend(open.then(|| into.clone()));
    if let Err(why) = env.git.fetch(&env.loaded.config.land.remote, &ends) {
        stop_on_signal(env)?;
        return Ok(Err(format!(
            "it merged into {into}, but not fetched: {why}"
        )));
    }
    let mut by: Vec<Sha> = below.landed_head.filter(|_| merged).into_iter().collect();
    for b in &ends {
        by.extend(copy_of(env, b)?);
    }
    let here = |h: &&Sha| env.git.tip(h).is_ok_and(|t| t.is_some());
    let tip = q.head.as_ref().filter(here).map_or(tip, String::as_str);
    if env.git.tip(tip)?.is_none() {
        return Ok(Err(format!(
            "it merged into {into}, at a commit that was never fetched here"
        )));
    }
    for by in by.iter().filter(here) {
        if env.git.took_in(by, tip)? {
            return Ok(Ok(true));
        }
    }
    Ok(Ok(false))
}

/// Why a branch's request brings it no further, so that it needs another one;
/// the inner error holds the branch.
fn dead_end(
    env: &Env,
    rec: &BranchRec,
    r: &Request,
    (local, target): (&str, &str),
    named: bool,
) -> Result<std::result::Result<Option<String>, String>> {
    let b = arg(&rec.branch);
    let into = r.target.as_deref().unwrap_or(target);
    Ok(match r.state {
        State::Merged => match went_on(env, rec, r, local)? {
            Ok(true) => Ok(None),
            Ok(false)
                if lacks_head(env, rec, r, local)? && went_on_there(env, &rec.branch, local)? =>
            {
                let remote = arg(&env.loaded.config.land.remote);
                Err(format!(
                    "its request merged into {into}, which goes no further, with commits this clone lacks: run `git pull --rebase {remote} {b}` in it, then `git paw land {b}`"
                ))
            }
            Ok(false) if lacks_head(env, rec, r, local)? => Err(format!(
                "its request merged into {into}, which goes no further, with commits this clone lacks: add those from {into} to it, then run `git paw clean {b}` and `git paw land {b}` to open a new request"
            )),
            Ok(false) => Ok(Some(format!(
                "its request merged into {into}, which goes no further, and nothing shows its commits on {target}"
            ))),
            Err(why) => Err(why),
        },
        // A host closes a request when the branch it goes into is deleted.
        State::Closed
            if into != target && passes_through(env, rec, into) && !unknown(env, rec, into)? =>
        {
            if named {
                Ok(Some(format!("its request into {into} was closed")))
            } else {
                Err(format!(
                    "its request into {into} was closed: `git paw land {b}` opens a new one into {target}, `git paw clean {b}` gives it up"
                ))
            }
        }
        _ => Ok(None),
    })
}

/// The branch's request, or none, with why, once the one it had is a dead end.
fn past_dead_end(
    env: &Env,
    rec: &mut BranchRec,
    picked: Pick,
    at: (&str, &str),
    named: bool,
) -> Result<std::result::Result<(Pick, Option<String>), String>> {
    let Pick::One(r, _) = picked.clone() else {
        return Ok(Ok((picked, None)));
    };
    Ok(dead_end(env, rec, &r, at, named)?.map(|why| {
        if why.is_none() {
            return (picked, None);
        }
        rec.merged_requests.extend(r.id);
        rec.request = None;
        (Pick::None, why)
    }))
}

/// Whether the remote copy of `b` has commits the branch, at `local`, lacks:
/// another clone went on with it.
fn went_on_there(env: &Env, b: &str, local: &str) -> Result<bool> {
    let copy = copy_of(env, b)?;
    Ok(copy.is_some_and(|c| env.git.lacking(local, &c, None).is_ok_and(|n| n > 0)))
}

/// Whether a merged request held commits of others that the branch, now at
/// `local`, lacks, and its remote copy is gone, so nothing brings them in.
fn lacks_head(env: &Env, rec: &BranchRec, r: &Request, local: &str) -> Result<bool> {
    let Some(head) = r.head.as_ref().filter(|h| !rec.pushed.contains(h)) else {
        return Ok(false);
    };
    if env.git.tip(head)?.is_none() {
        return Ok(true);
    }
    if let Some(copy) = copy_of(env, &rec.branch)?
        && env.git.is_ancestor(head, &copy)?
    {
        return Ok(false);
    }
    Ok(env.git.lacking(local, head, None)? > 0)
}

/// What the plan already knows about a parent it hasn't acted on yet.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Parent {
    /// Its request merged.
    Merged,
    /// It will be rebased.
    Moves,
    /// Neither.
    Stays,
}

/// What host mode found out about one branch, and so what it does.
struct Look {
    rec: BranchRec,
    local: Sha,
    remote_tip: Option<Sha>,
    target: String,
    target_tip: Option<Sha>,
    /// The branch it stays stacked on.
    parent: Option<String>,
    request: Option<Request>,
    /// Rebase only the commits after this one: the rest is its parent's, or
    /// landed before.
    upstream: Option<Sha>,
    merged_tip: Sha,
    /// The merged branches it was stacked on.
    past: Vec<String>,
    /// Its last request took its commits nowhere, so it needs another.
    again: Option<String>,
    action: HostAction,
}

/// What a branch sits on: its parent, or its target once that landed.
struct Below {
    target: String,
    parent: Option<String>,
    parent_merged: bool,
    parent_moved: bool,
    /// The newest commit in its history that isn't its own work.
    upstream: Option<Sha>,
    /// The branches it is or was stacked on.
    under: Vec<String>,
    /// Why it can't go on yet, unless its own request merged.
    wait: Option<String>,
}

/// How to land a branch first, also when only another clone has it.
fn land_first(env: &Env, b: &str) -> Result<String> {
    let q = arg(b);
    Ok(match env.tip_of(b)? {
        Some(_) => format!("land {b} first"),
        None => format!("bring it here with `git paw provision {q}` and land it first"),
    })
}

/// Why a branch on top of a parent has to wait.
enum Stuck {
    /// The parent was closed, or its merge led nowhere.
    Nowhere(String),
    /// What became of it isn't known.
    Unknown(String),
}

/// Asks the host about a parent this landing doesn't take, and notes in its
/// record when it merged and that went on, with the branch it merged into when
/// that is a parent nothing here knew. The inner error is why the branch on
/// top has to wait.
fn ask_about(
    env: &Env,
    prec: &mut BranchRec,
) -> Result<std::result::Result<Option<String>, Stuck>> {
    let p = prec.branch.clone();
    let base = env.loaded.base_name()?;
    let at = env.tip_of(&p)?.unwrap_or_default();
    let r = match read_request(env, &p, &base, prec, &at, true)? {
        Ok(Pick::One(r, _)) => r,
        Ok(_) => return Ok(Ok(None)),
        Err(why) => {
            let why = format!("whether {p} merged isn't known: {why}");
            return Ok(Err(Stuck::Unknown(why)));
        }
    };
    if r.state == State::Closed {
        let q = arg(&p);
        if !BranchRec::exists(&*env.store, &p)? {
            return Ok(Err(Stuck::Nowhere(format!(
                "its request goes into {p}, whose own request was closed: reopen that one on the host, or send this branch elsewhere, with the commits of {p} it is built on, with `git paw land <branch> --into <target>`"
            ))));
        }
        let how = if at.is_empty() {
            "reopen that one on the host".to_string()
        } else {
            format!("`git paw land {q}` says how that goes on")
        };
        return Ok(Err(Stuck::Nowhere(format!(
            "it is stacked on {p}, whose request was closed: {how}, or give it up with `git paw clean {q}`, and this branch goes to its own target with the commits of {p} it is built on"
        ))));
    }
    if r.state != State::Merged {
        return Ok(Ok(None));
    }
    match went_on(env, prec, &r, &at)? {
        Ok(true) => {}
        Ok(false) => {
            return Ok(Err(Stuck::Nowhere(format!(
                "it is stacked on {p}, whose own request led nowhere: {}",
                land_first(env, &p)?
            ))));
        }
        Err(why) => {
            let why = format!("it is stacked on {p}: {why}");
            return Ok(Err(Stuck::Unknown(why)));
        }
    }
    // It may have merged after this run's fetch.
    let into = r.target.or(prec.target.clone()).unwrap_or(base);
    let remote = &env.loaded.config.land.remote;
    if let Err(why) = env.git.fetch(remote, std::slice::from_ref(&into)) {
        stop_on_signal(env)?;
        let why = format!("{p} merged, but not fetched: {why}");
        return Ok(Err(Stuck::Unknown(why)));
    }
    let new = unknown(env, prec, &into)?;
    let parent = match is_parent(env, prec, &into)? {
        Ok(parent) => parent,
        Err(why) => return Ok(Err(Stuck::Unknown(why))),
    };
    if parent {
        prec.on(&into);
    }
    prec.landed_tip = prec.landed_tip.take().or(r.head);
    (prec.landed, prec.target) = (true, Some(into.clone()));
    Ok(Ok((parent && new).then_some(into)))
}

/// Whether all that the branch at `local` holds of a parent merged with it.
fn all_merged(env: &Env, parent: &BranchRec, local: &str) -> Result<bool> {
    let (Some(merged), Some(tip)) = (&parent.landed_tip, env.tip_of(&parent.branch)?) else {
        return Ok(false);
    };
    let shared = env.git.merge_base(&tip, local)?;
    Ok(parent.landed && shared.is_some_and(|s| env.git.is_ancestor(&s, merged).unwrap_or(false)))
}

/// The nearest branch a branch at `local` is built on that merged where it goes,
/// though this clone never landed it; else why that isn't known.
fn merged_under(env: &Env, item: &Item, local: &str) -> Result<(Option<String>, Option<String>)> {
    let mut near: Option<(String, Sha)> = None;
    let mut wait = None;
    for p in item.past.iter().chain(&item.carries) {
        // A name of the remote's is no branch here.
        if targets(env).contains(p) || env.tip_of(p)?.is_none() {
            continue;
        }
        let mut prec = BranchRec::load(&*env.store, p)?;
        match ask_about(env, &mut prec)? {
            Ok(_) => {}
            Err(why) => {
                // One that led nowhere is no parent here.
                wait = wait.or(match why {
                    Stuck::Unknown(why) => Some(why),
                    Stuck::Nowhere(_) => None,
                });
                continue;
            }
        }
        if prec.target.as_ref() != Some(&item.target) || !all_merged(env, &prec, local)? {
            continue;
        }
        let tip = env.tip_of(p)?.unwrap_or_default();
        if let Some(at) = env.git.merge_base(&tip, local)?
            && match &near {
                Some((_, was)) => env.git.is_ancestor(was, &at)?,
                None => true,
            }
        {
            near = Some((p.clone(), at));
        }
    }
    Ok((near.map(|(p, _)| p), wait))
}

/// Notes that the branches stacked on one that landed aren't stacked on what it
/// is now: more work, or another branch under its name.
fn leave_landed(env: &Env, prec: &BranchRec) -> Result<()> {
    for mut rec in BranchRec::all(&*env.store)? {
        if prec.landed && rec.parent.as_ref() == Some(&prec.branch) && !rec.landed {
            rec.on(&prec.branch);
            rec.parent = None;
            rec.target = rec.target.filter(|t| *t != prec.branch);
            rec.save(&*env.store)?;
        }
    }
    Ok(())
}

fn below(
    env: &Env,
    item: &Item,
    rec: &BranchRec,
    local: &str,
    known: &BTreeMap<String, Parent>,
    from: &BTreeMap<String, Sha>,
) -> Result<Below> {
    // One with no record was given up, but for one only this run found.
    let new = rec.parent.clone().filter(|p| !rec.was_on.contains(p));
    let on_record = match new {
        Some(p) => Some(p),
        None => on_record(env, rec)?.filter(|_| !rec.landed),
    };
    let mut on = Below {
        target: item.target.clone(),
        parent: item.parent.clone().or(on_record),
        parent_merged: false,
        parent_moved: false,
        upstream: None,
        under: Vec::new(),
        wait: None,
    };
    // Built on one this clone never landed: it may have merged all the same,
    // where this one goes.
    if on.parent.is_none() {
        (on.parent, on.wait) = merged_under(env, item, local)?;
    }
    let mut bases = vec![rec.parent_tip.clone()];
    // A parent that merged into a branch under it leaves this one on that.
    while let Some(p) = on.parent.clone().filter(|p| !on.under.contains(p)) {
        on.under.push(p.clone());
        bases.extend(left_at(env, &p, local)?.into_iter().map(Some));
        let mut prec = BranchRec::load(&*env.store, &p)?;
        let mut found = None;
        if !prec.landed && !known.contains_key(&p) {
            match ask_about(env, &mut prec)? {
                Ok(new) => found = new,
                Err(Stuck::Unknown(why) | Stuck::Nowhere(why)) => {
                    on.wait = Some(why.replace("<branch>", &arg(&item.branch)));
                }
            }
        }
        if prec.landed || known.get(&p) == Some(&Parent::Merged) {
            on.parent_merged = true;
            bases.extend([prec.landed_tip.clone(), prec.pushed.last().cloned()]);
            let base = env.loaded.base_name()?;
            on.target = prec.target.clone().unwrap_or(base);
            on.parent = None;
            if prec.was_on(&on.target) && !targets(env).contains(&on.target) {
                // Once on record here, one without a record was given up.
                let new = found.is_some_and(|p| !rec.was_on(&p));
                if new || BranchRec::exists(&*env.store, &on.target)? {
                    on.parent = Some(on.target.clone());
                } else {
                    on.target = type_target(env, &item.branch)?;
                }
            }
            continue;
        }
        // A merge of the base its host added changes nothing for the
        // branches on top.
        let at = copy_of(env, &p)?;
        let under = match (&at, copy_of(env, &env.loaded.base_name()?)?) {
            (Some(tip), Some(base)) => Some(env.git.under_merges_of(tip, &[base])?),
            _ => None,
        };
        on.parent_moved = known.get(&p) == Some(&Parent::Moves)
            || (rec.parent_tip.is_some() && at != rec.parent_tip && under != rec.parent_tip);
        bases.extend([from.get(&p).cloned(), env.tip_of(&p)?]);
        on.target = p;
        break;
    }
    if on.parent.is_some() && !on.parent_merged {
        let back = |at: &Sha| given_back(env, (&item.branch, local), at, &on.target);
        bases.retain(|at| !at.as_ref().is_some_and(|at| back(at).unwrap_or(false)));
    }
    let within = |a: &str, b: &str| env.git.is_ancestor(a, b).unwrap_or(false);
    // One it was never on record for may have landed there before it.
    let onto = target_ref(env, &on.target);
    bases.push(landed_there(env, rec, &on.target, local)?);
    if env.git.tip(&onto)?.is_some() {
        let (tip, kind) = (local.to_string(), item.branch_type.as_deref());
        let (to, said) = ((on.target.as_str(), kind), item.said.clone());
        bases.push(whose(env, (&item.branch, &tip), to, (&[], &[]), said)?.base);
    }
    for sha in bases.into_iter().flatten() {
        // A parent that went on since is in it only up to where they part.
        let Some(sha) = env.git.merge_base(&sha, local).unwrap_or(None) else {
            continue;
        };
        if sha != local && on.upstream.as_ref().is_none_or(|up| within(up, &sha)) {
            on.upstream = Some(sha);
        }
    }
    Ok(on)
}

/// Whether work made on `b`, now at `tip`, was in its parent `p` for a while, by
/// `at`, and isn't any more: then that is its own again.
fn given_back(env: &Env, (b, tip): (&str, &str), at: &Sha, p: &str) -> Result<bool> {
    let now = super::own::head(p);
    let Some(at) = &env.git.merge_base(at, tip)? else {
        return Ok(false);
    };
    if env.git.tip(&now)?.is_none() {
        return Ok(false);
    }
    let log = env.git.log_of(&super::own::head(b))?;
    let mut held = env
        .git
        .history(std::slice::from_ref(at), std::slice::from_ref(&now))?;
    held.retain(|c| log.iter().any(|s| s.at == c.sha && worked(&s.why)));
    if held.is_empty() {
        return Ok(false);
    }
    let has = env.git.history(&[now], std::slice::from_ref(at))?;
    Ok(!lost(&held, &has).is_empty())
}

/// What the branch at `local` landed before, when it is still in it and on
/// `target`, or `target` has its work: another one may never have got it.
fn landed_there(env: &Env, rec: &BranchRec, target: &str, local: &str) -> Result<Option<Sha>> {
    let Some(tip) = rec.landed_tip.clone() else {
        return Ok(None);
    };
    let same = rec.target.as_deref() == Some(target);
    if same && env.git.is_ancestor(&tip, local).unwrap_or(false) {
        return Ok(Some(tip));
    }
    let Some(at) = env.git.tip(&target_ref(env, target))? else {
        return Ok(None);
    };
    let now = env.git.merge_tree(&at, &at)?.tree;
    let has = |sha: &str| Ok::<_, PawError>(env.git.merge_tree(&at, sha)?.tree == now);
    // Amended since, what stays of it is still there, unless that was undone.
    if env.git.tip(&tip)?.is_some() && has(&tip)? {
        return Ok(Some(tip));
    }
    // It may have landed here first, and then been rebased onto the other one,
    // whose own commits this one lacks.
    let other = rec.target.as_ref().filter(|_| !same);
    let other = other.map(|t| env.git.merge_base(&target_ref(env, t), &tip));
    let Some(under) = other.and_then(|b| b.unwrap_or(None)).filter(|b| *b != tip) else {
        return Ok(None);
    };
    let all = Landed::load(&*env.store)?.list.into_iter().rev();
    for l in all.filter(|l| l.branch == rec.branch && l.target == target) {
        if env.git.tip(&l.tip)?.is_some()
            && env.git.lacking(&l.tip, &tip, Some(&under))? == 0
            && has(&l.tip)?
        {
            return Ok(Some(tip));
        }
    }
    Ok(None)
}

/// The branch an open request goes into when that is neither the target nor a
/// branch git-paw has on record, and the branch at `local` holds commits of it
/// or is new to this clone; true with it when it is a parent, of a stack made in
/// another clone or by hand. The inner error is why that isn't known.
fn found_parent(
    env: &Env,
    rec: &BranchRec,
    picked: &Pick,
    on: &Below,
    local: &str,
) -> Result<std::result::Result<Option<(String, bool)>, String>> {
    let open = match picked {
        Pick::One(r, _) if r.state == State::Open => r.target.clone(),
        _ => None,
    };
    // One found before may have a request of its own by now.
    let Some(into) = open.filter(|t| {
        let there = !rec.found && *t == on.target;
        let placed = on.parent.is_some() || there || targets(env).contains(t);
        !placed && (rec.found || rec.was_on(t) || rec.target.as_ref() != Some(t))
    }) else {
        return Ok(Ok(None));
    };
    if rec.was_on(&into) && !BranchRec::exists(&*env.store, &into)? {
        // Given up.
        return Ok(Ok(None));
    }
    let remote = &env.loaded.config.land.remote;
    let both = [into.clone(), on.target.clone()];
    if let Err(why) = env.git.fetch(remote, &both) {
        stop_on_signal(env)?;
        let why = format!("its request goes into {into}, which couldn't be fetched: {why}");
        return Ok(Err(why));
    }
    let Some(copy) = copy_of(env, &into)? else {
        return Ok(Ok(None));
    };
    let shared = match env.git.merge_base(&copy, local)? {
        Some(at) => match copy_of(env, &on.target)? {
            Some(t) => !env.git.is_ancestor(&at, &t)?,
            None => true,
        },
        None => false,
    };
    // Rewritten since, a parent shares nothing with a branch new to this clone.
    // Whoever sent it elsewhere on purpose looks the same: it stays there.
    let new = (rec.found || rec.target.is_none()) && !rec.was_on(&into);
    if !(shared || new) {
        return Ok(Ok(None));
    }
    let known = BranchRec::load(&*env.store, &into)?;
    let merged = if rec.was_on(&into) {
        None
    } else if known.landed {
        Some(known.landed_tip)
    } else if !unknown(env, rec, &into)? {
        None
    } else {
        let at = env.tip_of(&into)?.unwrap_or_default();
        match read_request(env, &into, &on.target, &known, &at, true)? {
            Ok(Pick::None) => return Ok(Ok(Some((into, false)))),
            Ok(Pick::One(r, _)) if r.state == State::Merged => Some(r.head),
            Ok(_) => None,
            Err(why) => return Ok(Err(why)),
        }
    };
    // One released before, such as `epic`, isn't a parent that merged: it went
    // on since, or this branch holds none of what it brought.
    let parent = match merged {
        None => true,
        Some(Some(head)) if shared && env.git.tip(&head)?.is_some() => {
            let mut not = vec![head];
            not.extend(copy_of(env, &on.target)?);
            env.git.commits(&copy, &not)?.is_empty()
        }
        Some(_) => false,
    };
    Ok(Ok(Some((into, parent))))
}

/// The commit under the merges a host put on a branch's remote copy, now at
/// `at`, to bring it up to date with what it goes into.
fn under_host_merges(
    env: &Env,
    rec: &BranchRec,
    at: &str,
    target_tip: Option<&Sha>,
) -> Result<Sha> {
    let merged_in = match target_tip {
        Some(t) => Some(t.clone()),
        None => copy_of(env, &env.loaded.base_name()?)?,
    };
    let mut known: Vec<Sha> = merged_in.into_iter().collect();
    known.extend(rec.parent_tip.clone());
    if let Some(p) = &rec.parent {
        // The host may have merged a parent as it was before it moved.
        let p = BranchRec::load(&*env.store, p)?;
        known.extend(p.pushed);
        known.extend(p.replaced);
        known.extend(p.landed_head);
    }
    env.git.under_merges_of(at, &known)
}

/// A branch's tip on the remote, as last fetched.
fn copy_of(env: &Env, b: &str) -> Result<Option<Sha>> {
    let remote = &env.loaded.config.land.remote;
    env.git.tip(&format!("refs/remotes/{remote}/{b}"))
}

/// What a branch sits on and its request, whose target can name a parent
/// nothing here has on record; `rec` notes each branch it is or was stacked on.
fn sits(
    env: &Env,
    args: &LandArgs,
    item: &Item,
    (rec, local): (&mut BranchRec, &str),
    (known, from): (&BTreeMap<String, Parent>, &BTreeMap<String, Sha>),
    picked: Option<Pick>,
) -> Result<std::result::Result<(Below, Pick), String>> {
    if item.found {
        (rec.target, rec.found) = (Some(item.target.clone()), true);
    }
    let mut on = below(env, item, rec, local, known, from)?;
    let picked = match picked.map_or_else(
        || request_of(env, &item.branch, &on.target, rec, local),
        |p| Ok(Ok(p)),
    )? {
        Ok(p) => p,
        Err(why) => return Ok(Err(why)),
    };
    if args.into.is_none() {
        match found_parent(env, rec, &picked, &on, local)? {
            Ok(None) => {}
            Ok(Some((p, true))) => {
                (rec.parent, rec.found) = (Some(p), false);
                on = below(env, item, rec, local, known, from)?;
            }
            Ok(Some((target, false))) => {
                (rec.target, rec.found) = (Some(target.clone()), true);
                let there = Item {
                    target,
                    ..item.clone()
                };
                on = below(env, &there, rec, local, known, from)?;
            }
            Err(why) => return Ok(Err(why)),
        }
    }
    if let Pick::One(r, _) = &picked
        && r.state == State::Open
        && r.target.is_some()
        && r.target == on.parent
    {
        rec.parent.clone_from(&on.parent);
    }
    for p in &on.under {
        rec.on(p);
    }
    Ok(Ok((on, picked)))
}

/// How many commits `land` pushed someone took out of the remote copy since,
/// that `local` still has. The second in `there` is the first, that copy, without
/// the host's own merges.
fn taken_out(
    env: &Env,
    rec: &BranchRec,
    there: Option<(&Sha, &Sha)>,
    (local, target): (&str, Option<&Sha>),
) -> Result<usize> {
    let sent = rec.pushed.last().filter(|_| rec.unsure.is_none());
    let (Some((whole, copy)), Some(sent)) = (there, sent) else {
        return Ok(0);
    };
    // The last push may have been of such a merge itself.
    if env.git.is_ancestor(sent, whole).unwrap_or(false) {
        return Ok(0);
    }
    // Put back to an earlier push, it isn't in the history of the last one when
    // that was rebased.
    let back = rec.pushed.contains(copy) || env.git.is_ancestor(copy, sent).unwrap_or(false);
    if copy == sent || !back {
        return Ok(0);
    }
    let mut not = vec![copy.clone()];
    not.extend(target.cloned());
    let mut gone = 0;
    for sha in env.git.commits(sent, &not)? {
        let under = format!("{sha}^");
        let lacks = |at: &str| env.git.lacking(at, &sha, Some(&under));
        // A first commit has nothing under it.
        if env.git.tip(&under)?.is_some() && lacks(copy)? > 0 && lacks(local)? == 0 {
            gone += 1;
        }
    }
    Ok(gone)
}

/// The remote copy without the merges a host made on it, and how many of its
/// commits `local` lacks.
fn beyond(
    env: &Env,
    rec: &BranchRec,
    copy: Option<&Sha>,
    local: &str,
    target: Option<&Sha>,
) -> Result<(Option<Sha>, usize)> {
    let Some(copy) = copy else {
        return Ok((None, 0));
    };
    let under = under_host_merges(env, rec, copy, target)?;
    let lacking = env.git.lacking(local, &under, target.map(String::as_str))?;
    Ok((Some(under), lacking))
}

/// Looks at one branch: its request (`picked`, or read from the host now), its
/// remote copy and its parent, and what follows from them.
fn look(
    env: &Env,
    args: &LandArgs,
    item: &Item,
    known: &BTreeMap<String, Parent>,
    from: &BTreeMap<String, Sha>,
    picked: Option<Pick>,
) -> Result<std::result::Result<Look, String>> {
    let b = item.branch.as_str();
    let mut rec = BranchRec::load(&*env.store, b)?;
    let local = env.tip_of(b)?.unwrap_or_default();
    let had_landed = rec.landed;
    let (on, picked) = match sits(env, args, item, (&mut rec, &local), (known, from), picked)? {
        Ok(at) => at,
        Err(why) => return Ok(Err(why)),
    };
    let target = on.target;
    let named = args.branches.iter().any(|x| x == b);
    let (picked, again) = match past_dead_end(env, &mut rec, picked, (&local, &target), named)? {
        Ok(next) => next,
        Err(why) => return Ok(Err(why)),
    };
    let request = match &picked {
        Pick::One(r, _) => Some(r.clone()),
        _ => None,
    };
    let done = request.as_ref().is_some_and(|r| r.state == State::Merged);
    if let Some(why) = on.wait.filter(|_| !done) {
        return Ok(Err(why));
    }
    let target_tip = copy_of(env, &target)?;
    let (merged_tip, since_merge) = match request.as_ref().filter(|r| r.state == State::Merged) {
        Some(r) => match what_merged(env, &rec, r, &local, target_tip.as_deref())? {
            Some(m) => m,
            None => {
                return Ok(Err(format!(
                    "request {} merged, but not which of this branch's commits it took in: that commit was never fetched here. If it took in all of them, delete the branch with `git branch -D {}`; else put the rest on a branch of its own",
                    r.label(),
                    arg(b)
                )));
            }
        },
        None => (local.clone(), 0),
    };
    if let Some(r) = &request {
        let opened = rec.request.as_ref().is_some_and(|q| q.opened && q.is(r));
        rec.request = Some(ReqRec::of(r, opened));
    }
    let within = |a: &str, b: &str| env.git.is_ancestor(a, b).unwrap_or(false);
    // A parent this landing is about to push has an old remote copy, or none yet.
    let moves = known.get(&target) == Some(&Parent::Moves);
    let sits_on = match &target_tip {
        Some(t) if !moves => Some(t.clone()),
        _ => env.tip_of(&target)?,
    };
    let remote_tip = copy_of(env, b)?;
    if remote_tip.is_some() && remote_tip == rec.unsure {
        rec.unsure = None;
    }
    let (under, lacking) = beyond(env, &rec, remote_tip.as_ref(), &local, target_tip.as_ref())?;
    let there = remote_tip.as_ref().zip(under.as_ref());
    let taken_out = taken_out(env, &rec, there, (&local, target_tip.as_ref()))?;
    let has_target = sits_on.is_some_and(|t| within(&t, &local));
    // Rebased by hand already, or in another clone.
    let sent = remote_tip.as_ref() == Some(&local);
    let done = has_target
        && match (&on.upstream, &target_tip) {
            (Some(start), Some(t)) => within(start, t),
            (start, _) => start.is_none() && !sent,
        };
    // On its target already, but with work under its own that isn't there.
    let extra = has_target && !sent && on.upstream.is_some() && target_tip.is_some();
    let action = host_action(&HostFacts {
        pick: Some(picked),
        pushed: rec.pushed.clone(),
        fresh: had_landed || rec.pushed.is_empty(),
        remote_behind_local: remote_tip.as_ref().is_some_and(|r| within(r, &local)),
        local_behind_remote: under
            .as_ref()
            .is_some_and(|u| *u != local && within(&local, u)),
        remote: remote_tip.clone(),
        remote_under: under,
        lacking,
        taken_out,
        has_target,
        local: local.clone(),
        parent_merged: (on.parent_merged || extra || args.base.is_some()) && !done,
        parent_moved: on.parent_moved && (sent || !done),
        since_merge,
        named: item.named,
        rewrite_remote: args.rewrite_remote,
    });
    let open = request.as_ref().is_some_and(|r| r.state == State::Open);
    let at = (local.as_str(), remote_tip.as_deref(), open);
    let action = unless_shared(env, b, &target, at, action)?;
    Ok(Ok(Look {
        rec,
        local,
        remote_tip,
        target,
        target_tip,
        parent: on.parent,
        past: on.under.into_iter().filter(|_| on.parent_merged).collect(),
        request,
        upstream: on.upstream,
        merged_tip,
        again,
        action,
    }))
}

/// The step for a branch, now at `local` and on the remote at `copy`, unless it
/// rebases one that others land on, or pushes commits there that nobody
/// reviewed: an open request of its own (`open`) shows them, though not to
/// those who start from a branch the config names.
fn unless_shared(
    env: &Env,
    b: &str,
    target: &str,
    (local, copy, open): (&str, Option<&str>, bool),
    action: HostAction,
) -> Result<HostAction> {
    let remote = &env.loaded.config.land.remote;
    let named = targets(env).contains(b);
    let forward = matches!(action, HostAction::FastForward { .. });
    let rebase = matches!(action, HostAction::Push { rebase: true, .. });
    if named && (forward || rebase) {
        let within = |a: &str, b: &str| env.git.is_ancestor(a, b).unwrap_or(false);
        // The target was merged in on the host already.
        if let Some(copy) = copy.filter(|copy| *copy != local && within(local, copy))
            && within(&target_ref(env, target), copy)
        {
            return Ok(HostAction::FastForward { to: copy.into() });
        }
    }
    if !matches!(action, HostAction::Push { .. }) {
        return Ok(action);
    }
    if rebase && named {
        let reason = if env.loaded.base_name()? == b {
            format!(
                "it is the default branch, so it isn't rebased onto {remote}/{target}: take it into {target} instead, from a branch of its own that starts there and merges {remote}/{b}"
            )
        } else {
            format!(
                "other branches land on it, so it isn't rebased onto {remote}/{target}: merge {remote}/{target} into it first, and push it"
            )
        };
        return Ok(HostAction::Hold { reason });
    }
    if let Some(copy) = copy
        && (named || !open && lasting(env, b)?)
    {
        let more = env.git.commits(local, &[copy.to_string()])?.len();
        if more > 0 {
            let q = arg(b);
            let reason = format!(
                "other branches land on it, and {remote}/{b} lacks {more} commit(s) it has here, which would get there unreviewed: land those from a branch of their own, or push them yourself with `git push {remote} {q}`"
            );
            return Ok(HostAction::Hold { reason });
        }
    }
    Ok(action)
}

impl Look {
    /// The target its open request should move to, when it has another.
    fn retarget(&self) -> Option<&str> {
        let r = self.request.as_ref()?;
        let at = r.target.as_deref()?;
        (r.state == State::Open && at != self.target).then_some(self.target.as_str())
    }

    fn approved(&self) -> bool {
        self.request
            .as_ref()
            .is_some_and(|r| r.review.as_deref() == Some("approved"))
    }
}

/// What a landing will do with a branch, for the plan.
#[derive(Debug, Clone, Serialize)]
pub struct HostStep {
    /// The step.
    pub step: HostAction,
    /// The step in words.
    pub text: String,
    /// Its request's link.
    pub request: Option<String>,
    /// The branch its request is moved to.
    pub retarget: Option<String>,
    /// It rewrites a request someone approved.
    pub rewrites_approved: bool,
}

/// Notes on `item` which commits its request will show, and which stay out.
fn note_commits(env: &Env, item: &mut Item, l: &Look, moves: bool) -> Result<()> {
    let kind = item.branch_type.as_deref();
    let (to, said) = ((l.target.as_str(), kind), item.said.clone());
    if matches!(l.action, HostAction::FastForward { .. }) {
        // The same landing can rebase it after that.
        let w = whose(env, (&item.branch, &l.local), to, (&[], &[]), said)?;
        (item.cut, item.base) = (w.cut, w.base);
        return Ok(());
    }
    let HostAction::Push { rebase, .. } = &l.action else {
        return Ok(());
    };
    // A parent this landing is about to push (`moves`) has an old remote copy, or
    // none yet.
    let mut not = Vec::new();
    let mut places = [target_ref(env, &l.target), super::own::head(&l.target)];
    if moves {
        places.reverse();
    }
    for at in places {
        if not.is_empty() && env.git.tip(&at)?.is_some() {
            not.push(at);
        }
    }
    item.base = l.upstream.clone().filter(|_| *rebase);
    if let Some(start) = &item.base {
        item.leaves_out = env.git.history(std::slice::from_ref(start), &not)?;
        item.leaves_out.retain(|c| !c.merge());
    }
    not.extend(item.base.clone());
    item.commits = env.git.history(std::slice::from_ref(&l.local), &not)?;
    item.commits.retain(|c| !c.merge());
    let w = whose(env, (&item.branch, &l.local), to, (&[], &[]), said)?;
    item.cut = w.cut;
    item.empty = w.nothing && item.base.is_none() && l.rec.pushed.is_empty();
    add_undone(item, w.undone);
    if !targets(env).contains(&item.branch) {
        item.asks = w.asks;
    }
    only_tried(env, item)
}

/// What a step means for the branches stacked on this one.
fn note_step(known: &mut BTreeMap<String, Parent>, b: &str, step: &HostAction) {
    let then = match step {
        HostAction::Landed { .. } => Parent::Merged,
        HostAction::FastForward { .. }
        | HostAction::Push { rebase: true, .. }
        | HostAction::Push { open: false, .. } => Parent::Moves,
        // Its children say themselves why it can't go on.
        HostAction::Hold { .. } => return,
        _ => Parent::Stays,
    };
    known.insert(b.to_string(), then);
}

/// What `land` would do with a branch whose request was read already, or, as
/// the inner error, why that isn't known. Call it for a parent before its child.
pub fn next_action(
    env: &Env,
    item: &Item,
    picked: Pick,
    known: &mut BTreeMap<String, Parent>,
) -> Result<std::result::Result<HostAction, String>> {
    let args = LandArgs::default();
    let seen = look(env, &args, item, known, &BTreeMap::new(), Some(picked))?;
    Ok(seen.map(|l| {
        note_step(known, &item.branch, &l.action);
        l.action
    }))
}

/// Looks ahead at one branch, noting in `known` what that means for the
/// branches stacked on it.
pub(super) fn plan_step(
    env: &Env,
    args: &LandArgs,
    item: &mut Item,
    known: &mut BTreeMap<String, Parent>,
) -> Result<HostStep> {
    let remote = &env.loaded.config.land.remote;
    let b = &item.branch.clone();
    let l = match look(env, args, item, known, &BTreeMap::new(), None)? {
        Ok(l) => l,
        Err(reason) => {
            return Ok(HostStep {
                text: format!("held: {reason}"),
                step: HostAction::Hold { reason },
                request: None,
                retarget: None,
                rewrites_approved: false,
            });
        }
    };
    note_step(known, b, &l.action);
    let sent = l.target != item.target && l.rec.target.as_ref() == Some(&l.target);
    if item.parent.is_none() && (l.parent.is_some() || sent) {
        (item.target, item.parent) = (l.target.clone(), l.parent.clone());
        item.why = "its request goes there".into();
        item.carries.retain(|_| l.parent.is_none());
        item.found = sent && l.rec.found;
    }
    (item.past, item.carries) = (item.carries.drain(..)).partition(|c| l.past.contains(c));
    let moves = known.get(&l.target) == Some(&Parent::Moves);
    note_commits(env, item, &l, moves)?;
    let (mut parts, mut rewrites) = (Vec::<String>::new(), false);
    match &l.action {
        HostAction::Landed { since, .. } => {
            parts.push("its request merged: record it as landed".into());
            let own = format!("{since} commit(s) since need a request of their own");
            parts.extend((*since > 0).then_some(own));
        }
        HostAction::Hold { reason } => parts.push(format!("held: {reason}")),
        HostAction::Diverged { commits } => parts.push(format!(
            "held: {remote}/{b} has {commits} commit(s) the local branch lacks"
        )),
        HostAction::FastForward { to } => {
            parts.push(format!(
                "fast-forward it to {remote}/{b} at {}, which has commits it lacks, then gate and push it",
                short(to)
            ));
        }
        HostAction::Nothing { reason } => parts.push(format!("nothing to push: request {reason}")),
        HostAction::Push {
            rebase,
            lease,
            rewrites_theirs,
            open,
            drops_merge,
        } => {
            if *rebase {
                parts.push(format!("rebase onto {remote}/{}", l.target));
            }
            parts.push(super::plan::checks_text(env, item));
            match lease {
                Some(old) => {
                    rewrites = l.approved();
                    let notes: String = [
                        (
                            *rewrites_theirs,
                            " (it has commits git-paw didn't push: asks first)",
                        ),
                        (*drops_merge, " (drops the merge the host added)"),
                        (rewrites, " (rewrites an approved request)"),
                    ]
                    .iter()
                    .filter(|(on, _)| *on)
                    .map(|(_, what)| *what)
                    .collect();
                    parts.push(format!(
                        "force-push over {remote}/{b} at {}{notes}",
                        short(old)
                    ));
                }
                None => parts.push("push".into()),
            }
            parts.push(if *open {
                let why = l.again.as_ref().map(|w| format!(" ({w})"));
                format!(
                    "open a request into {}{}",
                    l.target,
                    why.unwrap_or_default()
                )
            } else {
                "update its request".into()
            });
        }
    }
    let retarget = l.retarget().map(str::to_string);
    parts.extend((retarget.iter()).map(|t| format!("retarget its request to {t}")));
    Ok(HostStep {
        text: parts.join(", "),
        request: l.request.as_ref().and_then(|r| r.url.clone()),
        retarget,
        rewrites_approved: rewrites,
        step: l.action,
    })
}

/// Moves a branch that has nothing of its own up to its remote copy; the
/// outcome is why it couldn't.
fn catch_up(
    env: &Env,
    item: &Item,
    l: &Look,
    to: &str,
    out: &mut Output,
) -> Result<Option<Outcome>> {
    let b = item.branch.as_str();
    let copy = format!("{}/{b}", env.loaded.config.land.remote);
    let moved = match place(env, b)? {
        Place::Nowhere => env
            .git
            .update_ref(&format!("refs/heads/{b}"), to, Some(&l.local)),
        Place::Gone(wt) => {
            return hold_as_is(env, Outcome::held(b, gone(&wt)), &l.local).map(Some);
        }
        Place::Stopped(wt) => {
            return Ok(Some(Outcome::in_use(b, stopped(&wt))));
        }
        Place::Dirty(wt, files) => {
            let why = format!(
                "{copy} has commits it lacks, and {} has uncommitted changes: commit or discard them, then land again",
                wt.display()
            );
            let mut o = Outcome::held(b, why);
            o.files = files;
            return hold_as_is(env, o, &l.local).map(Some);
        }
        Place::Clean(wt) | Place::Untracked(wt, _) => {
            if let Some(why) = in_use(env, &wt, b)?.why.filter(|_| !item.named) {
                return Ok(Some(Outcome::in_use(
                    b,
                    format!(
                        "{copy} has commits it lacks, and its worktree looks in use ({why}); land it when its agent is done, or name it"
                    ),
                )));
            }
            env.git.merge_ff(&wt, to)
        }
    };
    if let Err(e) = moved {
        let o = Outcome::held(b, format!("it couldn't be fast-forwarded to {copy}: {e}"));
        return hold_as_is(env, o, &l.local).map(Some);
    }
    touched(env, b)?;
    out.line(&format!(
        "{b}: fast-forwarded to {copy} at {}, which had commits it lacked",
        short(to)
    ));
    Ok(None)
}

/// Holds a branch that lacks commits its remote copy has.
fn diverged(env: &Env, b: &str, l: &Look, commits: usize) -> Result<Outcome> {
    let remote = &env.loaded.config.land.remote;
    let quoted = arg(b);
    let wt = match place(env, b)? {
        Place::Clean(p) | Place::Dirty(p, _) | Place::Untracked(p, _) | Place::Stopped(p) => {
            Some(p)
        }
        Place::Nowhere | Place::Gone(_) => None,
    };
    let copy = copy_of(env, b)?.unwrap_or_default();
    let on = target_ref(env, &l.target);
    // Of a branch that had this name before: pulled, it would conflict.
    if l.request.is_none() && has_work(env, &on, &copy)? {
        let mut o = Outcome::held(
            b,
            format!(
                "{remote}/{b} has {commits} commit(s) the local branch lacks, all on {} already, such as from an earlier branch of that name: delete that copy, or land this work under another name",
                l.target
            ),
        );
        o.next.extend([
            format!("git push {} --delete {quoted}", arg(remote)),
            format!("then: git paw land {quoted}"),
        ]);
        return hold_as_is(env, o, &l.local);
    }
    let why = format!(
        "{remote}/{b} has {commits} commit(s) the local branch lacks: pull them first, since landing would leave them out"
    );
    let mut o = Outcome::held(b, why);
    let at = arg(&wt.as_ref().unwrap_or(&env.main).display().to_string());
    if wt.is_none() {
        // Pulled as it is, that checkout's own branch would take them.
        o.next.push(format!("git -C {at} switch {quoted}"));
    }
    o.next.extend([
        format!("git -C {at} pull --rebase {remote} {quoted}"),
        format!("then: git paw land {quoted}"),
    ]);
    hold_as_is(env, o, &l.local)
}

fn one<'e>(
    env: &'e Env,
    args: &LandArgs,
    item: &Item,
    j: &mut Journaled<'e>,
    from: &BTreeMap<String, Sha>,
    out: &mut Output,
) -> Result<Outcome> {
    let remote = &env.loaded.config.land.remote;
    let b = item.branch.as_str();
    let see = || look(env, args, item, &BTreeMap::new(), from, None);
    let mut seen = see()?;
    if let Ok(l) = &seen
        && let HostAction::FastForward { to } = &l.action
    {
        if let Some(o) = catch_up(env, item, l, to, out)? {
            return Ok(o);
        }
        seen = see()?;
    }
    let l = match seen {
        Ok(l) => l,
        Err(reason) => return hold_as_is(env, Outcome::held(b, reason), &item.tip),
    };
    l.rec.save(&*env.store)?;
    if let Some(p) = &l.parent
        && !BranchRec::exists(&*env.store, p)?
    {
        // From another clone: with a record, `clean` can give it up here.
        BranchRec::load(&*env.store, p)?.save(&*env.store)?;
    }
    know_login(env, l.rec.request.as_ref())?;
    let url = l.request.as_ref().and_then(|r| r.url.clone());
    match l.action.clone() {
        HostAction::Landed { request, since } => {
            let mut o = merged(env, b, &l, request, since)?;
            o.request = url;
            if o.ending == Some(Ending::Held) {
                return hold_as_is(env, o, &l.local);
            }
            Ok(o)
        }
        HostAction::Hold { reason } => {
            let o = Outcome::held(b, reason.replace("<branch>", &arg(b)));
            hold_as_is(env, o, &l.local)
        }
        HostAction::FastForward { .. } => hold_as_is(
            env,
            Outcome::held(b, format!("{remote}/{b} is still moving; land again")),
            &l.local,
        ),
        HostAction::Diverged { commits } => diverged(env, b, &l, commits),
        HostAction::Nothing { reason } => nothing_to_push(env, args, b, &l, &reason),
        HostAction::Push {
            rebase,
            lease,
            rewrites_theirs,
            open,
            drops_merge,
        } => {
            if rewrites_theirs && !may_rewrite(env, b, &l)? {
                return Ok(Outcome::new(
                    b,
                    "skipped",
                    format!(
                        "landing would rewrite {remote}/{b}, which has commits git-paw didn't push; land it with --rewrite-remote to allow that"
                    ),
                    Ending::Declined,
                ));
            }
            let push = Push {
                rebase,
                lease,
                open,
                drops_merge,
            };
            push_one(env, args, item, j, &l, &push, out)
        }
    }
}

/// Leaves an open request that is up to date, but for its target.
fn nothing_to_push(env: &Env, args: &LandArgs, b: &str, l: &Look, reason: &str) -> Result<Outcome> {
    let mut o = match &l.parent {
        Some(p) => Outcome::new(
            b,
            "waiting",
            format!("request {reason}; waits for {p}'s request to merge"),
            Ending::WaitingOnParent,
        ),
        None => Outcome::new(b, "up_to_date", format!("request {reason}"), Ending::Done),
    };
    // What held it on the host is settled.
    let mut rec = l.rec.clone();
    rec.hold = None;
    if let (Some(p), Some(at)) = (&l.parent, &l.target_tip)
        && rec.pushed.is_empty()
        && env.git.is_ancestor(at, &l.local)?
    {
        // Stacked in another clone: this one has to know it too.
        (rec.parent, rec.target) = (Some(p.clone()), Some(l.target.clone()));
        rec.parent_tip = Some(at.clone());
    }
    if args.into.is_some() || rec.into.is_some() {
        (rec.target, rec.into) = (Some(l.target.clone()), None);
        rec.found = false;
    }
    rec.save(&*env.store)?;
    o.request = l.request.as_ref().and_then(|r| r.url.clone());
    retarget(env, b, l, &mut o)?;
    Ok(o)
}

/// Asks before a rebase replaces a remote copy someone else pushed.
fn may_rewrite(env: &Env, b: &str, l: &Look) -> Result<bool> {
    let ask = format!(
        "{b}'s remote copy ({}) has commits git-paw didn't push, and landing rewrites them. Force-push over it?",
        l.remote_tip.as_deref().unwrap_or("?")
    );
    let yes = env.ask.can_ask() && env.ask.yes_no(&ask);
    stop_on_signal(env)?;
    Ok(yes)
}

/// Records a branch whose request merged.
fn merged(env: &Env, b: &str, l: &Look, request: Option<String>, since: usize) -> Result<Outcome> {
    let into = l
        .request
        .as_ref()
        .and_then(|r| r.target.clone())
        .unwrap_or_else(|| l.target.clone());
    // It may have merged after this run's fetch, and the branches on top are
    // rebased onto what it merged into.
    let remote = &env.loaded.config.land.remote;
    if let Err(e) = env.git.fetch(remote, std::slice::from_ref(&into)) {
        stop_on_signal(env)?;
        let why = format!("its request merged, but {into} couldn't be fetched: {e}");
        return Ok(Outcome::held(b, why));
    }
    let mut rec = l.rec.clone();
    let stacked = is_parent(env, &rec, &into)?.unwrap_or(true);
    stop_on_signal(env)?;
    if stacked {
        rec.on(&into);
    }
    rec.landed_head = l.request.as_ref().and_then(|r| r.head.clone());
    (rec.landed, rec.cleaned) = (true, false);
    rec.landed_tip = Some(l.merged_tip.clone());
    rec.merged_requests.extend(request.clone());
    rec.request = None;
    (rec.hold, rec.into) = (None, None);
    (rec.target, rec.found) = (Some(into.clone()), false);
    rec.save(&*env.store)?;
    Landed::add(
        &*env.store,
        LandedRec {
            branch: b.to_string(),
            tip: l.merged_tip.clone(),
            from: None,
            base: None,
            target: into.clone(),
            stacked,
            how: "request merged".into(),
            request,
            at: env.clock.now(),
        },
    )?;
    let how = format!("its request merged into {into}");
    let mut o = Outcome::new(b, "landed", how, Ending::Done);
    if since > 0 {
        o.next.push(format!(
            "it has {since} commit(s) since; to land those too: git paw land {}",
            arg(b)
        ));
    }
    Ok(o)
}

struct Push {
    rebase: bool,
    lease: Option<Sha>,
    open: bool,
    drops_merge: bool,
}

/// Rebases and gates a branch, pushes it, and opens or updates its request.
fn push_one<'e>(
    env: &'e Env,
    args: &LandArgs,
    item: &Item,
    journal: &mut Journaled<'e>,
    seen: &Look,
    how: &Push,
    out: &mut Output,
) -> Result<Outcome> {
    let cfg = env.loaded.require()?;
    let remote = &cfg.land.remote;
    let b = item.branch.as_str();
    let onto = format!("{remote}/{}", seen.target);
    if how.rebase && seen.target_tip.is_none() {
        let o = Outcome::held(
            b,
            format!("{onto} doesn't exist; push {} first", seen.target),
        );
        return hold_as_is(env, o, &seen.local);
    }
    let want = Want {
        old: &seen.local,
        onto: seen
            .target_tip
            .as_deref()
            .filter(|_| how.rebase)
            .map(|t| (t, onto.as_str())),
        upstream: seen.upstream.as_deref(),
        checks: match cfg.land.checks {
            HostChecks::Gate => cfg.gate_for(item.branch_type.as_deref()),
            HostChecks::Quick => Some(cfg.verify.quick.clone()),
            HostChecks::None => Some(Vec::new()),
        },
        no_gate: NO_GATE,
        force: args.force,
    };
    let a = match prepare(env, item, journal, want, out)? {
        Ok(a) => a,
        Err(o) => return Ok(o),
    };
    let tip = a.tip.clone();
    let there = |t: &Sha| env.git.is_ancestor(&tip, t);
    if seen.target_tip.as_ref().map_or(Ok(false), there)? {
        let why = format!("nothing is left to push: {onto} already has all its changes");
        return a.give_up(Outcome::held(b, why), out);
    }
    let lease = match &how.lease {
        Some(sha) => Lease::Expect(Some(sha.clone())),
        // The host may have merged and deleted the branch while the gate ran.
        None if seen.remote_tip.is_some() => Lease::Expect(seen.remote_tip.clone()),
        None => Lease::None,
    };
    // Noted before the push: when the remote takes it and the answer gets
    // lost, its copy still counts as git-paw's.
    let before = BranchRec::load(&*env.store, b)?;
    let mut rec = before.clone();
    // One set before the push makes its copy the upstream is a sign of
    // somebody else's branch.
    let copy = Some(format!("{remote}/{b}"));
    rec.set_upstream |= (env.git.branches()?.iter()).any(|x| x.name == *b && x.upstream != copy);
    rec.pushed_tip(&tip);
    rec.unsure = Some(tip.clone());
    rec.save(&*env.store)?;
    if let Err(e) = env.git.push(remote, b, &tip, &lease) {
        stop_on_signal(env)?;
        let there = env
            .git
            .fetch(remote, &[b.to_string()])
            .and_then(|()| copy_of(env, b));
        stop_on_signal(env)?;
        if !matches!(&there, Ok(Some(at)) if *at == tip) {
            if there.is_ok() {
                before.save(&*env.store)?;
            }
            let why = format!(
                "the push was refused ({e}); the remote copy may have moved since the fetch: land again to fetch it"
            );
            return a.give_up(Outcome::held(b, why), out);
        }
    }
    leave_landed(env, &rec)?;
    rec.arrived(&tip);
    rec.replaced.extend(how.lease.clone());
    (rec.target, rec.into) = (Some(seen.target.clone()), None);
    rec.found &= args.into.is_none();
    // What it sits on: the parent's remote copy, not a local tip that may
    // have commits nobody pushed yet.
    rec.parent_tip = seen.target_tip.clone().filter(|_| seen.parent.is_some());
    rec.parent.clone_from(&seen.parent);
    rec.save(&*env.store)?;
    a.landed(out)?;
    let did = format!("pushed {} to {remote}/{b}", short(&tip));
    let mut o = Outcome::new(b, "pushed", did, Ending::Done);
    o.next.extend(seen.again.clone());
    if let Some(old) = &how.lease {
        let mut what = String::new();
        if how.drops_merge {
            what.push_str(", without the merge the host added");
        }
        if seen.approved() {
            what.push_str(" (this rewrites an approved request)");
        }
        o.next.push(format!(
            "force-pushed over {remote}/{b} at {old}{what}; to put it back: git push {} {remote} {}",
            arg(&format!("--force-with-lease={b}:{tip}")),
            arg(&format!("{old}:refs/heads/{b}"))
        ));
    }
    o.tip = Some(tip);
    if how.open {
        open_request(env, b, &seen.target, &mut rec, &mut o)?;
    } else {
        o.request = seen.request.as_ref().and_then(|r| r.url.clone());
        retarget(env, b, seen, &mut o)?;
    }
    Ok(o)
}

/// Turns a push whose follow-up on the host failed into a hold; the next
/// `land` tries that again.
fn half_done(env: &Env, o: &mut Outcome, tip: &str, what: &str) -> Result<()> {
    o.result = "held".into();
    o.ending = Some(Ending::Held);
    o.detail = format!("{}, but {what}", o.detail);
    hold(env, o, tip)
}

fn open_request(
    env: &Env,
    b: &str,
    target: &str,
    rec: &mut BranchRec,
    o: &mut Outcome,
) -> Result<()> {
    let Some(cmd) = env.loaded.config.land.request.clone() else {
        o.detail
            .push_str("; no `[land] request` command, so open its request yourself");
        return Ok(());
    };
    let tip = o.tip.clone().unwrap_or_default();
    let r = match run_cmd(env, &cmd, b, target)? {
        Ok(r) => r,
        Err(why) => {
            return half_done(env, o, &tip, &format!("`[land] request` failed: {why}"));
        }
    };
    o.result = "requested".into();
    o.detail.push_str("; opened a request into ");
    o.detail.push_str(target);
    let link = r
        .stdout
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| l.starts_with("http"))
        .map(str::to_string);
    // What the command printed is this branch's own request, whoever else
    // opened one from the same commit meanwhile.
    let opened = ReqRec {
        url: link.clone(),
        head: o.tip.clone(),
        target: Some(target.to_string()),
        opened: true,
        ..ReqRec::default()
    };
    rec.request = link.is_some().then_some(opened);
    if let Ok(Ok(Pick::One(req, _))) = request_of(env, b, target, rec, "") {
        rec.request = Some(ReqRec::of(&req, true));
    }
    know_login(env, rec.request.as_ref())?;
    o.request = rec.request.as_ref().and_then(|q| q.url.clone()).or(link);
    rec.save(&*env.store)
}

fn retarget(env: &Env, b: &str, l: &Look, o: &mut Outcome) -> Result<()> {
    let Some(target) = l.retarget() else {
        return Ok(());
    };
    let Some(cmd) = env.loaded.config.land.retarget.clone() else {
        o.next.push(format!(
            "its request targets another branch; retarget it to {target} on the host"
        ));
        return Ok(());
    };
    if let Err(why) = run_cmd(env, &cmd, b, target)? {
        let tip = o.tip.clone().unwrap_or_else(|| l.local.clone());
        let what = format!("retargeting its request to {target} failed: {why}");
        return half_done(env, o, &tip, &what);
    }
    let mut rec = BranchRec::load(&*env.store, b)?;
    rec.target = Some(target.to_string());
    rec.parent.clone_from(&l.parent);
    if let Some(q) = &mut rec.request {
        q.target = Some(target.to_string());
    }
    rec.save(&*env.store)?;
    o.next.push(format!("retargeted its request to {target}"));
    Ok(())
}
