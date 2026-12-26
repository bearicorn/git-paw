//! One branch's way to its landing, the same in both modes: where it is
//! rebased, the journal that can put it back, the gate, and its holds.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::plan::{Item, lasting, targets};
use super::{Outcome, hold, short};
use crate::app::Env;
use crate::app::checks::{GateInput, GateRun, run_gate};
use crate::app::records::{
    BranchRec, GateRec, HoldKind, Journal, JournalEntry, WorktreeRec, Worktrees, branch_key, read,
    write,
};
use crate::app::worktree::{Place, gone, in_use, place, scratch, stopped, tear_down, touched};
use crate::config::Mode;
use crate::core::land::Ending;
use crate::core::ticks;
use crate::core::verify::{checks_to_run, needs_setup};
use crate::error::{PawError, Result};
use crate::output::Output;
use crate::ports::{RebaseOutcome, Sha};
use crate::util::{arg, names};

/// The journal for one target, written before anything moves.
pub(super) struct Journaled<'a> {
    env: &'a Env,
    j: Journal,
    rel: String,
}

/// Whether an entry's branch may still be somewhere else than it was.
fn open(e: &JournalEntry) -> bool {
    matches!(e.phase.as_str(), "started" | "rebasing" | "rebased")
}

impl<'a> Journaled<'a> {
    /// The journal for a target whose lock is held. One is there already when
    /// a `land` was killed since this one began: its branches are put back
    /// first, and one that can't be stays in it.
    pub(super) fn new(env: &'a Env, target: &str, out: &mut Output) -> Result<Self> {
        let rel = Journal::rel(target);
        let mut j = read::<Journal>(&*env.store, &rel)?.unwrap_or_default();
        for said in restore(env, &mut j, true, out) {
            out.note(&format!("a land was killed: {said}"));
        }
        j.target = target.to_string();
        j.pid = env.procs.own_pid();
        j.at = env.clock.now();
        j.entries.retain(open);
        Ok(Journaled { env, j, rel })
    }

    fn save(&self) -> Result<()> {
        write(&*self.env.store, &self.rel, &self.j)
    }

    fn start(&mut self, branch: &str, spot: &Spot, old: &str) -> Result<()> {
        self.j.entries.retain(|e| e.branch != branch);
        self.j.entries.push(JournalEntry {
            branch: branch.to_string(),
            worktree: spot.path().display().to_string(),
            scratch: matches!(spot, Spot::Scratch(_)),
            old_tip: old.to_string(),
            phase: "started".into(),
            ..JournalEntry::default()
        });
        self.save()
    }

    fn change(&mut self, branch: &str, change: impl FnOnce(&mut JournalEntry)) -> Result<()> {
        if let Some(e) = self.j.entries.iter_mut().find(|e| e.branch == branch) {
            change(e);
        }
        self.save()
    }

    /// Puts a branch back on its old tip; the text says why when it couldn't.
    fn put_back(&mut self, branch: &str, out: &mut Output) -> Result<Option<String>> {
        let Some(e) = self.j.entries.iter().find(|e| e.branch == branch).cloned() else {
            return Ok(None);
        };
        let left = put_back(self.env, &e, None, false, out)?;
        let phase = if left.is_some() { "left" } else { "restored" };
        self.change(branch, |e| e.phase = phase.into())?;
        Ok(left)
    }

    /// Puts back whatever an error or a signal left open.
    pub(super) fn put_back_open(&mut self, out: &mut Output) -> Result<Vec<String>> {
        let said = restore(self.env, &mut self.j, false, out);
        self.save()?;
        Ok(said)
    }

    /// Removes the journal, unless something in it is still to be put back.
    pub(super) fn finish(self) -> Result<()> {
        if self.j.entries.iter().any(open) {
            return Ok(());
        }
        self.env.store.remove(&self.rel)
    }
}

/// Puts back every branch a journal has open, and says how each went. One
/// that can't be put back now stays open, and doesn't keep the rest from it.
/// `killed`: the `land` that wrote it is gone, and people may have gone on.
fn restore(env: &Env, j: &mut Journal, killed: bool, out: &mut Output) -> Vec<String> {
    let mut said = Vec::new();
    for e in j.entries.iter_mut().filter(|e| open(e)) {
        said.push(match put_back(env, e, Some(&j.target), killed, out) {
            Ok(left) => {
                e.phase = if left.is_some() { "left" } else { "restored" }.into();
                left.unwrap_or_else(|| {
                    format!("{} is back on its old tip, {}", e.branch, short(&e.old_tip))
                })
            }
            Err(why) => format!(
                "{} couldn't be put back on {} ({why}); the next `git paw land` or `git paw doctor --fix` tries again",
                e.branch, e.old_tip
            ),
        });
    }
    said
}

/// Puts a branch back on the tip it had before a landing rebased it. Its own
/// work is never reset: when the branch gained commits since, or its worktree
/// has uncommitted changes, it stays as it is and the text says why, naming
/// both tips. So does one that is on `target` already: a `land` was killed
/// right after it moved the target.
fn put_back(
    env: &Env,
    e: &JournalEntry,
    target: Option<&str>,
    killed: bool,
    out: &mut Output,
) -> Result<Option<String>> {
    let (b, wt) = (e.branch.as_str(), Path::new(&e.worktree));
    if e.scratch {
        drop_scratch(env, &e.worktree, out)?;
    } else if e.phase == "rebasing" && env.files.exists(wt) {
        match env.git.own_rebase(wt)? {
            // Someone found it stopped, and resolved what stopped it.
            Some(true) if killed => {
                return Ok(Some(format!("{b} stays as it is: {}", stopped(wt))));
            }
            Some(_) => env.git.rebase_abort(wt)?,
            None => {}
        }
    }
    let name = format!("refs/heads/{b}");
    let Some(now) = env.git.tip(&name)? else {
        return Ok(Some(format!(
            "{b} is gone; it was at {}, which `git branch {} {}` brings back",
            short(&e.old_tip),
            arg(b),
            e.old_tip
        )));
    };
    if now == e.old_tip {
        return Ok(None);
    }
    let left = |why: &str| {
        Ok(Some(format!(
            "{b} {why}, so it stays as it is: now at {now}, before landing at {}",
            e.old_tip
        )))
    };
    let ours = match &e.new_tip {
        Some(n) => *n == now,
        // Stopped between the end of the rebase and the note of its tip.
        None if e.phase == "rebasing" => env.git.rebased_from(b)?.as_ref() == Some(&e.old_tip),
        // git-paw never moved it.
        None => false,
    };
    if !ours {
        return left("was moved or gained commits meanwhile");
    }
    let cfg = &env.loaded.config.land;
    if let Some(t) = target.filter(|_| cfg.mode == Mode::Local)
        && env
            .git
            .is_ancestor(&now, &format!("refs/heads/{t}"))
            .unwrap_or(false)
    {
        return left(&format!("had landed on {t}"));
    }
    if cfg.mode == Mode::Host
        && env.git.tip(&format!("refs/remotes/{}/{b}", cfg.remote))? == Some(now.clone())
    {
        let mut rec = BranchRec::load(&*env.store, b)?;
        rec.pushed_tip(&now);
        rec.unsure = None;
        rec.save(&*env.store)?;
        return left("was already pushed");
    }
    let checked_out = env
        .git
        .worktrees()?
        .into_iter()
        .find(|w| w.branch.as_deref() == Some(b) && !w.prunable);
    match checked_out {
        Some(w) => {
            let dirty = env.git.dirty_paths(&w.path, false)?;
            if !dirty.is_empty() {
                return left(&format!(
                    "has uncommitted changes in {} ({})",
                    w.path.display(),
                    names(&dirty)
                ));
            }
            if let Err(why) = env.git.reset_keep(&w.path, &e.old_tip) {
                return left(&format!("couldn't be moved back ({why})"));
            }
        }
        None => env.git.update_ref(&name, &e.old_tip, Some(&now))?,
    }
    // What setup installed belongs to the rebased commit: run it again when
    // the way back changes a file it depends on.
    let on = &env.loaded.config.verify.setup_on;
    let undone = env.git.changed_paths(&e.old_tip, &now).unwrap_or_default();
    if needs_setup(Some(&[]), &[], &undone, on) {
        Worktrees::update(&*env.store, |all| {
            if let Some(w) = all.list.iter_mut().find(|w| w.path == e.worktree) {
                w.setup = None;
            }
            Ok(())
        })?;
    }
    touched(env, b)?;
    Ok(None)
}

/// Removes a scratch worktree with its hook; one that won't go is noted, for
/// `doctor --fix`.
fn drop_scratch(env: &Env, path: &str, out: &mut Output) -> Result<()> {
    let rec = Worktrees::load(&*env.store)?
        .list
        .into_iter()
        .find(|w| w.path == path && w.purpose == "scratch");
    if let Some(r) = rec
        && let Err(e) = tear_down(env, &r, true, true)
    {
        out.note(&format!(
            "the scratch worktree {path} is still there ({e}); `git paw doctor --fix` removes it"
        ));
    }
    Ok(())
}

/// Scratch worktrees whose command ended without removing them.
pub fn dead_scratch(env: &Env) -> Result<Vec<WorktreeRec>> {
    Ok(Worktrees::load(&*env.store)?
        .list
        .into_iter()
        .filter(|w| w.purpose == "scratch" && !w.pid.is_some_and(|p| env.procs.pid_alive(p)))
        .collect())
}

/// Puts right what a killed `land` left: the branches in each journal whose
/// target no `land` holds, and scratch worktrees. Says what it did.
pub fn restore_killed(env: &Env, out: &mut Output) -> Result<Vec<String>> {
    let mut said = Vec::new();
    for f in env.store.list("land")? {
        let rel = format!("land/{f}");
        let Some(mut j) = read::<Journal>(&*env.store, &rel)? else {
            continue;
        };
        // The lock, not the pid, says whether that `land` still runs: a pid
        // is soon some other program's.
        let _lock = match env
            .store
            .lock(&format!("target-{}", branch_key(&j.target)), Duration::ZERO)
        {
            Ok(l) => l,
            Err(PawError::Refused(_)) => continue,
            Err(e) => return Err(e),
        };
        said.extend(restore(env, &mut j, true, out));
        if j.entries.iter().any(open) {
            write(&*env.store, &rel, &j)?;
        } else {
            env.store.remove(&rel)?;
        }
    }
    for w in dead_scratch(env)? {
        drop_scratch(env, &w.path, out)?;
        said.push(format!("removed the scratch worktree {}", w.path));
    }
    Ok(said)
}

/// Where a branch is rebased: its clean worktree, or a scratch one.
enum Spot {
    /// Its own worktree.
    Own(PathBuf),
    /// A scratch worktree, removed afterwards.
    Scratch(WorktreeRec),
}

impl Spot {
    fn path(&self) -> PathBuf {
        match self {
            Spot::Own(p) => p.clone(),
            Spot::Scratch(r) => PathBuf::from(&r.path),
        }
    }
}

/// Finds where a branch can be rebased, or why it can't: changes that aren't
/// committed hold it, and a worktree in use skips it unless it was named.
fn spot(
    env: &Env,
    item: &Item,
    force: bool,
    out: &mut Output,
) -> Result<std::result::Result<Spot, Outcome>> {
    let b = &item.branch;
    let held = |files: Vec<String>, why: String| {
        let mut o = Outcome::held(b, why);
        o.files = files;
        Ok(Err(o))
    };
    let wt = match place(env, b)? {
        Place::Nowhere => return Ok(Ok(Spot::Scratch(scratch(env, b)?))),
        Place::Gone(wt) => return held(Vec::new(), gone(&wt)),
        Place::Stopped(wt) => {
            return Ok(Err(Outcome::in_use(b, stopped(&wt))));
        }
        Place::Dirty(wt, files) => {
            let why = format!(
                "uncommitted changes in {}: commit or discard them, then land again{}",
                wt.display(),
                submodules(env, &wt, &files)
            );
            return held(files, why);
        }
        Place::Untracked(wt, files) if !(item.named && force) => {
            return held(
                files,
                format!(
                    "untracked files in {}, which its checks would see and the commit wouldn't have: commit, delete or ignore them ({IGNORE}), or leave them out with: git paw land {} --force",
                    wt.display(),
                    arg(b)
                ),
            );
        }
        Place::Untracked(wt, _) | Place::Clean(wt) => wt,
    };
    let busy = in_use(env, &wt, b)?;
    if let Some(note) = &busy.note {
        out.note(&format!("{b}: {note}"));
    }
    if busy.locked {
        return Ok(Err(Outcome::in_use(
            b,
            format!(
                "git's index lock is in its worktree {}: a git command is running there, or one crashed and left it",
                wt.display()
            ),
        )));
    }
    match busy.why {
        Some(why) if !item.named => Ok(Err(Outcome::in_use(
            b,
            format!(
                "its worktree looks in use ({why}); land it when its agent is done, or name it: git paw land {}",
                arg(b)
            ),
        ))),
        Some(why) => {
            out.note(&format!(
                "warning: {b}'s worktree looks in use ({why}); landing it, since you named it"
            ));
            Ok(Ok(Spot::Own(wt)))
        }
        None => Ok(Ok(Spot::Own(wt))),
    }
}

/// Where to ignore a file so that a landing sees it.
const IGNORE: &str = "in this branch's own .gitignore, or in .git/info/exclude for this clone";

/// What to do instead about a submodule that shows as changed because the
/// commit it should be at moved.
pub(super) fn submodules(env: &Env, wt: &Path, files: &[String]) -> String {
    let subs = files
        .iter()
        .filter(|f| env.files.exists(&wt.join(f).join(".git")));
    let subs: Vec<String> = subs.cloned().collect();
    if subs.is_empty() {
        return String::new();
    }
    let list = names(&subs);
    format!(
        "; if you didn't change submodule {list} yourself, run `git submodule update` there instead"
    )
}

/// The hold for a rebase that would write over files git ignores in the
/// branch's own worktree, such as a `.env` the target tracks now.
fn overwrites(
    env: &Env,
    b: &str,
    wt: &Path,
    old: &str,
    onto: (&str, &str),
) -> Result<Option<Outcome>> {
    let mut new = env.git.deleted_paths(onto.0, old)?;
    new.retain(|p| env.files.exists(&wt.join(p)));
    if new.is_empty() {
        return Ok(None);
    }
    let files = env.git.ignored_among(wt, &new)?;
    if files.is_empty() {
        return Ok(None);
    }
    let mut o = Outcome::held(
        b,
        format!(
            "{} has files now that git ignores in {}, and rebasing would write over them: move them away, then land again",
            onto.1,
            wt.display()
        ),
    );
    o.files = files;
    Ok(Some(o))
}

/// What a branch needs before it can land.
pub(super) struct Want<'a> {
    /// Its tip.
    pub old: &'a str,
    /// The commit to rebase onto, and that commit's name; `None` to stay put.
    pub onto: Option<(&'a str, &'a str)>,
    /// Rebase only the commits after this one.
    pub upstream: Option<&'a str>,
    /// The checks to run; `None` when no gate is configured.
    pub checks: Option<Vec<String>>,
    /// The hold for a rebased commit with no gate.
    pub no_gate: &'a str,
    /// Land it despite untracked files, when named.
    pub force: bool,
}

/// A branch rebased and gated, ready to land.
pub(super) struct Attempt<'a, 'e> {
    env: &'e Env,
    item: &'a Item,
    j: &'a mut Journaled<'e>,
    spot: Spot,
    /// Its tip before.
    pub old: Sha,
    /// Its tip now.
    pub tip: Sha,
}

/// Rebases a branch where it is and runs its checks there; `Err` is how it
/// ended instead, with the branch back on its old tip.
pub(super) fn prepare<'a, 'e>(
    env: &'e Env,
    item: &'a Item,
    j: &'a mut Journaled<'e>,
    want: Want<'_>,
    out: &mut Output,
) -> Result<std::result::Result<Attempt<'a, 'e>, Outcome>> {
    let b = item.branch.as_str();
    if let Some(o) = not_rebased(env, item, &want)? {
        hold(env, &o, want.old)?;
        return Ok(Err(o));
    }
    let spot = match spot(env, item, want.force, out)? {
        Ok(s) => s,
        Err(o) => {
            if o.ending == Some(Ending::Held) {
                hold(env, &o, want.old)?;
            }
            return Ok(Err(o));
        }
    };
    if let (Some(onto), Spot::Own(wt)) = (want.onto, &spot)
        && let Some(o) = overwrites(env, b, wt, want.old, onto)?
    {
        hold(env, &o, want.old)?;
        return Ok(Err(o));
    }
    j.start(b, &spot, want.old)?;
    let mut a = Attempt {
        env,
        item,
        j,
        spot,
        old: want.old.to_string(),
        tip: want.old.to_string(),
    };
    let mut changed = Vec::new();
    if let Some((sha, name)) = want.onto {
        a.j.change(b, |e| e.phase = "rebasing".into())?;
        match rebase(env, &a.spot.path(), sha, want.upstream)? {
            Ok(new) => a.tip = new,
            Err(stop) => {
                // A signal reaches the rebase too, and stops it halfway.
                stop_on_signal(env)?;
                let o = match stop {
                    Stop::Conflict(files, start) => {
                        conflict_hold(item, files, a.own(), name, start.as_deref())
                    }
                    Stop::Git(why) => {
                        Outcome::held(b, format!("git couldn't rebase it onto {name}: {why}"))
                    }
                };
                return a.give_up(o, out).map(Err);
            }
        }
        let tip = a.tip.clone();
        a.j.change(b, |e| {
            e.phase = "rebased".into();
            e.new_tip = Some(tip);
        })?;
        touched(env, b)?;
        changed = env.git.changed_paths(&a.old, &a.tip).unwrap_or_default();
    }
    stop_on_signal(env)?;
    let Some(names) = want.checks else {
        if a.tip != a.old {
            let o = Outcome::held(b, want.no_gate);
            return a.give_up(o, out).map(Err);
        }
        return Ok(Ok(a));
    };
    let run = gate(env, item, &a.spot.path(), &a.tip, &names, &changed, out)?;
    touched(env, b)?;
    if let Some(run) = run.as_ref().filter(|r| !r.passed()) {
        // One left by a branch `topic`, gone by now, keeps `topic/one` from
        // having its own.
        for (i, _) in b.match_indices('/') {
            let _ = env.git.delete_ref(&format!("refs/paw/held/{}", &b[..i]));
        }
        if let Err(e) = env
            .git
            .update_ref(&format!("refs/paw/held/{b}"), &a.tip, None)
        {
            out.note(&format!(
                "{b}: the commit that failed has no ref to keep it: {e}"
            ));
        }
        let o = gate_hold(item, run, a.own(), &a.tip, a.tip != a.old);
        return a.give_up(o, out).map(Err);
    }
    if let Some(o) = a.worked_on()? {
        return a.leave(o, out).map(Err);
    }
    let (made, edited) = run.map(|r| (r.disturbed, r.edited)).unwrap_or_default();
    let allowed = item.named && want.force;
    if !(made.is_empty() || allowed) {
        let why = if edited {
            "its checks changed files git tracks, so they passed on files the commit doesn't have: run the checks on the branch, commit what they change, then land again".into()
        } else {
            format!(
                "its checks left files that git neither tracks nor ignores, and the commit wouldn't have what a check may have needed: ignore them ({IGNORE}) or commit them, then land again"
            )
        };
        let mut o = Outcome::held(b, why);
        o.files = made;
        return a.give_up(o, out).map(Err);
    }
    Ok(Ok(a))
}

/// `Err` once a signal arrived.
pub(super) fn stop_on_signal(env: &Env) -> Result<()> {
    match env.procs.interrupted() {
        Some(sig) => Err(PawError::Interrupted(sig)),
        None => Ok(()),
    }
}

impl Attempt<'_, '_> {
    /// The branch's own worktree, for a hold to name.
    fn own(&self) -> Option<&Path> {
        match &self.spot {
            Spot::Own(p) => Some(p),
            Spot::Scratch(_) => None,
        }
    }

    /// The hold for a branch someone worked on while its checks ran: what
    /// would land is no longer all there is.
    fn worked_on(&self) -> Result<Option<Outcome>> {
        let b = &self.item.branch;
        let now = self.env.tip_of(b)?.unwrap_or_default();
        let both = format!(
            "it stays as it is: now at {now}, before landing at {}",
            self.old
        );
        if now != self.tip {
            return Ok(Some(Outcome::held(
                b,
                format!("it gained commits while its checks ran, so it didn't land and {both}"),
            )));
        }
        let Some(wt) = self.own() else {
            return Ok(None);
        };
        let files = self.env.git.dirty_paths(wt, false)?;
        if files.is_empty() {
            return Ok(None);
        }
        let mut o = Outcome::held(
            b,
            format!(
                "files changed in {} while its checks ran, so it didn't land and {both}; commit or discard them (a check that writes tracked files does this every time){}",
                wt.display(),
                submodules(self.env, wt, &files)
            ),
        );
        o.files = files;
        Ok(Some(o))
    }

    /// Ends in a hold with the branch back on its old tip.
    pub(super) fn give_up(self, mut o: Outcome, out: &mut Output) -> Result<Outcome> {
        let left = self.j.put_back(&self.item.branch, out)?;
        let mut tip = self.old.clone();
        if let Some(why) = left {
            o.detail = format!("{}; {why}", o.detail);
            tip = self.env.tip_of(&self.item.branch)?.unwrap_or(tip);
        } else if self.tip != self.old {
            o.detail.push_str("; the branch is back on its old tip, ");
            o.detail.push_str(short(&self.old));
        }
        hold(self.env, &o, &tip)?;
        Ok(o)
    }

    /// Ends in a hold with the branch as it is now.
    pub(super) fn leave(self, o: Outcome, out: &mut Output) -> Result<Outcome> {
        let b = &self.item.branch;
        let now = self.env.tip_of(b)?.unwrap_or_default();
        hold(self.env, &o, &now)?;
        self.end("left", out)?;
        Ok(o)
    }

    /// The branch landed or was pushed: nothing to put back any more.
    pub(super) fn landed(self, out: &mut Output) -> Result<()> {
        self.end("landed", out)
    }

    fn end(self, phase: &str, out: &mut Output) -> Result<()> {
        self.j
            .change(&self.item.branch, |e| e.phase = phase.into())?;
        if let Spot::Scratch(r) = &self.spot {
            drop_scratch(self.env, &r.path, out)?;
        }
        Ok(())
    }
}

/// The hold for a branch that must not be rebased: others land on it, or a
/// merge commit of its own would lose something.
fn not_rebased(env: &Env, item: &Item, want: &Want<'_>) -> Result<Option<Outcome>> {
    let b = item.branch.as_str();
    let Some((sha, name)) = want.onto else {
        return Ok(None);
    };
    if targets(env).contains(b) {
        let why = if env.loaded.base_name()? == b {
            // The other way round would bring the target's unreleased work here.
            let (b, name) = (arg(b), arg(name));
            format!(
                "it is the default branch, so it isn't rebased onto {name}: take it in there instead, with `git switch {name}` and `git merge {b}`"
            )
        } else {
            format!(
                "other branches land on it, so it isn't rebased onto {name}: merge {name} into it first"
            )
        };
        return Ok(Some(Outcome::held(b, why)));
    }
    // A landing it is on top of says nothing of merges the target got since.
    let not: Vec<Sha> = want
        .upstream
        .into_iter()
        .chain([sha])
        .map(Into::into)
        .collect();
    let Some((merge, mut o)) = own_merge(env, b, want.old, &not, name)? else {
        return Ok(None);
    };
    o.next.extend(fold(env, item, want, (sha, name), &merge)?);
    let on_it: Vec<String> = (env.git.branches()?.into_iter())
        .filter(|x| x.name != b && !lasting(env, &x.name).unwrap_or(true))
        .filter(|x| env.git.is_ancestor(want.old, &x.tip).unwrap_or(false))
        .map(|x| x.name)
        .collect();
    if !on_it.is_empty() {
        o.next.push(format!(
            "then leave its old commits out of {}, where that is checked out: git rebase --onto {} {}",
            names(&on_it),
            arg(b),
            short(want.old)
        ));
    }
    o.next.push(format!("then: git paw land {}", arg(b)));
    Ok(Some(o))
}

/// The steps that make a branch one commit to keep what its `merge` holds. What
/// it was built on stays out of that commit: the target may have it by other
/// ids, and what was taken out of it since would come back.
fn fold(
    env: &Env,
    item: &Item,
    want: &Want<'_>,
    (sha, name): (&str, &str),
    merge: &str,
) -> Result<Vec<String>> {
    let b = &item.branch;
    let base = env.git.merge_base(sha, want.old)?;
    let own = |at: &str| {
        let has = |x: &Sha| env.git.is_ancestor(at, x).unwrap_or(true);
        !base.as_ref().is_some_and(has)
    };
    let name = arg(name);
    let keep = format!("to keep them, make {b} one commit, where it is checked out:");
    // One commit has all that was merged into it, also what the target undid
    // since: its own work is all that is left when it is up to date.
    let from = |at: &str| {
        format!(
            "{keep} git merge {name}, git reset --soft {}, then git commit",
            short(at)
        )
    };
    if let Some(at) = want.upstream.filter(|at| own(at)) {
        return Ok(vec![from(at)]);
    }
    let all = format!("{keep} git reset --soft $(git merge-base {name} HEAD), then git commit");
    let Some((p, at)) = item.outdated.iter().find(|(_, at)| own(at)) else {
        return Ok(vec![all]);
    };
    let off = format!("git rebase --onto {name} {}", short(at));
    if !env.git.is_ancestor(merge, at)? {
        return Ok(vec![format!("{}, then {off}", from(at))]);
    }
    let gone = format!(
        "{p} had that merge and has changed or given it up since; to leave it out, where {b} is checked out: {off}"
    );
    Ok(vec![gone, all])
}

/// The merge commit of a branch that holds changes of its own, and the hold:
/// the rebase leaves merge commits out, and those changes with them. A merge
/// that only put checkbox ticks together loses nothing.
fn own_merge(
    env: &Env,
    b: &str,
    tip: &str,
    not: &[Sha],
    onto: &str,
) -> Result<Option<(Sha, Outcome)>> {
    let globs = env.loaded.config.land.tick_globs();
    let only_ticks = |merge: &str, path: &str| -> Result<bool> {
        let (one, two) = (format!("{merge}^1"), format!("{merge}^2"));
        let Some(base) = env.git.merge_base(&one, &two)? else {
            return Ok(false);
        };
        let versions = [
            env.git.show_file(&base, path)?,
            env.git.show_file(&one, path)?,
            env.git.show_file(&two, path)?,
        ];
        let kept = ticks::resolve(path, &globs, &versions);
        Ok(kept.is_some() && kept == env.git.show_file(merge, path)?)
    };
    for (merge, paths) in env.git.own_merges(tip, not)? {
        let mut files = Vec::new();
        for p in &paths {
            if !only_ticks(&merge, p)? {
                files.push(p.clone());
            }
        }
        if files.is_empty() && !paths.is_empty() {
            continue;
        }
        let mut o = Outcome::held(
            b,
            format!(
                "its merge commit {} holds changes of its own, which rebasing onto {onto} would drop",
                short(&merge)
            ),
        );
        o.kind = HoldKind::Conflict;
        o.files = files;
        o.next = vec![format!("see them: git show --remerge-diff {merge}")];
        return Ok(Some((merge, o)));
    }
    Ok(None)
}

/// Why a rebase didn't finish.
enum Stop {
    /// These files conflict, in a rebase from the commit after this one.
    Conflict(Vec<String>, Option<Sha>),
    /// Anything else, in git's words.
    Git(String),
}

/// Rebases in `wt`, keeping every tick in a tick-only conflict; `Err` says
/// why it stopped, after aborting.
fn rebase(
    env: &Env,
    wt: &Path,
    onto: &str,
    upstream: Option<&str>,
) -> Result<std::result::Result<Sha, Stop>> {
    let globs = env.loaded.config.land.tick_globs();
    // What the target has stays out too, such as commits of it that were
    // merged into the branch: one that was undone since would come back.
    let known = match upstream {
        Some(up) => Some(env.git.joined(onto, up)?),
        None => None,
    };
    let mut outcome = env.git.rebase(wt, onto, known.as_deref())?;
    loop {
        match outcome {
            RebaseOutcome::Done(sha) => return Ok(Ok(sha)),
            RebaseOutcome::Failed(why) => {
                // Another one, or a `git am`, is someone else's to end.
                if env.git.own_rebase(wt)?.is_some() {
                    env.git.rebase_abort(wt)?;
                }
                return Ok(Err(Stop::Git(why)));
            }
            RebaseOutcome::Conflict(paths) => {
                let mut fixed = Vec::new();
                let mut left = Vec::new();
                for p in &paths {
                    match ticks::resolve(p, &globs, &env.git.conflict_versions(wt, p)?) {
                        Some(text) => {
                            env.files.write_file(wt, p, &text)?;
                            fixed.push(p.clone());
                        }
                        None => left.push(p.clone()),
                    }
                }
                if !left.is_empty() || fixed.is_empty() {
                    env.git.rebase_abort(wt)?;
                    let files = if left.is_empty() { paths } else { left };
                    // By hand too, what isn't its own work stays out.
                    let own = |up| !env.git.is_ancestor(up, onto).unwrap_or(false);
                    let start = known.filter(|_| upstream.is_some_and(own));
                    return Ok(Err(Stop::Conflict(files, start)));
                }
                outcome = env.git.rebase_continue(wt, &fixed)?;
            }
        }
    }
}

/// Runs the checks named on a branch's tip in `wt`; `None` when none run.
fn gate(
    env: &Env,
    item: &Item,
    wt: &Path,
    tip: &str,
    names: &[String],
    changed: &[String],
    out: &mut Output,
) -> Result<Option<GateRun>> {
    let cfg = &env.loaded.config;
    let checks = checks_to_run(Some(names), None, &cfg.verify.checks).map_err(PawError::refused)?;
    if checks.is_empty() {
        return Ok(None);
    }
    let input = GateInput {
        wt,
        branch: &item.branch,
        commit: tip,
        checks: &checks,
        vars: env.check_vars(&item.branch, item.branch_type.as_deref(), &item.target),
        changed,
        reuse_fail: !item.named,
    };
    let run = run_gate(env, &input, out)?;
    let mut rec = BranchRec::load(&*env.store, &item.branch)?;
    rec.gate = Some(GateRec {
        commit: tip.to_string(),
        passed: run.passed(),
        failed: run.failed(),
        secs: run.secs(),
    });
    rec.save(&*env.store)?;
    Ok(Some(run))
}

/// The hold for a failed gate: each failed check's output, the commit it
/// failed on, and what to do.
fn gate_hold(
    item: &Item,
    run: &GateRun,
    wt: Option<&Path>,
    commit: &str,
    rebased: bool,
) -> Outcome {
    let failed = run.failed().join(", ");
    let b = &item.branch;
    let detail = match &run.setup_failed {
        Some(why) => why.clone(),
        None if rebased => format!("the gate failed on the rebased commit ({failed})"),
        None => format!("the gate failed on its tip ({failed})"),
    };
    let ran_on = if rebased {
        "the rebased commit"
    } else {
        "the commit the gate ran on"
    };
    let mut o = Outcome::held(b, detail);
    // A failed setup says nothing about the commit, and neither does a check
    // that ran while files changed: try it again.
    if run.setup_failed.is_none() && run.disturbed.is_empty() {
        o.kind = HoldKind::Gate;
    }
    o.checks = run
        .checks
        .iter()
        .filter(|c| c.outcome != crate::core::verify::Outcome::Pass)
        .map(|c| (c.name.clone(), c.log.clone()))
        .collect();
    let q = arg(b);
    let at = wt.map_or_else(
        || format!("(check it out with: git switch {q})"),
        |w| format!("in {}", w.display()),
    );
    o.next = vec![
        format!(
            "{ran_on}, {}, is kept as refs/paw/held/{b}; inspect it with: git log {commit}",
            short(commit)
        ),
        format!("fix it {at}, commit, then: git paw land {q}"),
        format!(
            "prompt for its agent: \"git paw's gate failed for {b} on checks {failed}; read their output in the files above, fix the code, run the quick checks, and commit\""
        ),
    ];
    o
}

/// The hold for a conflict; `start` is the commit its own work starts after.
fn conflict_hold(
    item: &Item,
    files: Vec<String>,
    wt: Option<&Path>,
    onto: &str,
    start: Option<&str>,
) -> Outcome {
    let b = &item.branch;
    let how = match start {
        Some(start) => format!("git rebase --onto {} {}", arg(onto), short(start)),
        None => format!("git rebase {}", arg(onto)),
    };
    let mut o = Outcome::held(b, format!("rebasing onto {onto} conflicts"));
    o.kind = HoldKind::Conflict;
    o.next = vec![
        format!(
            "resolve by hand in {}: {how}, fix the files, git add them, git rebase --continue{}",
            wt.map_or_else(|| format!("a checkout of {b}"), |w| w.display().to_string()),
            start.map_or("", |_| " (it leaves out the commits that aren't its own)")
        ),
        format!("then: git paw land {}", arg(b)),
        format!(
            "prompt for its agent: \"rebase {b} onto {onto} with `{how}` and resolve the conflicts in {}, keeping both sides' intent; run the quick checks and commit\"",
            names(&files)
        ),
    ];
    o.files = files;
    o
}
