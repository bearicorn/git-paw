//! `git paw land`: forecast, order, then land each branch: by fast-forward
//! in local mode, by pushing and following a request in host mode.

mod attempt;
pub mod host;
mod local;
pub mod plan;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;

use crate::app::Env;
use crate::app::records::{BranchRec, HoldKind, HoldRec, Landed, LandedRec, Worktrees, branch_key};
use crate::args::LandArgs;
use crate::config::Mode;
use crate::core::land::{self as core, Ending, LandedFacts, exit_for};
use crate::core::requests::{Request, State};
use crate::error::{Exit, PawError, Result};
use crate::output::Output;
use crate::ports::{Move, Past, Sha};
use crate::util::{arg, names};
use attempt::{Journaled, stop_on_signal};
pub use attempt::{dead_scratch, restore_killed};
use plan::{Item, Plan};

/// How one branch's landing ended, for the output.
#[derive(Debug, Clone, Serialize)]
pub struct Outcome {
    /// The branch.
    pub branch: String,
    /// `landed`, `pushed`, `requested`, `up_to_date`, `waiting`, `held` or `skipped`.
    pub result: String,
    /// What happened, or why not.
    pub detail: String,
    /// The tip it ended at.
    pub tip: Option<Sha>,
    /// The request's link, in host mode.
    pub request: Option<String>,
    /// Conflicted files, for a hold.
    pub files: Vec<String>,
    /// Failed checks and their saved output, for a hold.
    pub checks: Vec<(String, String)>,
    /// The commands to resolve a hold by hand, and a prompt for its agent.
    pub next: Vec<String>,
    #[serde(skip)]
    ending: Option<Ending>,
    #[serde(skip)]
    kind: HoldKind,
}

/// The outcome for a stacked branch whose parent didn't land, ending the way
/// its parent did.
fn waits_on(branch: &str, parent: &str, parent_ended: Ending) -> Outcome {
    let (result, why) = match parent_ended {
        Ending::InUse => (
            "skipped",
            format!("waits on {parent}, which was skipped as in use"),
        ),
        Ending::Declined => (
            "skipped",
            format!("waits on {parent}, whose remote copy was kept"),
        ),
        Ending::WaitingOnParent => ("waiting", format!("waits on {parent}")),
        Ending::Held | Ending::Done => ("held", format!("waits on {parent}, which is held")),
    };
    let ended = if parent_ended == Ending::Done {
        Ending::Held
    } else {
        parent_ended
    };
    Outcome::new(branch, result, why, ended)
}

impl Outcome {
    fn new(branch: &str, result: &str, detail: impl Into<String>, ending: Ending) -> Self {
        Outcome {
            branch: branch.to_string(),
            result: result.to_string(),
            detail: detail.into(),
            tip: None,
            request: None,
            files: Vec::new(),
            checks: Vec::new(),
            next: Vec::new(),
            ending: Some(ending),
            kind: HoldKind::Other,
        }
    }

    /// A branch skipped because someone is at work on it, and how that shows.
    fn in_use(branch: &str, why: impl Into<String>) -> Self {
        Outcome::new(branch, "skipped", why, Ending::InUse)
    }

    /// A branch held, and why.
    fn held(branch: &str, why: impl Into<String>) -> Self {
        Outcome::new(branch, "held", why, Ending::Held)
    }
}

#[derive(Serialize)]
struct Doc<'a> {
    dry_run: bool,
    plan: &'a Plan,
    outcomes: &'a [Outcome],
    /// What ended the landing early, with the rest of the plan not tried.
    stopped_by: Option<String>,
}

/// Says when `--into` applies to none of the branches.
fn say_unmoved(args: &LandArgs, plan: &plan::Plan, out: &mut Output) {
    if let Some(t) = &args.into
        && !plan.items.is_empty()
        && plan.items.iter().all(|i| i.into.is_none())
    {
        out.note(&format!(
            "note: --into {t} moves none of these: with several branches it moves only those that would land on the default branch; name one to land it on {t}"
        ));
    }
}

/// Runs `land`.
pub fn run(env: &Env, args: &LandArgs, out: &mut Output) -> Result<Exit> {
    env.print_notes(out);
    env.loaded.require()?;
    refuse_in_task_worktree(env)?;
    if env.loaded.uncommitted && !args.dry_run {
        return Err(PawError::refused(format!(
            "{} in the working tree is not committed, and a real land reads the base's copy: commit it on {}, or {}",
            crate::config::REPO_FILE,
            env.loaded.base_name().unwrap_or_else(|_| "the base".into()),
            if env
                .git
                .show_file("HEAD", crate::config::REPO_FILE)?
                .is_some()
            {
                "undo the edit"
            } else if env.files.exists(&env.places.local_file(&env.home)) {
                "move it out of the repository, since you have a local file"
            } else {
                "move it to your local file with `git paw init --local`"
            }
        )));
    }
    super::records::touch_repo(env)?;
    if !super::leftovers::hooks(env)?.is_empty() {
        out.note("note: v0.23.0's git hooks are still in place and can refuse commits and pushes; `git paw doctor --fix` removes them");
    }
    let host = env.loaded.config.land.mode == Mode::Host;
    if host {
        fetch(env, args)?;
    }
    if !args.dry_run {
        for said in restore_killed(env, out)? {
            out.note(&format!("a land was killed: {said}"));
        }
    }
    let mut plan = plan::build(env, args)?;
    plan::print(env, &plan, out);
    say_unmoved(args, &plan, out);
    let doc = |plan: &Plan, outcomes: &[Outcome], stopped_by: Option<String>, out: &mut Output| {
        out.doc(&Doc {
            dry_run: args.dry_run,
            plan,
            outcomes,
            stopped_by,
        });
    };
    if args.dry_run || plan.items.is_empty() {
        doc(&plan, &[], None, out);
        return Ok(if plan.items.is_empty() && !args.dry_run {
            Exit::NotAttempted
        } else {
            Exit::Done
        });
    }
    if plan.bare && env.loaded.sources.iter().all(|s| !s.exists) {
        return Err(PawError::refused(format!(
            "this repository has no git-paw config, so nothing says which of these branches are yours and finished: name them ({}), or set it up with `git paw init`",
            plan.command
        )));
    }
    if !agreed(env, args, &mut plan, out)? {
        doc(&plan, &[], None, out);
        return Err(PawError::refused("nothing landed"));
    }
    let went = if host {
        host::land(env, args, &plan, out)?
    } else {
        local::land(env, args, &plan, out)?
    };
    for o in &went.outcomes {
        print_outcome(o, out);
    }
    remember_into(env, &plan, &went.outcomes)?;
    log_use(env, &plan, &went.outcomes)?;
    let stopped_by = went.stopped_by.as_ref().map(ToString::to_string);
    doc(&plan, &went.outcomes, stopped_by, out);
    let endings: Vec<Ending> = went.outcomes.iter().filter_map(|o| o.ending).collect();
    if let Some(e) = went.stopped_by {
        let skipped = |e: &Ending| matches!(e, Ending::InUse | Ending::Declined);
        return Err(match e {
            // "Refused" says nothing was attempted, and something was.
            PawError::Refused(why) if !endings.iter().all(skipped) => PawError::failed(why),
            e => e,
        });
    }
    let stuck = !plan.bare && plan.left_out.iter().any(|l| l.stuck);
    Ok(exit_for(&endings, plan.bare, stuck))
}

/// Whether something of the plan is to land: asks about each branch that would
/// take along what nobody said to land, and about the whole plan of a bare landing. A
/// branch the person says no to leaves the plan.
fn agreed(env: &Env, args: &LandArgs, plan: &mut Plan, out: &mut Output) -> Result<bool> {
    let bare = plan.bare && !args.all;
    if !env.ask.can_ask() {
        if bare {
            return Err(PawError::refused(format!(
                "a bare land asks first, and this is no terminal: name the branches ({}) or pass --all",
                plan.command
            )));
        }
        return Ok(true);
    }
    let known = plan.left_out.len();
    plan.leave_out(|i, what| {
        let ask = format!(
            "{} takes {what} to {} too. Land all of that?",
            i.branch, i.target
        );
        let yes = env.procs.interrupted().is_none() && env.ask.yes_no(&ask);
        (!yes).then(|| format!("you said no to taking {what} to {} too", i.target))
    });
    stop_on_signal(env)?;
    plan::say_left_out(&plan.left_out[known..], out);
    let n = plan.items.len();
    let yes = n > 0 && (!bare || env.ask.yes_no(&format!("Land these {n} branches?")));
    stop_on_signal(env)?;
    Ok(yes)
}

/// Notes where `--into` sent the branches that didn't get there: tried again
/// without it, as a hold says to, they go there too.
fn remember_into(env: &Env, plan: &Plan, outcomes: &[Outcome]) -> Result<()> {
    let there = |b: &str| {
        let mut done = outcomes.iter().filter(|o| o.ending == Some(Ending::Done));
        done.any(|o| o.branch == b)
    };
    for i in plan.items.iter().filter(|i| !there(&i.branch)) {
        if i.into.is_some() {
            let mut rec = BranchRec::load(&*env.store, &i.branch)?;
            rec.into.clone_from(&i.into);
            rec.save(&*env.store)?;
        }
    }
    Ok(())
}

/// Adds a line to the usage log for a landing that landed a branch, or opened
/// or updated a request; one that did nothing doesn't count.
fn log_use(env: &Env, plan: &Plan, outcomes: &[Outcome]) -> Result<()> {
    let branches = |result: &str| -> Vec<&str> {
        outcomes
            .iter()
            .filter(|o| o.result == result)
            .map(|o| o.branch.as_str())
            .collect()
    };
    let (landed, opened, updated) = (
        branches("landed"),
        branches("requested").len(),
        branches("pushed").len(),
    );
    if landed.is_empty() && opened + updated == 0 {
        return Ok(());
    }
    let line = serde_json::json!({
        "at": env.clock.now(),
        "mode": plan.mode,
        "landed": landed,
        "opened": opened,
        "updated": updated,
    });
    env.store.append("usage.jsonl", &line.to_string())
}

fn print_outcome(o: &Outcome, out: &mut Output) {
    out.line(&format!("{}: {} — {}", o.branch, o.result, o.detail));
    if let Some(url) = &o.request {
        out.line(&format!("  request: {url}"));
    }
    if !o.files.is_empty() {
        out.line(&files_line(o.kind, &o.files));
    }
    for (c, log) in &o.checks {
        out.line(&format!("  {c} failed; output: {log}"));
    }
    for n in &o.next {
        out.line(&format!("  {n}"));
    }
}

/// The files a hold is about.
pub fn files_line(kind: HoldKind, files: &[String]) -> String {
    let what = if kind == HoldKind::Conflict {
        "conflicted"
    } else {
        "files"
    };
    format!("  {what}: {}", names(files))
}

/// `land` refuses to run inside a worktree set up for a task, so an agent
/// can't land its own branch.
fn refuse_in_task_worktree(env: &Env) -> Result<()> {
    let here = env.cwd.canonicalize().unwrap_or_else(|_| env.cwd.clone());
    for w in Worktrees::load(&*env.store)?
        .list
        .iter()
        .filter(|w| w.purpose != "scratch")
    {
        let p = Path::new(&w.path)
            .canonicalize()
            .unwrap_or_else(|_| PathBuf::from(&w.path));
        if here.starts_with(&p) {
            return Err(PawError::refused(format!(
                "this is the worktree git-paw set up for {}; run `git paw land` from the main checkout ({})",
                w.branch,
                env.main.display()
            )));
        }
    }
    Ok(())
}

fn fetch(env: &Env, args: &LandArgs) -> Result<()> {
    let cfg = &env.loaded.config;
    let mut refs: Vec<String> = vec![env.loaded.base_name()?];
    refs.extend(args.branches.iter().cloned());
    for rec in BranchRec::all(&*env.store)? {
        refs.extend(rec.into.clone());
        let tip = env.tip_of(&rec.branch)?;
        if tip.is_some_and(|t| !rec.landed_at(&t)) {
            refs.push(rec.branch);
            refs.extend(rec.target);
        }
    }
    refs.extend(
        cfg.branches
            .values()
            .filter_map(|t| t.land.clone().or_else(|| t.base.clone())),
    );
    if let Some(i) = &args.into {
        refs.push(i.clone());
    }
    refs.sort();
    refs.dedup();
    env.git.fetch(&cfg.land.remote, &refs)
}

/// Whether a branch that was at `old` still has all of that now, amended or not.
fn kept(env: &Env, now: &str, old: &str) -> Result<bool> {
    Ok(env.git.dropped(now, old, None)? == 0 || env.git.lacking(now, old, None)? == 0)
}

/// Whether a branch now at `now` still has some of what its tip `old` was
/// amended into: that may have been undone or dropped since. `known` has the
/// answers so far, as each version leads to the ones after it.
fn has_amended(
    env: &Env,
    past: &Past,
    now: &str,
    old: &str,
    known: &mut BTreeMap<Sha, bool>,
) -> Result<bool> {
    let Some(new) = past.amended.get(old) else {
        return Ok(false);
    };
    if let Some(has) = known.get(old) {
        return Ok(*has);
    }
    known.insert(old.into(), false);
    // It may have been amended several times.
    let has = env.git.tip(new)?.is_some() && plan::some_left(env, now, new)?
        || has_amended(env, past, now, new, known)?;
    known.insert(old.into(), has);
    Ok(has)
}

/// Whether a branch now at `now` still has some of each commit under `old`:
/// what an amended one was made on may have been given up as well. `known` has
/// the answers so far by that commit, which an amend keeps.
fn has_under(env: &Env, now: &str, old: &str, known: &mut BTreeMap<Sha, bool>) -> Result<bool> {
    let Some(under) = env.git.tip(&format!("{old}^"))? else {
        return Ok(true);
    };
    if let Some(has) = known.get(&under) {
        return Ok(*has);
    }
    let mut has = true;
    for sha in env.git.commits(&under, &[now.to_string()])? {
        has = has && plan::some_left(env, now, &sha)?;
    }
    known.insert(under, has);
    Ok(has)
}

/// The tips `b` had that a rebase or an amend replaced, newest first, and whose
/// work it still has at `now`, but for what an amend changed.
fn replaced(env: &Env, b: &str, now: &str, within: &BTreeSet<Sha>) -> Result<Vec<Sha>> {
    let past = env.git.past()?.remove(b).unwrap_or_default();
    let (mut amended, mut under) = (BTreeMap::new(), BTreeMap::new());
    let mut found = Vec::new();
    for old in past.tips.iter().filter(|old| within.contains(*old)) {
        if kept(env, now, old)?
            || has_amended(env, &past, now, old, &mut amended)?
                && has_under(env, now, old, &mut under)?
        {
            found.push(old.clone());
        }
    }
    Ok(found)
}

/// What a landing of `b` at `tip` notes of its replaced tips, and of the ones
/// whose work it gave up: once the branch is gone its log can't tell.
fn replaced_for(env: &Env, b: &str, tip: &str) -> Result<(Vec<Sha>, Vec<Sha>)> {
    let past = env.git.past()?.remove(b).unwrap_or_default();
    let mut gone = past.moved;
    gone.extend(past.amended.into_keys());
    let mut given_up = past.undone;
    let redone = given_up.clone();
    given_up.extend(gone.iter().cloned());
    // Of one it only grew from, the target may have undone a part since: that
    // counts when the branch changed the work itself, as a fixup does.
    let has: BTreeSet<Sha> = env.git.commits(tip, &[])?.into_iter().collect();
    let mut left = past.tips.clone();
    left.retain(|old| !gone.contains(old) && !has.contains(old));
    let same = |old: &Sha| Ok(env.git.lacking(tip, old, None)? == 0);
    gone.extend(sift(env, tip, left, same)?.1);
    gone.retain(|old| !has.contains(old));
    let mut replaced = replaced(env, b, tip, &gone)?;
    // One redone by hand that a branch was made on counts as well, when all it
    // had is there.
    let mut left = past.tips;
    left.extend(redone.iter().cloned());
    left.retain(|old| redone.contains(old) && !gone.contains(old));
    left.retain(|old| env.git.on_a_ref(old).unwrap_or(true));
    let there = |old: &Sha| Ok(env.git.tip(old)?.is_some() && has_work(env, tip, old)?);
    replaced.extend(sift(env, tip, left, there)?.0);
    Ok((replaced, given_up.into_iter().collect()))
}

/// Notes that a branch at `tip` landed on `on`, and on its own target or the
/// default branch when that has its work, where no landing noted it, such as
/// after a merge that `clean` is the first to see: with the branch its log goes,
/// and the branches made on it need what that tells.
pub fn note_landed(env: &Env, rec: &BranchRec, tip: &str, on: String) -> Result<()> {
    let more = [type_target(env, &rec.branch)?, env.loaded.base_name()?];
    let has = |t: &String| match plan::target_tip(env, t) {
        Ok(Some(at)) => has_work(env, &at, tip).unwrap_or(false),
        _ => false,
    };
    let more = more.into_iter().filter(has).collect::<Vec<_>>();
    for target in [on].into_iter().chain(more) {
        let mut before = Landed::load(&*env.store)?.list.into_iter();
        if before.any(|l| l.branch == rec.branch && l.tip == tip && l.target == target) {
            continue;
        }
        let (replaced, given_up) = replaced_for(env, &rec.branch, tip)?;
        let within = |at: Sha| env.git.is_ancestor(tip, &at).unwrap_or(false);
        let how = plan::target_tip(env, &target)?.is_some_and(within);
        Landed::add(
            &*env.store,
            LandedRec {
                branch: rec.branch.clone(),
                tip: tip.into(),
                replaced,
                given_up,
                stacked: host::is_parent(env, rec, &target)?.unwrap_or(true),
                target,
                how: ["squashed", "merged"][usize::from(how)].into(),
                at: env.clock.now(),
                ..LandedRec::default()
            },
        )?;
    }
    Ok(())
}

/// Sorts `left`, older tips of a branch now at `tip`, newest first, into those
/// that `is` holds for and the others. That is slow, so few are asked about:
/// what holds for one does for each under it, and what doesn't for none on it.
fn sift(
    env: &Env,
    tip: &str,
    mut left: Vec<Sha>,
    is: impl Fn(&Sha) -> Result<bool>,
) -> Result<(Vec<Sha>, Vec<Sha>)> {
    let (mut with, mut without, mut next) = (Vec::new(), Vec::new(), 0);
    while next < left.len() {
        let old = left.remove(next);
        if is(&old)? {
            let under = env.git.commits(&old, &[tip.to_string()])?;
            with.extend(left.extract_if(.., |x| under.contains(x)));
            with.push(old);
        } else {
            let on_top = |x: &Sha| env.git.is_ancestor(&old, x).unwrap_or(false);
            without.extend(left.extract_if(.., |x| on_top(x)));
            without.push(old);
        }
        next = left.len() / 2;
    }
    Ok((with, without))
}

/// The newest tip `p` had before a rebase or an amend that is in the history of
/// `b`, at `tip`, and whose work `p` still has: where `b`, made on it, then
/// starts. What `p` was only started from isn't `p`'s, such as when it was made
/// from `b`.
fn tip_before(env: &Env, p: &str, b: &str, tip: &str) -> Result<Option<Sha>> {
    let Some(now) = env.tip_of(p)? else {
        return Ok(None);
    };
    let mut past = env.git.past()?;
    let (its, theirs) = (past.remove(b), past.remove(p).unwrap_or_default());
    let has = env.git.commits(tip, std::slice::from_ref(&now))?;
    let has = has.into_iter();
    let has = has.filter(|sha| theirs.lent(sha, its.as_ref())).collect();
    Ok(replaced(env, p, &now, &has)?.into_iter().next())
}

/// Where `b`, at `tip`, starts by the branches it was made on that `target` has
/// without a landing of their own there: merged by hand, taken along by another,
/// or come by way of a branch such as `staging`. `at` is the commit it is at.
fn on_merged(env: &Env, b: &str, tip: &str, (target, at): (&str, &str)) -> Result<Vec<Sha>> {
    let new = env.git.commits(tip, &[at.to_string()])?;
    let new: BTreeSet<Sha> = new.into_iter().collect();
    let landed = Landed::load(&*env.store)?.list;
    let mut found = Vec::new();
    for (p, past) in env.git.past()? {
        if p == b || !past.tips.iter().any(|sha| new.contains(sha)) {
            continue;
        }
        let here = |l: &LandedRec, now: &Sha| l.branch == p && l.tip == *now && l.target == target;
        if let Some(now) = env.tip_of(&p)?
            && !landed.iter().any(|l| here(l, &now))
            && has_work(env, at, &now)?
        {
            let start = tip_before(env, &p, b, tip)?;
            found.extend(start.filter(|sha| new.contains(sha)));
        }
    }
    Ok(found)
}

/// Whether the commit `on` has all the work up to `tip`: a squash has it under
/// no commit of its own.
pub fn has_work(env: &Env, on: &str, tip: &str) -> Result<bool> {
    // The quicker of the two first.
    let with = env.git.merge_tree(on, tip)?.tree;
    Ok(with.is_some() && with == env.git.merge_tree(on, on)?.tree
        || env.git.lacking(on, tip, None)? == 0)
}

/// The branch's own target, for one that landed on another, such as `staging`,
/// when neither its own nor the default branch has its work yet.
pub fn yet_to_reach(env: &Env, rec: &BranchRec, tip: &str) -> Result<Option<String>> {
    let (home, on) = (type_target(env, &rec.branch)?, target_of(env, rec)?);
    // Its parent's branch is on its way itself.
    if on == home || rec.was_on(&on) && !plan::targets(env).contains(&on) {
        return Ok(None);
    }
    if env.git.tip(&plan::target_ref(env, &home))?.is_none() {
        return Ok(None);
    }
    let landed = Landed::load(&*env.store)?.list;
    // What its last rebase put it on isn't its own work.
    let past = env.git.past()?.remove(&rec.branch).unwrap_or_default();
    let not = past.rebased.map(|(_, onto)| onto);
    // Only moved forward by it, all of it is in there.
    let not = not.filter(|onto| !env.git.is_ancestor(tip, onto).unwrap_or(false));
    for t in [&home, &env.loaded.base_name()?] {
        let Some(at) = env.git.tip(&plan::target_ref(env, t))? else {
            continue;
        };
        if has_work(env, &at, tip)? {
            return Ok(None);
        }
        // Landed there before it went on, it may look changed since: by a
        // conflict solved on the way, or by what came after it there.
        let there = landed.iter().filter(|l| l.branch == rec.branch);
        for l in there.filter(|l| l.target == *t) {
            // Git may have thrown away the commit it landed as.
            if env.git.tip(&l.tip)?.is_some()
                && (l.how != "fast-forward" || env.git.is_ancestor(&l.tip, &at)?)
                && env.git.dropped(&l.tip, tip, not.as_deref())? == 0
            {
                return Ok(None);
            }
        }
    }
    Ok(Some(home))
}

/// As [`yet_to_reach`], when `[land] keep_until_target` keeps such a branch.
pub fn kept_for(env: &Env, rec: &BranchRec, tip: &str) -> Result<Option<String>> {
    if !env.loaded.config.land.keep_until_target {
        return Ok(None);
    }
    yet_to_reach(env, rec, tip)
}

/// The branch a branch lands on: the recorded one, or its type's.
pub fn target_of(env: &Env, rec: &BranchRec) -> Result<String> {
    let gone = |p: &String| Ok::<_, PawError>(!BranchRec::exists(&*env.store, p)?);
    if let Some(t) = &rec.target
        && !(rec.was_on(t) && gone(t)?)
    {
        return Ok(t.clone());
    }
    type_target(env, &rec.branch)
}

/// Whether a branch, now at `tip`, is still on its way to where `--into` sent it.
pub fn bound(env: &Env, rec: &BranchRec, tip: &str) -> bool {
    rec.into.as_ref().is_some_and(|t| {
        let on = plan::target_ref(env, t);
        matches!(env.git.tip(&on), Ok(Some(at)) if !env.git.is_ancestor(tip, &at).unwrap_or(false))
    })
}

/// The branch a branch's type lands on.
pub fn type_target(env: &Env, b: &str) -> Result<String> {
    let kind = env.kind_of(b)?.unwrap_or(None);
    let base = env.loaded.base_name().unwrap_or_default();
    Ok(env.loaded.config.land_target(kind.as_deref(), &base))
}

/// Whether the host still has what a request of `branch` merged into `target`,
/// now at `tip`: when that is gone, the one it landed on, the branch's own
/// target or the default branch has to have the work. The inner error says
/// that none does.
pub fn still_there(
    env: &Env,
    branch: &str,
    target: &str,
    tip: &str,
) -> Result<std::result::Result<(), String>> {
    let at = |t: &str| env.git.tip(&plan::target_ref(env, t));
    if at(target)?.is_some() {
        return Ok(Ok(()));
    }
    // The name may have been used again since it landed.
    let gone = BranchRec::load(&*env.store, target)?;
    if let Some(t) = gone.target.filter(|_| gone.landed)
        && at(&t)?.is_some()
    {
        for sha in [gone.landed_head, gone.landed_tip].into_iter().flatten() {
            if env.git.tip(&sha)?.is_some() && has_work(env, &sha, tip)? {
                return Ok(Ok(()));
            }
        }
    }
    let home = type_target(env, branch)?;
    for t in [&home, &env.loaded.base_name()?] {
        if let Some(b) = at(t)?
            && has_work(env, &b, tip)?
        {
            return Ok(Ok(()));
        }
    }
    Ok(Err(format!(
        "it merged into {target}, which is gone, and {home} doesn't have its work: run `git paw land` first; if that work never got there, land it with `--into {}`",
        arg(&home)
    )))
}

/// Whether all of a branch, now at `tip`, has landed on `target`: what
/// `clean` and `status` go by.
pub fn has_landed(
    env: &Env,
    rec: &BranchRec,
    tip: &str,
    start: Option<&str>,
    target: &str,
    request: Option<&Request>,
) -> Result<bool> {
    let mut into = env.git.tip(&plan::target_ref(env, target))?;
    if into.is_none() && rec.landed {
        // A release branch goes once it is merged itself.
        into = env
            .git
            .tip(&plan::target_ref(env, &env.loaded.base_name()?))?;
    }
    let merged = match request {
        Some(q) => Some(
            q.state == State::Merged
                && host::went_on(env, rec, q, tip)? == Ok(true)
                && host::what_merged(env, rec, q, tip, into.as_deref())?
                    .is_some_and(|(_, since)| since == 0),
        ),
        None => None,
    };
    let mut on = into.clone();
    if rec.was_on(target) && !plan::targets(env).contains(target) {
        // Being in its parent's branch says nothing of where that goes.
        let base = env.loaded.base_name()?;
        on = env.git.tip(&plan::target_ref(env, &base))?;
    }
    let in_target = match &on {
        Some(t) => env.git.is_ancestor(tip, t)?,
        None => false,
    };
    // Someone may have undone a local landing since. One the target still has
    // under other ids, after a rebase of its own, is still landed.
    let kept = || match &into {
        Some(t) if !in_target => Ok(env.git.lacking(t, tip, None)? == 0),
        i => Ok::<_, PawError>(i.is_some()),
    };
    let host = env.loaded.config.land.mode == Mode::Host;
    let safe = !host || still_there(env, &rec.branch, target, tip)?.is_ok();
    Ok(core::has_landed(&LandedFacts {
        recorded: rec.landed_at(tip) && if host { safe } else { kept()? },
        request: merged.map(|m| m && safe),
        in_target,
        worked_on: start != Some(tip)
            && env
                .git
                .moves(&rec.branch)?
                .iter()
                .any(|(_, how)| *how == Move::Made),
    }))
}

/// How long the slowest recorded gate took, as a guide to how long this
/// landing may take.
pub(super) fn last_gate_secs(env: &Env) -> Option<u64> {
    BranchRec::all(&*env.store)
        .ok()?
        .iter()
        .filter_map(|r| r.gate.as_ref().map(|g| g.secs))
        .filter(|s| *s > 0)
        .max()
}

/// Saves a hold, so `status` shows it until the branch's tip moves.
fn hold(env: &Env, o: &Outcome, tip: &str) -> Result<()> {
    let mut rec = BranchRec::load(&*env.store, &o.branch)?;
    rec.cleaned = false;
    rec.hold = Some(HoldRec {
        kind: o.kind,
        tip: tip.to_string(),
        reason: o.detail.clone(),
        files: o.files.clone(),
        checks: o.checks.clone(),
        next: o.next.clone(),
        at: env.clock.now(),
    });
    rec.save(&*env.store)
}

/// Saves a hold for a branch nothing was done to.
fn hold_as_is(env: &Env, o: Outcome, tip: &str) -> Result<Outcome> {
    hold(env, &o, tip)?;
    Ok(o)
}

/// A commit's id, short enough to read.
fn short(sha: &str) -> &str {
    &sha[..sha.len().min(10)]
}

/// How a landing went: each branch it got to, and what stopped it, if
/// anything did.
struct Went {
    outcomes: Vec<Outcome>,
    stopped_by: Option<PawError>,
}

/// Lands one branch: the mode's own part of a landing. Its last argument but
/// one holds the tips this run rebased branches from.
type Step<'e, 's> = dyn FnMut(&Item, &mut Journaled<'e>, &BTreeMap<String, Sha>, &mut Output) -> Result<Outcome>
    + 's;

/// The signal that ended the run, or `e`. It also reaches the git command that
/// was running, and what that git says is then beside the point.
fn signal_or(env: &Env, e: PawError) -> PawError {
    (env.procs.interrupted()).map_or(e, PawError::Interrupted)
}

/// Takes each branch in the plan's order through `step`, holding its target's
/// lock. A branch waits when one it is built on didn't land, or it would carry
/// that one's commits along. An error or a signal puts back what is open and
/// ends the run, keeping what already landed.
fn each<'e>(env: &'e Env, plan: &Plan, step: &mut Step<'e, '_>, out: &mut Output) -> Result<Went> {
    let mut went = Went {
        outcomes: Vec::new(),
        stopped_by: None,
    };
    let mut stopped: BTreeMap<String, Ending> = BTreeMap::new();
    let mut from: BTreeMap<String, Sha> = BTreeMap::new();
    let tips = plan.items.iter().map(|i| (&i.branch, i.tip.clone()));
    let mut tips: BTreeMap<_, _> = tips.collect();
    let mut journals: BTreeMap<String, Journaled<'_>> = BTreeMap::new();
    let mut locks = Vec::new();
    for item in &plan.items {
        let b = &item.branch;
        let mut under = item.under.iter();
        let waits = under.find_map(|p| stopped.get(p).map(|e| (p, *e)));
        if let Some((p, e)) = waits {
            went.outcomes.push(waits_on(b, p, e));
            stopped.insert(b.clone(), e);
            continue;
        }
        // The plan, and the person's yes, were about the commits it had then.
        let now = match env.tip_of(b) {
            Ok(now) => now,
            Err(e) => {
                went.stopped_by = Some(signal_or(env, e));
                break;
            }
        };
        if now.as_ref() != tips.get(b) {
            let why = match now {
                Some(_) => "it changed after this plan was made; land again once its work is done",
                None => "it is gone since this plan was made",
            };
            went.outcomes.push(Outcome::in_use(b, why));
            stopped.insert(b.clone(), Ending::InUse);
            continue;
        }
        if !journals.contains_key(&item.target) {
            match env.store.lock(
                &format!("target-{}", branch_key(&item.target)),
                Duration::from_secs(2),
            ) {
                Ok(l) => locks.push(l),
                Err(e) => {
                    went.stopped_by = Some(e);
                    break;
                }
            }
            match Journaled::new(env, &item.target, out) {
                Ok(j) => journals.insert(item.target.clone(), j),
                Err(e) => {
                    went.stopped_by = Some(e);
                    break;
                }
            };
        }
        let Some(j) = journals.get_mut(&item.target) else {
            break;
        };
        let was = env.tip_of(&item.target).ok().flatten();
        match stop_on_signal(env).and_then(|()| step(item, j, &from, out)) {
            Ok(o) => {
                // What lands on one that lands later itself was in the plan too.
                if let Some(at) = tips
                    .get_mut(&item.target)
                    .filter(|at| was.as_ref() == Some(at))
                    && let Ok(Some(to)) = env.tip_of(&item.target)
                    && o.tip.as_ref() == Some(&to)
                {
                    *at = to;
                }
                // A child that lands elsewhere leaves this one's commits out too.
                let apart = |i: &Item| i.parent.as_ref() == Some(b) && i.target != item.target;
                let apart = || plan.items.iter().any(apart);
                if o.tip.as_ref().is_some_and(|t| *t != item.tip || apart()) {
                    from.insert(b.clone(), item.tip.clone());
                }
                if let Some(e @ (Ending::Held | Ending::InUse | Ending::Declined)) = o.ending {
                    stopped.insert(b.clone(), e);
                }
                went.outcomes.push(o);
            }
            Err(e) => {
                let e = signal_or(env, e);
                let mut o = Outcome::held(b, format!("stopped: {e}"));
                // What can't be put back now stays in the journal, for the
                // next `land` or `doctor --fix`.
                let back = j.put_back_open(out).unwrap_or_else(|why| {
                    vec![format!("{why}; `git paw doctor --fix` puts back the rest")]
                });
                for said in back {
                    o.detail.push_str("; ");
                    o.detail.push_str(&said);
                }
                went.outcomes.push(o);
                went.stopped_by = Some(e);
                break;
            }
        }
    }
    for (_, j) in journals {
        j.finish()?;
    }
    drop(locks);
    Ok(went)
}

#[cfg(test)]
mod tests;
