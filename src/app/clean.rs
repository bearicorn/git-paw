//! `git paw clean`: removes worktrees of landed branches, with their hooks,
//! deletes only branches git-paw created once landed, and in host mode the
//! remote branches it pushed whose requests merged.

use std::path::Path;
use std::time::Duration;

use serde::Serialize;

use crate::app::Env;
use crate::app::land::host::{request_of, went_on};
use crate::app::land::plan::{lasting, target_ref, targets};
use crate::app::land::{
    bound, has_landed, has_work, kept_for, note_landed, still_there, target_of, type_target,
};
use crate::app::records::{
    BranchRec, GivenUp, Journal, WorktreeRec, Worktrees, branch_key, depth, read,
};
use crate::app::worktree::{Place, at_risk, place, stopped, tear_down};
use crate::args::CleanArgs;
use crate::config::Mode;
use crate::core::requests::{Pick, State};
use crate::error::{Exit, PawError, Result};
use crate::output::Output;
use crate::ports::{Activity, LockGuard, Sha};
use crate::util::{arg, names as listed};

/// What `clean` did with one branch or worktree.
#[derive(Debug, Clone, Default, Serialize)]
struct Done {
    branch: String,
    worktree: Option<String>,
    removed_worktree: bool,
    deleted_branch: bool,
    /// How to bring back the deleted branch, and what a `--base` left out of it.
    bring_back: Option<String>,
    deleted_remote: bool,
    /// The branch was gone already, so only git-paw's record of it went.
    forgotten: bool,
    kept: Option<String>,
}

impl Done {
    fn new(b: &str, wt: Option<&WorktreeRec>) -> Self {
        Done {
            branch: b.to_string(),
            worktree: wt.map(|w| w.path.clone()),
            ..Done::default()
        }
    }

    /// Adds something that stays, and why.
    fn keep(&mut self, why: &str) {
        let before = self.kept.take().map(|k| format!("{k}; "));
        self.kept = Some(before.unwrap_or_default() + why);
    }

    /// Names what a `--base` left out of a branch that somebody else deleted: from now
    /// on that is kept only for a time.
    fn left_out(&mut self, env: &Env) -> Result<()> {
        let left = super::deleted::left_out(env, &self.branch)?;
        self.bring_back = left.strip_prefix(", and ").map(Into::into);
        Ok(())
    }

    fn line(&self) -> String {
        let did = [
            (self.removed_worktree, "removed its worktree"),
            (self.deleted_branch, "deleted the branch"),
            (self.deleted_remote, "deleted its remote copy"),
            (self.forgotten, "forgot it, since the branch is gone"),
        ];
        let mut what: Vec<String> = did
            .iter()
            .filter(|(on, _)| *on)
            .map(|(_, w)| (*w).to_string())
            .collect();
        what.extend(self.bring_back.clone());
        what.extend(self.kept.as_ref().map(|k| format!("kept: {k}")));
        format!("{}: {}", self.branch, what.join("; "))
    }
}

/// How far `clean` got with one branch.
enum Step {
    /// There was nothing to do.
    Nothing,
    /// Done with it.
    Done(Done),
    /// Something stays that a later `clean` should take.
    Short(Done),
    /// Its worktree has these uncommitted changes: ask first.
    Dirty(Changes),
}

/// The uncommitted changes in a worktree, and when the last one was made.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Changes(Vec<String>, Option<u64>);

/// What uncommitted changes may be lost.
#[derive(Debug, Clone, Copy)]
enum Lose<'a> {
    /// None; the worktree stays with any.
    None,
    /// These, which the person saw.
    Seen(&'a Changes),
    /// All of them.
    Any,
}

impl<'a> Lose<'a> {
    fn list(self) -> Option<&'a [String]> {
        match self {
            Lose::None => Some(&[]),
            Lose::Seen(c) => Some(&c.0),
            Lose::Any => None,
        }
    }
}

/// Runs `clean`.
pub fn run(env: &Env, args: &CleanArgs, out: &mut Output) -> Result<Exit> {
    env.print_notes(out);
    env.loaded.require()?;
    let mut steps = Vec::new();
    let mut dirty: Vec<(String, Changes)> = Vec::new();
    let lose = if args.force { Lose::Any } else { Lose::None };
    for b in branches(env, args)? {
        match tried(env, args, &b, lose)? {
            Step::Dirty(files) => dirty.push((b, files)),
            step => steps.push(step),
        }
    }
    if !dirty.is_empty() {
        out.line("worktrees with uncommitted changes:");
        for (b, files) in &dirty {
            out.line(&format!("  {b}: {}", listed(&files.0)));
        }
    }
    let yes = !dirty.is_empty()
        && env.ask.can_ask()
        && env.ask.yes_no("Remove them anyway, losing those changes?");
    for (b, files) in &dirty {
        // Asking may have taken a while: everything is looked at again.
        steps.push(if yes {
            tried(env, args, b, Lose::Seen(files))?
        } else {
            let wt = Worktrees::load(&*env.store)?.for_branch(b).cloned();
            let mut d = Done::new(b, wt.as_ref());
            d.keep(&format!(
                "uncommitted changes; commit them, or `git paw clean {} --force` to drop them",
                arg(b)
            ));
            Step::Short(d)
        });
    }
    let stopped_short = steps.iter().any(|s| matches!(s, Step::Short(_)));
    let mut done = Vec::new();
    for step in steps {
        if let Step::Done(d) | Step::Short(d) = step {
            out.line(&d.line());
            done.push(d);
        }
    }
    let old = crate::app::checks::drop_old(env)?;
    if old > 0 {
        out.line(&format!(
            "deleted the check output of {old} commit(s), more than 30 days old"
        ));
    }
    let let_go = super::deleted::drop_old(env)?;
    if let_go > 0 {
        let days = env.loaded.config.land.keep_deleted_days;
        out.line(&format!(
            "let go of the last commit of {let_go} branch(es) deleted more than {days} days ago"
        ));
    }
    if done.is_empty() && old == 0 && let_go == 0 {
        out.line("nothing to clean: no landed branch has a worktree or record left");
    }
    out.doc(&serde_json::json!({ "cleaned": done, "old_check_output": old, "let_go": let_go }));
    Ok(if stopped_short {
        Exit::StoppedShort
    } else {
        Exit::Done
    })
}

/// The branches to look at, each before the one it is stacked on, whose record
/// can go once nothing needs it.
fn branches(env: &Env, args: &CleanArgs) -> Result<Vec<String>> {
    let recs = Worktrees::load(&*env.store)?;
    let followed = BranchRec::all(&*env.store)?;
    let mut names: Vec<String> = if args.branches.is_empty() {
        let worktrees = recs.list.iter().map(|w| w.branch.clone());
        worktrees
            .chain(followed.iter().map(|r| r.branch.clone()))
            .collect()
    } else {
        for b in &args.branches {
            if env.tip_of(b)?.is_none()
                && recs.for_branch(b).is_none()
                && !followed.iter().any(|r| &r.branch == b)
            {
                return Err(PawError::refused(format!("git-paw knows no branch `{b}`")));
            }
        }
        args.branches.clone()
    };
    names.retain(|b| !b.is_empty());
    names.sort();
    names.dedup();
    names.sort_by_cached_key(|b| std::cmp::Reverse(depth(&followed, b)));
    Ok(names)
}

/// Cleans one branch. When it fails, such as at its `on_remove` hook, the
/// other branches still get their turn and the failure is reported. A signal
/// ends the whole run.
fn tried(env: &Env, args: &CleanArgs, b: &str, lose: Lose<'_>) -> Result<Step> {
    match one(env, args, b, lose) {
        Err(e) if env.procs.interrupted().is_none() => {
            let mut d = Done::new(b, None);
            d.keep(&format!(
                "what is left of it, since cleaning it failed: {e}"
            ));
            Ok(Step::Short(d))
        }
        step => step,
    }
}

/// Cleans one branch, or says why it stays.
fn one(env: &Env, args: &CleanArgs, b: &str, lose: Lose<'_>) -> Result<Step> {
    let named = args.branches.iter().any(|x| x == b);
    let wt = Worktrees::load(&*env.store)?.for_branch(b).cloned();
    let rec = BranchRec::load(&*env.store, b)?;
    // Cleaned before: the record is left, and maybe the remote copy. A tip
    // that never landed is new work under the same name.
    let same = env.tip_of(b)?.is_none_or(|t| rec.landed_at(&t));
    let cleaned = wt.is_none() && !named && rec.cleaned && same;
    let settled = rec.pushed.is_empty() && env.tip_of(b)?.is_some();
    if cleaned && (settled || has_children(env, b)?) {
        return Ok(Step::Nothing);
    }
    let gone = wt.is_none() && env.tip_of(b)?.is_none();
    if gone && !rec.landed {
        if !named && has_children(env, b)? {
            return Ok(Step::Nothing);
        }
        let mut d = Done::new(b, None);
        // Named, it is given up, also when others are stacked on it.
        d.forgotten = if named {
            forget(env, b)?
        } else {
            drop_record(env, rec, false, None, false)?
        };
        if !d.forgotten {
            d.keep(NEEDED);
        }
        d.left_out(env)?;
        return Ok(Step::Done(d));
    }
    let seen = env.tip_of(b)?;
    let on = if cleaned {
        Some(target_of(env, &rec)?)
    } else {
        match is_landed(env, b, wt.as_ref(), named)? {
            Ok(on) => on,
            // Named, it can still be given up; its branch stays.
            Err(why) if (named || args.all) && gone_for_good(env, &rec, &why)? => None,
            Err(why) => {
                let mut d = Done::new(b, wt.as_ref());
                d.keep(&format!(
                    "all of it, since it isn't known to have landed: {why}"
                ));
                return Ok(Step::Short(d));
            }
        }
    };
    let landed = on.is_some();
    let there = |w: &WorktreeRec| env.files.exists(Path::new(&w.path));
    let elsewhere = if !landed || named || args.all || cleaned {
        None
    } else {
        only_elsewhere(env, &rec)?
    };
    let gone = wt.as_ref().is_some_and(|w| !there(w));
    if !(landed || named || args.all) || elsewhere.is_some() && gone {
        // Its folder was deleted by hand: undo the rest of its setup, and go
        // on following the branch.
        return match wt.filter(|w| !there(w)) {
            None => Ok(Step::Nothing),
            Some(w) => Ok(Step::Done(finish(env, b, &w, elsewhere)?)),
        };
    }
    let mut stays = Done::new(b, wt.as_ref());
    if let Some(why) = elsewhere {
        stays.keep(&why);
        return Ok(Step::Done(stays));
    }
    let Some(_lock) = landing_lock(env, &rec)? else {
        stays.keep("a `git paw land` onto its target is running");
        return Ok(Step::Short(stays));
    };
    if let Some(w) = wt.as_ref().filter(|w| there(w))
        && let Some(step) = in_the_way(env, w, &mut stays, lose)?
    {
        return Ok(step);
    }
    // A commit made while the host was asked is no uncommitted change any more.
    if landed && env.tip_of(b)? != seen {
        stays.keep(MEANWHILE);
        return Ok(Step::Short(stays));
    }
    if let (Some(on), Some(tip)) = (on, &seen) {
        note_landed(env, &rec, tip, on)?;
    }
    clean_one(env, rec, wt.as_ref(), (landed, seen), lose)
}

/// What keeps a worktree for now, if anything does.
fn in_the_way(
    env: &Env,
    w: &WorktreeRec,
    stays: &mut Done,
    lose: Lose<'_>,
) -> Result<Option<Step>> {
    let path = Path::new(&w.path);
    let why = if let Place::Stopped(at) = place(env, &w.branch)? {
        stopped(&at)
    } else if let Activity::Found(p) = env.procs.working_under(path) {
        let who = p.iter().map(|x| format!("{} (pid {})", x.name, x.pid));
        let who = who.collect::<Vec<_>>().join(", ");
        format!("{who} working in it; clean it when that ends")
    } else if !w.made_worktree {
        // An adopted worktree stays, so its changes are never at risk.
        return Ok(None);
    } else if let Some(why) = at_risk(env, w)? {
        why
    } else {
        let now = Changes(env.git.all_changes(path)?, env.git.newest_change(path)?);
        match lose {
            Lose::Seen(seen) if now != *seen && !now.0.is_empty() => {
                "its worktree, which changed after git-paw listed what would go; clean it again"
                    .into()
            }
            Lose::None if !now.0.is_empty() => return Ok(Some(Step::Dirty(now))),
            _ => return Ok(None),
        }
    };
    stays.keep(&why);
    Ok(Some(Step::Short(stays.clone())))
}

/// Undoes what is left of the setup of a worktree whose folder is gone.
fn finish(env: &Env, b: &str, w: &WorktreeRec, stays: Option<String>) -> Result<Done> {
    tear_down(env, w, false, None)?;
    let mut d = Done::new(b, Some(w));
    let left = "its worktree was already gone, so only what was left of its setup went";
    d.keep(&match (stays, env.tip_of(b)?) {
        (Some(why), _) => format!("{why}; {left}"),
        (None, Some(_)) => format!("the branch; {left}"),
        (None, None) => format!("git-paw's record of it; {left}"),
    });
    Ok(d)
}

/// Why a branch that landed on another branch than its own target stays.
fn only_elsewhere(env: &Env, rec: &BranchRec) -> Result<Option<String>> {
    let Some(tip) = env.tip_of(&rec.branch)? else {
        return Ok(None);
    };
    let Some(home) = kept_for(env, rec, &tip)? else {
        return Ok(None);
    };
    let (on, q) = (target_of(env, rec)?, arg(&rec.branch));
    Ok(Some(format!(
        "all of it, since its work landed on {on} and git-paw doesn't see it on {home} yet: land it there with `git paw land {q} --into {}`, or if it is there or not wanted, `git paw clean {q}`",
        arg(&home)
    )))
}

/// The lock of the target a branch lands on, so `clean` never takes away a
/// branch while it is being landed; `None` when a `land` holds it.
fn landing_lock(env: &Env, rec: &BranchRec) -> Result<Option<Box<dyn LockGuard>>> {
    let lock = |target: &str| {
        let name = format!("target-{}", branch_key(target));
        match env.store.lock(&name, Duration::ZERO) {
            Ok(l) => Ok(Some(l)),
            Err(PawError::Refused(_)) => Ok(None),
            Err(e) => Err(e),
        }
    };
    // With `--into`, that is another target than its own.
    for f in env.store.list("land")? {
        let j = read::<Journal>(&*env.store, &format!("land/{f}"))?.unwrap_or_default();
        if j.entries.iter().any(|e| e.branch == rec.branch) && lock(&j.target)?.is_none() {
            return Ok(None);
        }
    }
    lock(&target_of(env, rec)?)
}

/// As [`still_there`], with the remote asked first whether a target other than
/// the default branch is still there.
fn on_host(env: &Env, b: &str, target: &str, tip: &str) -> Result<std::result::Result<(), String>> {
    let (remote, base) = (&env.loaded.config.land.remote, env.loaded.base_name()?);
    let mut refs = vec![target.to_string(), type_target(env, b)?, base.clone()];
    refs.sort();
    refs.dedup();
    if target != base
        && let Err(e) = env.git.fetch(remote, &refs)
    {
        let why = format!("{remote} couldn't be asked whether it still has {target}: {e}");
        return Ok(Err(why));
    }
    still_there(env, b, target, tip)
}

/// Whether `why` it isn't known to have landed is that the branch it merged into
/// is gone and its work is nowhere else, not that the host couldn't be asked.
fn gone_for_good(env: &Env, rec: &BranchRec, why: &str) -> Result<bool> {
    let tip = env.tip_of(&rec.branch)?.unwrap_or_default();
    let there = still_there(env, &rec.branch, &target_of(env, rec)?, &tip)?;
    Ok(there.is_err_and(|gone| gone == why))
}

/// Where all of `b` has landed, if it has, asking the host in host mode; the
/// inner error is why the host couldn't say. One the person `named` isn't on
/// its way to where `--into` sent it any more.
pub fn is_landed(
    env: &Env,
    b: &str,
    wt: Option<&WorktreeRec>,
    named: bool,
) -> Result<std::result::Result<Option<String>, String>> {
    let rec = BranchRec::load(&*env.store, b)?;
    let target = target_of(env, &rec)?;
    let Some(tip) = env.tip_of(b)? else {
        return Ok(Ok(rec.landed.then_some(target)));
    };
    if !named && bound(env, &rec, &tip) {
        return Ok(Ok(None));
    }
    if rec.landed_at(&tip) && env.loaded.config.land.mode == Mode::Host {
        return Ok(on_host(env, b, &target, &tip)?.map(|()| Some(target)));
    }
    let (mut request, mut unread) = (None, None);
    if env.loaded.config.land.mode == Mode::Host {
        match request_of(env, b, &target, &rec, &tip)? {
            Ok(Pick::One(q, _)) => {
                if q.state == State::Merged
                    && let Err(why) = went_on(env, &rec, &q, &tip)?
                {
                    unread = Some(why);
                } else if q.state == State::Merged {
                    unread = on_host(env, b, &target, &tip)?.err();
                }
                request = Some(q);
            }
            Ok(_) => {}
            Err(why) => unread = Some(why),
        }
    }
    let start = wt.and_then(|w| w.start.as_deref());
    let landed = has_landed(env, &rec, &tip, start, &target, request.as_ref())?;
    let merged = request.filter(|q| q.state == State::Merged);
    Ok(match unread {
        Some(why) if !landed => Err(why),
        _ if !landed => Ok(None),
        // One in its parent's branch counts once the default one has it.
        _ => Ok(Some(match merged.and_then(|q| q.target) {
            Some(into) => into,
            None if rec.was_on(&target) && !targets(env).contains(&target) => {
                env.loaded.base_name()?
            }
            None => target,
        })),
    })
}

fn clean_one(
    env: &Env,
    rec: BranchRec,
    wt: Option<&WorktreeRec>,
    (landed, seen): (bool, Option<Sha>),
    lose: Lose<'_>,
) -> Result<Step> {
    let b = rec.branch.clone();
    let q = arg(&b);
    let mut d = Done::new(&b, wt);
    if let Some(w) = wt {
        tear_down(env, w, w.made_worktree, lose.list())?;
        d.removed_worktree = w.made_worktree;
        if !w.made_worktree {
            d.keep("its worktree, which another tool made (its setup is undone)");
        }
    }
    let tip = env.tip_of(&b)?;
    if landed && seen != tip {
        d.keep(MEANWHILE);
        return Ok(Step::Short(d));
    }
    let made_branch = wt.is_some_and(|w| w.made_branch);
    let lasts = lasting(env, &b)?;
    let mut remote_left = false;
    let left = super::deleted::left_out(env, &b)?;
    if tip.is_none() {
        d.left_out(env)?;
    }
    if landed {
        remote_left = !lasts && !drop_remote(env, &rec, &mut d)?;
        if lasts {
            d.keep("the branch, since others land on it");
        } else if made_branch && tip.is_some() {
            let checked_out = env
                .git
                .worktrees()?
                .iter()
                .any(|w| [&w.branch, &w.stopped].contains(&&Some(b.clone())));
            if checked_out {
                d.keep(&format!(
                    "the branch, checked out elsewhere; delete it with `git branch -d {q}` once free{left}"
                ));
            } else if env.tip_of(&b)? != tip {
                // The host took its time over the remote copy.
                d.keep(MEANWHILE);
            } else {
                let at = tip.as_deref().unwrap_or_default();
                d.bring_back = super::deleted::delete(env, &b, at)?;
                d.deleted_branch = true;
            }
        } else if tip.is_some() {
            let all = env.git.worktrees()?;
            let at = all.iter().find(|w| w.branch.as_ref() == Some(&b));
            let first = match at {
                Some(w) if !w.main => format!(
                    ", after `git worktree remove {}`",
                    arg(&w.path.display().to_string())
                ),
                _ => String::new(),
            };
            d.keep(&format!(
                "the branch, which git-paw didn't create; delete it with `git branch -D {q}`{first}{left}"
            ));
        }
    }
    let (had_landed, there) = (rec.landed, tip.is_some());
    let tip_now = tip.clone();
    // Without the record, its own copy on the remote looks like anyone's.
    let over = [" --rewrite-remote", ""][usize::from(rec.pushed.is_empty())];
    // Named without having landed, it is given up, also when others are stacked
    // on it; the record of what did land under this name is still theirs.
    let dropped = if landed || rec.landed {
        drop_record(env, rec, landed, tip, remote_left)?
    } else {
        forget(env, &b)?
    };
    if landed && d.kept.is_none() && !(d.removed_worktree || d.deleted_branch || d.deleted_remote) {
        d.forgotten = dropped;
        if !dropped {
            d.keep(NEEDED);
        }
    }
    if let Some(at) = tip_now.filter(|_| !landed) {
        GivenUp::add(&*env.store, &b, at)?;
    }
    if !(landed || there) {
        d.forgotten = dropped;
    } else if !landed {
        d.keep(if had_landed {
            "the branch, which has commits that never landed"
        } else {
            "the branch, which never landed"
        });
        d.keep(&if dropped {
            format!("git-paw stops following it (land it later with `git paw land {q}{over}`)")
        } else {
            "git-paw goes on following it for the branches stacked on it".into()
        });
    }
    Ok(if remote_left {
        Step::Short(d)
    } else {
        Step::Done(d)
    })
}

const MEANWHILE: &str = "the branch, which got new commits while this ran";
const NEEDED: &str = "its record, which the branches stacked on it need";

/// Removes a branch's record and the commit its last failed gate ran on.
fn forget(env: &Env, b: &str) -> Result<bool> {
    let _ = env.git.delete_ref(&format!("refs/paw/held/{b}"));
    BranchRec::remove(&*env.store, b)?;
    Ok(true)
}

/// Drops a branch's record and the commit its last failed gate ran on. While
/// another branch is stacked on it the record stays, for that one is rebased
/// from the commit that landed, maybe days later; and so it does while its
/// remote copy is still to delete. A branch that stays keeps the note that it
/// landed. Tells whether the record went.
pub(super) fn drop_record(
    env: &Env,
    mut rec: BranchRec,
    landed: bool,
    tip: Option<Sha>,
    remote_left: bool,
) -> Result<bool> {
    if !remote_left && !has_children(env, &rec.branch)? {
        if !(landed && env.tip_of(&rec.branch)?.is_some()) {
            hand_on(env, &rec)?;
            return forget(env, &rec.branch);
        }
        rec.pushed.clear();
        (rec.parent, rec.parent_tip) = (None, None);
        rec.was_on.clear();
    }
    let _ = env.git.delete_ref(&format!("refs/paw/held/{}", rec.branch));
    if landed {
        if !rec.landed {
            rec.landed_tip = tip;
        }
        rec.merged_requests
            .extend(rec.request.take().and_then(|q| q.id));
        (rec.hold, rec.gate, rec.into) = (None, None, None);
        (rec.landed, rec.cleaned) = (true, true);
        rec.save(&*env.store)?;
    }
    Ok(false)
}

/// Notes, for each branch that landed on that of `rec`, that its work went on
/// to where that one lands, before the record that tells so goes.
fn hand_on(env: &Env, rec: &BranchRec) -> Result<()> {
    let to = target_of(env, rec)?;
    // The commit that merged there may never have been fetched.
    let now = env.git.tip(&target_ref(env, &to))?;
    let known = rec.landed_head.iter().chain(&rec.landed_tip);
    let heads: Vec<&Sha> = known.chain(&now).collect();
    for mut on in BranchRec::all(&*env.store)? {
        let Some(tip) = on.landed_tip.clone().filter(|_| on.landed) else {
            continue;
        };
        if on.target.as_ref() != Some(&rec.branch) || env.git.tip(&tip)?.is_none() {
            continue;
        }
        for sha in &heads {
            if env.git.tip(sha)?.is_some() && has_work(env, sha, &tip)? {
                on.target = Some(to.clone());
                on.save(&*env.store)?;
                break;
            }
        }
    }
    Ok(())
}

/// In host mode, deletes a landed branch's copy on the remote when git-paw
/// pushed all of it: anyone's commits since stay. False when it should be
/// gone and isn't, so a later `clean` tries again.
fn drop_remote(env: &Env, rec: &BranchRec, d: &mut Done) -> Result<bool> {
    let (land, b) = (&env.loaded.config.land, rec.branch.as_str());
    let copy = || env.git.tip(&format!("refs/remotes/{}/{b}", land.remote));
    if land.mode != Mode::Host || !land.delete_remote || rec.pushed.is_empty() || copy()?.is_none()
    {
        return Ok(true);
    }
    if has_children(env, b)? {
        // Hosts delete a merged branch themselves, too.
        let _ = env.git.fetch(&land.remote, &[b.to_string()]);
        if copy()?.is_none() {
            return Ok(true);
        }
        // A host closes a request when the branch it targets is deleted.
        d.keep("its remote copy, until `git paw land` has moved the requests stacked on it");
        return Ok(true);
    }
    // Hosts can delete a merged branch themselves, and anyone may have pushed.
    let gone = env
        .git
        .fetch(&land.remote, &[b.to_string()])
        .and_then(|()| {
            let Some(at) = copy()? else {
                return Ok(());
            };
            if !rec.pushed.contains(&at) {
                d.keep("its remote copy, which has commits git-paw didn't push");
                return Ok(());
            }
            env.git.delete_remote_branch(&land.remote, b, &at)?;
            d.deleted_remote = true;
            Ok(())
        });
    if let Err(e) = &gone {
        d.keep(&format!(
            "its remote copy, not deleted; the next `git paw clean` tries again: {e}"
        ));
    }
    Ok(gone.is_ok())
}

/// Whether a branch is recorded as stacked on `b` and still needs to know
/// where it went: one that hasn't landed, or one kept for others itself. So
/// does one whose request, as last seen, still goes into `b`.
fn has_children(env: &Env, b: &str) -> Result<bool> {
    Ok(BranchRec::all(&*env.store)?.iter().any(|r| {
        let into = r.request.as_ref().and_then(|q| q.target.as_deref());
        r.parent.as_deref() == Some(b) && (!r.landed || r.cleaned) || into == Some(b)
    }))
}

#[cfg(test)]
mod tests {
    use super::run;
    use crate::app::records::{Worktrees, branch_key};
    use crate::args::{CleanArgs, LandArgs, ProvisionArgs};
    use crate::error::Exit;
    use crate::testing::{Fakes, GATED, Repo, json, text};

    #[test]
    fn an_adopted_worktree_is_kept_with_its_setup_undone_and_record_dropped() {
        let r = Repo::new();
        r.config("version = 3\n[branches.feature]\nname = \"feat/{name}\"\n[worktree.hooks]\non_remove = [\"undo-setup\"]\n");
        r.branch("feat/x", "x.txt", "x\n");
        let wt = r.tmp.path().join("their-wt");
        r.git(&["worktree", "add", "-q", wt.to_str().unwrap(), "feat/x"]);
        std::fs::write(wt.join("scratch.txt"), "theirs\n").unwrap();
        let f = Fakes::default();
        let (mut out, _cap) = text();
        let adopt = ProvisionArgs {
            target: Some("feat/x".into()),
            ..ProvisionArgs::default()
        };
        crate::app::provision::run(&r.env(&f), &adopt, &mut out).unwrap();
        let (mut out, cap) = json();
        let args = CleanArgs {
            branches: vec!["feat/x".into()],
            json: true,
            ..CleanArgs::default()
        };
        run(&r.env(&f), &args, &mut out).unwrap();
        let doc = cap.json();
        assert!(
            doc["cleaned"][0]["worktree"]
                .as_str()
                .is_some_and(|p| p.ends_with("/their-wt")),
            "{doc}"
        );
        assert_eq!(doc["cleaned"][0]["removed_worktree"], false);
        assert_eq!(f.procs.ran(&["undo-setup"]).len(), 1);
        assert!(
            wt.join("scratch.txt").exists(),
            "their worktree and files stay"
        );
        let env = r.env(&f);
        assert!(
            crate::app::records::Worktrees::load(&*env.store)
                .unwrap()
                .for_branch("feat/x")
                .is_none()
        );
    }

    /// Provisions `feat/x` with one commit of its own; returns its worktree.
    fn provisioned(r: &Repo, f: &Fakes) -> std::path::PathBuf {
        let (mut out, cap) = text();
        let new = ProvisionArgs {
            name: Some("x".into()),
            kind: Some("feature".into()),
            ..ProvisionArgs::default()
        };
        crate::app::provision::run(&r.env(f), &new, &mut out).unwrap();
        let wt = std::path::PathBuf::from(cap.stdout().lines().last().unwrap());
        commit(r, &wt, "x.txt");
        wt
    }

    fn commit(r: &Repo, wt: &std::path::Path, file: &str) {
        std::fs::write(wt.join(file), "x\n").unwrap();
        r.git_in(wt, &["add", file]);
        r.git_in(wt, &["commit", "-q", "-m", file]);
    }

    fn land(r: &Repo, f: &Fakes) {
        let (mut out, _cap) = text();
        let args = LandArgs {
            branches: vec!["feat/x".into()],
            ..LandArgs::default()
        };
        assert_eq!(
            crate::app::land::run(&r.env(f), &args, &mut out).unwrap(),
            Exit::Done
        );
    }

    #[test]
    fn a_landed_branch_with_new_commits_stays() {
        let r = Repo::new();
        r.config(GATED);
        let f = Fakes::default();
        let wt = provisioned(&r, &f);
        land(&r, &f);
        commit(&r, &wt, "more.txt");
        let tip = r.tip("feat/x");
        let (mut out, _cap) = text();
        run(&r.env(&f), &CleanArgs::default(), &mut out).unwrap();
        assert!(wt.exists(), "its worktree stays");
        assert_eq!(r.tip("feat/x"), tip, "and the branch");
        land(&r, &f);
        let (mut out, _cap) = text();
        run(&r.env(&f), &CleanArgs::default(), &mut out).unwrap();
        assert!(!wt.exists(), "landed again, it goes");
        assert!(r.git(&["branch", "--list", "feat/x"]).is_empty());
    }

    #[test]
    fn a_worktree_deleted_by_hand_still_gets_its_on_remove_and_keeps_its_branch() {
        let r = Repo::new();
        r.config(&format!(
            "{GATED}[worktree.hooks]\non_remove = [\"undo-setup\", \"{{id}}\"]\n"
        ));
        let f = Fakes::default();
        let wt = provisioned(&r, &f);
        std::fs::remove_dir_all(&wt).unwrap();
        let (mut out, _cap) = text();
        run(&r.env(&f), &CleanArgs::default(), &mut out).unwrap();
        assert_eq!(f.procs.ran(&["undo-setup"]).len(), 1);
        assert!(!r.git(&["branch", "--list", "feat/x"]).is_empty());
        assert_eq!(r.git(&["worktree", "list"]).lines().count(), 1);
        let env = r.env(&f);
        assert!(Worktrees::load(&*env.store).unwrap().list.is_empty());
    }

    #[test]
    fn a_branch_being_landed_is_skipped() {
        let r = Repo::new();
        r.config(GATED);
        let f = Fakes::default();
        let wt = provisioned(&r, &f);
        let env = r.env(&f);
        let _landing = env
            .store
            .lock(
                &format!("target-{}", branch_key("main")),
                std::time::Duration::ZERO,
            )
            .unwrap();
        let (mut out, cap) = text();
        let args = CleanArgs {
            branches: vec!["feat/x".into()],
            ..CleanArgs::default()
        };
        assert_eq!(
            run(&r.env(&f), &args, &mut out).unwrap(),
            Exit::StoppedShort
        );
        assert!(wt.exists(), "{}", cap.stdout());
        assert!(cap.stdout().contains("is running"), "{}", cap.stdout());
    }

    #[test]
    fn a_named_branch_with_uncommitted_changes_needs_force() {
        let r = Repo::new();
        r.config(GATED);
        let f = Fakes::default();
        let wt = provisioned(&r, &f);
        std::fs::write(wt.join("x.txt"), "edited\n").unwrap();
        let named = |force| CleanArgs {
            branches: vec!["feat/x".into()],
            force,
            ..CleanArgs::default()
        };
        let (mut out, _cap) = text();
        run(&r.env(&f), &named(false), &mut out).unwrap();
        assert!(wt.exists());
        let (mut out, _cap) = text();
        run(&r.env(&f), &named(true), &mut out).unwrap();
        assert!(!wt.exists());
    }

    fn clean(r: &Repo, f: &Fakes, args: &CleanArgs) -> (Exit, serde_json::Value) {
        let (mut out, cap) = json();
        let exit = run(&r.env(f), args, &mut out).unwrap();
        (exit, cap.json())
    }

    #[test]
    fn a_new_branch_with_no_commits_is_kept_though_main_has_its_tip() {
        let r = Repo::new();
        r.config(GATED);
        let f = Fakes::default();
        let (mut out, cap) = text();
        let new = ProvisionArgs {
            name: Some("x".into()),
            kind: Some("feature".into()),
            ..ProvisionArgs::default()
        };
        crate::app::provision::run(&r.env(&f), &new, &mut out).unwrap();
        let wt = std::path::PathBuf::from(cap.stdout().lines().last().unwrap());
        // Main moves on: the branch's tip stays inside its history.
        r.write("more.txt", "x\n");
        r.commit_all("main moves");
        r.git_in(&wt, &["merge", "-q", "--ff-only", "main"]);
        clean(&r, &f, &CleanArgs::default());
        assert!(wt.exists(), "an agent is about to start here");
        assert!(!r.git(&["branch", "--list", "feat/x"]).is_empty());
    }

    #[test]
    fn what_someone_works_in_stays_even_with_all() {
        let r = Repo::new();
        r.config(GATED);
        let f = Fakes::default();
        let wt = provisioned(&r, &f);
        land(&r, &f);
        f.procs.0.borrow_mut().busy.push(wt.clone());
        let all = CleanArgs {
            all: true,
            force: true,
            ..CleanArgs::default()
        };
        let (exit, doc) = clean(&r, &f, &all);
        assert_eq!(exit, Exit::StoppedShort);
        let why = doc["cleaned"][0]["kept"].as_str().unwrap();
        assert!(why.contains("agent (pid 999)"), "{why}");
        assert!(wt.exists());
        f.procs.0.borrow_mut().busy.clear();
        assert_eq!(clean(&r, &f, &all).0, Exit::Done);
        assert!(!wt.exists());
    }

    #[test]
    fn a_worktree_in_the_middle_of_a_bisect_stays_even_with_all() {
        let r = Repo::new();
        r.config(GATED);
        let f = Fakes::default();
        let wt = provisioned(&r, &f);
        land(&r, &f);
        r.git_in(&wt, &["bisect", "start"]);
        r.git_in(&wt, &["checkout", "-q", "--detach"]);
        let all = CleanArgs {
            all: true,
            force: true,
            ..CleanArgs::default()
        };
        let (exit, doc) = clean(&r, &f, &all);
        assert_eq!(exit, Exit::StoppedShort, "{doc}");
        let why = doc["cleaned"][0]["kept"].as_str().unwrap();
        assert!(why.contains("under way"), "{why}");
        assert!(wt.exists());
    }

    /// Host mode with `feat/x` pushed by git-paw and merged there.
    fn merged_on_host(r: &Repo, f: &Fakes, land: &str) -> std::path::PathBuf {
        let remote = r.tmp.path().join("remote.git");
        r.git(&["init", "-q", "--bare", remote.to_str().unwrap()]);
        r.git(&["remote", "add", "origin", remote.to_str().unwrap()]);
        r.config(&format!(
            "{GATED}[land]\nmode = \"host\"\nrequest = [\"host\"]\nstate = [\"state\"]\n{land}"
        ));
        r.git(&["push", "-q", "origin", "main"]);
        let wt = provisioned(r, f);
        let head = r.tip("feat/x");
        r.git(&["push", "-q", "origin", "feat/x"]);
        let env = r.env(f);
        let mut rec = crate::app::records::BranchRec::load(&*env.store, "feat/x").unwrap();
        rec.pushed_tip(&head);
        rec.save(&*env.store).unwrap();
        f.procs.on(&["state"], move |_, _| {
            crate::testing::exits(
                0,
                &format!("[{{\"state\":\"merged\",\"id\":1,\"head\":\"{head}\"}}]"),
            )
        });
        wt
    }

    fn on_remote(r: &Repo) -> bool {
        !r.git(&["ls-remote", "origin", "refs/heads/feat/x"])
            .is_empty()
    }

    #[test]
    fn the_remote_copy_goes_only_when_git_paw_pushed_all_of_it() {
        let r = Repo::new();
        let f = Fakes::default();
        let wt = merged_on_host(&r, &f, "");
        let (_, doc) = clean(&r, &f, &CleanArgs::default());
        assert_eq!(doc["cleaned"][0]["deleted_remote"], true, "{doc}");
        assert!(!wt.exists() && !on_remote(&r));

        let (r, f) = (Repo::new(), Fakes::default());
        let wt = merged_on_host(&r, &f, "delete_remote = false\n");
        clean(&r, &f, &CleanArgs::default());
        assert!(!wt.exists() && on_remote(&r), "switched off");

        let (r, f) = (Repo::new(), Fakes::default());
        merged_on_host(&r, &f, "");
        // Someone adds a commit there after the merge.
        let other = r.tmp.path().join("other");
        let remote = r.tmp.path().join("remote.git");
        r.git(&[
            "clone",
            "-q",
            "-b",
            "feat/x",
            remote.to_str().unwrap(),
            other.to_str().unwrap(),
        ]);
        commit(&r, &other, "theirs.txt");
        r.git_in(&other, &["push", "-q", "origin", "feat/x"]);
        r.git(&["fetch", "-q", "origin"]);
        let (_, doc) = clean(&r, &f, &CleanArgs::default());
        let why = doc["cleaned"][0]["kept"].as_str().unwrap();
        assert!(why.contains("commits git-paw didn't push"), "{why}");
        assert!(on_remote(&r), "their commit stays");
    }

    #[test]
    fn a_branch_made_again_under_a_cleaned_name_keeps_its_record() {
        let r = Repo::new();
        r.config(GATED);
        r.branch("feat/x", "x.txt", "x\n");
        let f = Fakes::default();
        let load = |env: &crate::app::Env| {
            crate::app::records::BranchRec::load(&*env.store, "feat/x").unwrap()
        };
        let env = r.env(&f);
        let mut rec = load(&env);
        (rec.landed, rec.cleaned) = (true, true);
        rec.landed_tip = Some(r.tip("main"));
        rec.save(&*env.store).unwrap();
        f.procs
            .on(&["run-tests"], |_, _| crate::testing::exits(1, ""));
        let (mut out, _cap) = text();
        let named = LandArgs {
            branches: vec!["feat/x".into()],
            ..LandArgs::default()
        };
        crate::app::land::run(&r.env(&f), &named, &mut out).unwrap();
        clean(&r, &f, &CleanArgs::default());
        assert!(load(&r.env(&f)).hold.is_some(), "the new branch's hold");
    }

    #[test]
    fn check_output_goes_after_thirty_days_unless_a_branch_needs_it() {
        let r = Repo::new();
        r.config(GATED);
        r.branch("feat/old", "o.txt", "o\n");
        r.branch("feat/held", "h.txt", "h\n");
        let f = Fakes::default();
        f.procs
            .on(&["run-tests"], |_, _| crate::testing::exits(1, "why"));
        for b in ["feat/old", "feat/held"] {
            let (mut out, _cap) = text();
            let args = LandArgs {
                branches: vec![b.into()],
                ..LandArgs::default()
            };
            crate::app::land::run(&r.env(&f), &args, &mut out).unwrap();
        }
        let env = r.env(&f);
        let kept = |env: &crate::app::Env| env.store.list("verify").unwrap().len();
        clean(&r, &f, &CleanArgs::default());
        assert_eq!(kept(&env), 4, "a folder and a record each");
        crate::app::records::BranchRec::remove(&*env.store, "feat/old").unwrap();
        f.clock.0.set(f.clock.0.get() + 31 * 86_400);
        clean(&r, &f, &CleanArgs::default());
        assert_eq!(kept(&env), 2, "the held branch still names its own");
    }

    #[test]
    fn a_branch_merged_by_hand_is_cleaned() {
        let r = Repo::new();
        r.config(GATED);
        let f = Fakes::default();
        let wt = provisioned(&r, &f);
        r.write("m.txt", "m\n");
        r.commit_all("main moves");
        r.git(&["merge", "-q", "--no-edit", "feat/x"]);
        let (_, doc) = clean(&r, &f, &CleanArgs::default());
        assert!(!wt.exists(), "{doc}");
    }

    #[test]
    fn a_branch_whose_target_is_missing_is_not_landed() {
        let r = Repo::new();
        r.config(&GATED.replace(
            "name = \"feat/{name}\"",
            "name = \"feat/{name}\"\nland = \"release\"",
        ));
        let f = Fakes::default();
        let wt = provisioned(&r, &f);
        assert!(r.git(&["branch", "--list", "release"]).is_empty());
        let (_, doc) = clean(&r, &f, &CleanArgs::default());
        assert!(wt.exists(), "{doc}");
    }

    #[test]
    fn the_commit_a_failed_gate_kept_goes_with_its_branch() {
        let r = Repo::new();
        r.config(GATED);
        let wt = provisioned(&r, &Fakes::default());
        r.write("m.txt", "m\n");
        r.commit_all("main moves");
        let bad = Fakes::default();
        bad.procs
            .on(&["run-tests"], |_, _| crate::testing::exits(1, ""));
        let (mut out, _cap) = text();
        let named = LandArgs {
            branches: vec!["feat/x".into()],
            ..LandArgs::default()
        };
        crate::app::land::run(&r.env(&bad), &named, &mut out).unwrap();
        assert!(!r.git(&["for-each-ref", "refs/paw/held"]).is_empty());
        let f = Fakes::default();
        land(&r, &f);
        clean(&r, &f, &CleanArgs::default());
        assert!(!wt.exists());
        assert_eq!(r.git(&["for-each-ref", "refs/paw/held"]), "");
    }

    #[test]
    fn the_record_of_a_branch_deleted_by_hand_is_forgotten() {
        let r = Repo::new();
        r.config(GATED);
        r.branch("feat/x", "x.txt", "x\n");
        let f = Fakes::default();
        f.procs
            .on(&["run-tests"], |_, _| crate::testing::exits(1, ""));
        let (mut out, _cap) = text();
        let named = LandArgs {
            branches: vec!["feat/x".into()],
            ..LandArgs::default()
        };
        crate::app::land::run(&r.env(&f), &named, &mut out).unwrap();
        r.git(&["branch", "-D", "feat/x"]);
        let (exit, doc) = clean(&r, &f, &CleanArgs::default());
        assert_eq!(exit, Exit::Done, "{doc}");
        assert_eq!(doc["cleaned"][0]["forgotten"], true, "{doc}");
        let all = crate::app::records::BranchRec::all(&*r.env(&f).store).unwrap();
        assert!(all.is_empty(), "{all:?}");
    }

    #[test]
    fn the_output_of_a_setup_that_never_ended_goes_after_thirty_days_too() {
        let r = Repo::new();
        r.config(&GATED.replace("[verify]\n", "[verify]\nsetup = [\"install\"]\n"));
        r.branch("feat/x", "x.txt", "x\n");
        let f = Fakes::default();
        f.procs.on(&["install"], |_, _| panic!("killed"));
        let died = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let (mut out, _cap) = text();
            let args = crate::args::VerifyArgs {
                branches: vec!["feat/x".into()],
                ..crate::args::VerifyArgs::default()
            };
            let _ = crate::app::verify::run(&r.env(&f), &args, &mut out);
        }));
        assert!(died.is_err());
        let env = r.env(&f);
        let (_, doc) = clean(&r, &f, &CleanArgs::default());
        assert_eq!(doc["old_check_output"], 0, "it may still run: {doc}");
        assert!(!env.store.list("verify").unwrap().is_empty());
        f.clock.0.set(f.clock.0.get() + 31 * 86_400);
        let (_, doc) = clean(&r, &f, &CleanArgs::default());
        assert_eq!(doc["old_check_output"], 1, "{doc}");
        assert!(env.store.list("verify").unwrap().is_empty());
    }
    /// Runs `clean` with an uncommitted file in the worktree; the person says yes.
    fn yes_to_losing(r: &Repo, f: &Fakes, wt: &std::path::Path) -> (Exit, String) {
        std::fs::write(wt.join("scratch.txt"), "mine\n").unwrap();
        f.ask.answering(&["y"]);
        let (mut out, cap) = text();
        let exit = run(&r.env(f), &CleanArgs::default(), &mut out).unwrap();
        (exit, cap.stdout())
    }

    #[test]
    fn a_file_written_while_it_asks_or_while_the_hook_runs_keeps_the_worktree() {
        for how in ["nothing", "asks", "hook"] {
            let r = Repo::new();
            r.config(&format!(
                "{GATED}[worktree.hooks]\non_remove = [\"undo-setup\"]\n"
            ));
            let f = Fakes::default();
            let wt = provisioned(&r, &f);
            land(&r, &f);
            let to = wt.join("later.txt");
            let write = move || std::fs::write(&to, "theirs\n").unwrap();
            match how {
                "asks" => f.ask.0.borrow_mut().meanwhile = Some(std::rc::Rc::new(write)),
                "hook" => f.procs.on(&["undo-setup"], move |_, _| {
                    write();
                    crate::testing::exits(0, "")
                }),
                _ => {}
            }
            let (exit, said) = yes_to_losing(&r, &f, &wt);
            if how == "nothing" {
                assert_eq!(exit, Exit::Done, "{said}");
                assert!(!wt.exists(), "{said}");
                continue;
            }
            assert_eq!(exit, Exit::StoppedShort, "{how}: {said}");
            assert!(wt.join("later.txt").exists(), "{how}: {said}");
            assert!(said.contains("later.txt") || how == "asks", "{said}");
            assert!(!r.git(&["branch", "--list", "feat/x"]).is_empty());
        }
    }

    #[test]
    fn a_listed_file_written_again_while_it_asks_keeps_the_worktree() {
        let r = Repo::new();
        r.config(GATED);
        let f = Fakes::default();
        let wt = provisioned(&r, &f);
        land(&r, &f);
        let to = wt.join("scratch.txt");
        let write = move || {
            std::fs::write(&to, "more\n").unwrap();
            let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
            let file = std::fs::File::options().write(true).open(&to).unwrap();
            file.set_modified(later).unwrap();
        };
        f.ask.0.borrow_mut().meanwhile = Some(std::rc::Rc::new(write));
        let (exit, said) = yes_to_losing(&r, &f, &wt);
        assert_eq!(exit, Exit::StoppedShort, "{said}");
        let now = std::fs::read_to_string(wt.join("scratch.txt")).unwrap();
        assert_eq!(now, "more\n", "{said}");
    }

    /// Cleans the landed `feat/x`; the branch's last commit and what was said.
    fn cleaned(r: &Repo, f: &Fakes) -> (String, String) {
        provisioned(r, f);
        land(r, f);
        let tip = r.tip("feat/x").trim().to_string();
        let (mut out, cap) = text();
        run(&r.env(f), &CleanArgs::default(), &mut out).unwrap();
        assert!(r.git(&["branch", "--list", "feat/x"]).is_empty());
        (tip, cap.stdout())
    }

    const KEPT: &[&str] = &["for-each-ref", "--format=%(objectname)", "refs/paw/deleted"];

    #[test]
    fn a_deleted_branch_can_be_brought_back_for_a_month() {
        let r = Repo::new();
        r.config(GATED);
        let f = Fakes::default();
        let (tip, said) = cleaned(&r, &f);
        let step = format!("`git branch feat/x {}` brings it back", &tip[..10]);
        assert!(said.contains(&step), "{said}");
        // Undone on `main`, only that note holds it.
        r.git(&["reset", "-q", "--hard", "HEAD~1"]);
        r.git(&["reflog", "expire", "--expire=now", "--all"]);
        r.git(&["gc", "-q", "--prune=now"]);
        r.git(&["branch", "feat/x", &tip[..10]]);
        assert_eq!(r.tip("feat/x").trim(), tip);
        for (days, kept) in [(29, true), (2, false)] {
            f.clock.0.set(f.clock.0.get() + days * 86_400);
            let (mut out, cap) = text();
            run(&r.env(&f), &CleanArgs::default(), &mut out).unwrap();
            assert_eq!(!r.git(KEPT).is_empty(), kept, "{days}");
            let said = cap.stdout();
            assert_eq!(
                said.contains("let go of the last commit of 1"),
                !kept,
                "{said}"
            );
        }
    }

    #[test]
    fn a_deleted_branch_is_gone_at_once_when_the_config_says_so() {
        let r = Repo::new();
        r.config(&format!("{GATED}[land]\nkeep_deleted_days = 0\n"));
        let f = Fakes::default();
        let (_, said) = cleaned(&r, &f);
        assert!(r.git(KEPT).is_empty());
        assert!(!said.contains("brings it back"), "{said}");
    }
}
