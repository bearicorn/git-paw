//! `git paw land`: forecast, order, then land each branch: by fast-forward
//! in local mode, by pushing and following a request in host mode.

mod attempt;
pub mod host;
mod local;
pub mod own;
pub mod plan;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;

use crate::app::records::{
    BranchRec, HoldKind, HoldRec, Landed, LandedRec, Starts, Worktrees, branch_key,
};
use crate::app::{Env, deleted};
use crate::args::LandArgs;
use crate::config::Mode;
use crate::core::land::{self as core, Ending, LandedFacts, exit_for};
use crate::core::own::{Known, worked};
use crate::core::requests::{Request, State};
use crate::error::{Exit, PawError, Result};
use crate::output::Output;
use crate::ports::Sha;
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
    let asking = !args.dry_run && env.ask.can_ask();
    plan::print(env, &plan, asking, out);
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
    // What `--base` leaves out of a branch is on none once that is rebased.
    let parts = || plan.items.iter().filter(|i| i.cut && i.base.is_some());
    for i in parts() {
        deleted::keep_whole(env, &i.branch, &i.tip)?;
    }
    let went = if host {
        host::land(env, args, &plan, out)?
    } else {
        local::land(env, args, &plan, out)?
    };
    for o in &went.outcomes {
        print_outcome(o, out);
    }
    // Put back as it was, or not started: nothing was left out of it after all.
    for i in parts() {
        if env.tip_of(&i.branch)?.as_ref() == Some(&i.tip) {
            deleted::drop_whole(env, &i.branch, &i.tip)?;
        }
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

/// Whether something of the plan is to land: asks about each branch whose commits
/// may not all have been made on it, and about the whole plan of a bare landing.
/// A branch the person says no to leaves the plan.
fn agreed(env: &Env, args: &LandArgs, plan: &mut Plan, out: &mut Output) -> Result<bool> {
    let bare = plan.bare && !args.all;
    if bare && !env.ask.can_ask() {
        return Err(PawError::refused(format!(
            "a bare land asks first, and this is no terminal: name the branches ({}) or pass --all",
            plan.command
        )));
    }
    let known = plan.left_out.len();
    let host = env.loaded.config.land.mode == Mode::Host;
    plan.leave_out(&mut |i| {
        if host || i.asks.is_empty() {
            return None;
        }
        out.note(&format!("{}. It would put these on {}:", i.why_ask(), i.target));
        for c in plan::listing(env, &i.commits) {
            out.note(&format!("  {c}"));
        }
        let ask = match i.commits.len() {
            1 => format!("Land this commit of {}?", i.branch),
            n => format!("Land all {n} commits of {}?", i.branch),
        };
        if env.procs.interrupted().is_none() && env.ask.yes_no(&ask) {
            i.asks.clear();
            i.leaves_out.clear();
            i.base = None;
            i.said = Some(Known {
                tip: i.tip.clone(),
                on: Some(i.target.clone()),
                ..Known::default()
            });
            return None;
        }
        Some(format!(
            "you said no to landing all of it; to land only what comes after one of its commits: {}",
            plan::with_base(env, i, "<commit>")
        ))
    });
    stop_on_signal(env)?;
    // Their commits were listed with the question.
    for l in &plan.left_out[known..] {
        out.line(&format!("  left out: {} — {}", l.branch, l.reason));
    }
    for i in &plan.items {
        if let Some(said) = &i.said {
            let log = env.git.log_of(&own::head(&i.branch))?;
            Starts::note(env, &i.branch, said.clone().now(&log))?;
        }
    }
    let n = plan.items.len();
    let ask = match n {
        1 => "Land this branch?".into(),
        n => format!("Land these {n} branches?"),
    };
    let yes = n > 0 && (!bare || env.ask.yes_no(&ask));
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
        let within = |at: Sha| env.git.is_ancestor(tip, &at).unwrap_or(false);
        let how = plan::target_tip(env, &target)?.is_some_and(within);
        Landed::add(
            &*env.store,
            LandedRec {
                branch: rec.branch.clone(),
                tip: tip.into(),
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

/// Whether the commit `on` has all the work up to `tip`: a squash has it under
/// no commit of its own.
pub fn has_work(env: &Env, on: &str, tip: &str) -> Result<bool> {
    // The quicker of the two first.
    Ok(has_still(env, on, tip)? || env.git.lacking(on, tip, None)? == 0)
}

/// Whether the commit `on` has the work up to `tip` as it was: nothing there undid
/// or changed it since.
pub fn has_still(env: &Env, on: &str, tip: &str) -> Result<bool> {
    let with = env.git.merge_tree(on, tip)?.tree;
    Ok(with.is_some() && with == env.git.merge_tree(on, on)?.tree)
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
    // What its last rebase put it on isn't its own work, unless that only moved
    // it forward.
    let log = env.git.log_of(&own::head(&rec.branch))?;
    let not = own::put_on(&log).filter(|o| !env.git.is_ancestor(tip, o).unwrap_or(false));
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
                && (own::only_rebased(&log, &l.tip) || own::keeps(env, &l.tip, tip, not)?)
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
            && (env.git.log_of(&own::head(&rec.branch))?.iter()).any(|s| worked(&s.why)),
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

/// Why a branch doesn't land when its tip isn't what the plan, and the person's
/// yes, were about.
fn changed(now: Option<&Sha>, then: Option<&Sha>) -> Option<&'static str> {
    (now != then).then_some(match now {
        Some(_) => "it changed after this plan was made; land again once its work is done",
        None => "it is gone since this plan was made",
    })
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
        let now = match env.tip_of(b) {
            Ok(now) => now,
            Err(e) => {
                went.stopped_by = Some(signal_or(env, e));
                break;
            }
        };
        if let Some(why) = changed(now.as_ref(), tips.get(b)) {
            went.outcomes.push(Outcome::in_use(b, why));
            stopped.insert(b.clone(), Ending::InUse);
            continue;
        }
        let item = &Item {
            tip: now.unwrap_or_default(),
            ..item.clone()
        };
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
