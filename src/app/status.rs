//! `git paw status` and bare `git paw`: held items first, then each
//! branch's state and the command for its next step.

use std::collections::BTreeMap;
use std::time::Duration;

use serde::Serialize;

use crate::app::Env;
use crate::app::checks::{kept, word};
use crate::app::land::host::{next_action, request_of};
use crate::app::land::plan::{
    Item, Look, Names, forecast, lasting, moved_off, no_target, on_record, others, own_target,
    sent_parent, target_ref, under,
};
use crate::app::land::{bound, files_line, has_landed, kept_for, target_of};
use crate::app::leftovers::{self, Kind};
use crate::app::records::{BranchRec, GivenUp, HoldKind, Worktrees, depth, logins};
use crate::app::worktree::in_use;
use crate::args::StatusArgs;
use crate::config::Mode;
use crate::core::land::HostAction;
use crate::core::requests::{Pick, Request, State};
use crate::core::verify::Outcome;
use crate::error::{Exit, PawError, Result};
use crate::output::Output;
use crate::ports::{Sha, WorktreeEntry};
use crate::util::{arg, format_duration, names};

/// One branch on the board.
#[derive(Debug, Clone, Serialize)]
pub struct Row {
    /// The branch.
    pub branch: String,
    /// Its type.
    pub branch_type: Option<String>,
    /// Where it lands.
    pub target: String,
    /// Its worktree, if any.
    pub worktree: Option<String>,
    /// Who made the worktree: `git-paw`, `adopted` or `other`.
    pub made_by: Option<String>,
    /// Commits ahead of its target.
    pub ahead: usize,
    /// Commits behind its target.
    pub behind: usize,
    /// Files that conflict with its target.
    pub target_conflicts: Vec<String>,
    /// Other branches it collides with.
    pub collides_with: Vec<String>,
    /// The last gate: commit, passed, failed checks.
    pub gate: Option<crate::app::records::GateRec>,
    /// Whether the last gate ran on the current tip.
    pub gate_current: bool,
    /// Each check's kept result on the commit the last gate ran on.
    pub checks: Vec<Kept>,
    /// The hold, while the tip hasn't moved.
    pub hold: Option<crate::app::records::HoldRec>,
    /// The commit a failed gate ran on, kept as `refs/paw/held/<branch>`.
    pub held_commit: Option<String>,
    /// That ref names another commit now: something else wrote it.
    pub held_ref_moved: bool,
    /// For a held branch, the ones built on it, which wait for it.
    pub waiting: Vec<String>,
    /// Why its worktree looks in use.
    pub in_use: Option<String>,
    /// Landed.
    pub landed: bool,
    /// Landed and cleaned: only the branch is left.
    #[serde(skip)]
    pub cleaned: bool,
    /// Others land on it.
    #[serde(skip)]
    pub lasts: bool,
    /// Its own target, when it landed only elsewhere and `clean` keeps it.
    #[serde(skip)]
    pub home: Option<String>,
    /// The request, in host mode.
    pub request: Option<Request>,
    /// Why the request couldn't be read, or told apart from others.
    pub request_error: Option<String>,
    /// Its target doesn't exist: how to make it.
    pub no_target: Option<String>,
    /// Its request merged since the last `land`, which records that.
    pub to_record: bool,
    /// An earlier request of it merged, and it still has to land.
    #[serde(skip)]
    pub sent: bool,
    /// `target` is on record, not only what its type says.
    #[serde(skip)]
    pub placed: bool,
    /// A bare `land` leaves it out: others land on it, or it may be someone
    /// else's.
    #[serde(skip)]
    pub by_name: bool,
    /// The next command.
    pub next: String,
}

/// A check's kept result.
#[derive(Debug, Clone, Serialize)]
pub struct Kept {
    /// The check.
    pub name: String,
    /// How it ended.
    pub outcome: Outcome,
    /// Seconds it took.
    pub secs: u64,
    /// Its saved output.
    pub log: String,
}

#[derive(Serialize)]
struct Doc<'a> {
    mode: &'static str,
    base: Option<String>,
    rows: &'a [Row],
    merged_since_last_land: Vec<String>,
}

/// Runs `status`.
pub fn run(env: &Env, args: &StatusArgs, out: &mut Output) -> Result<Exit> {
    env.print_notes(out);
    env.loaded.require()?;
    let rows = board(env, args.branch.as_deref())?;
    if args.branch.is_some() && rows.is_empty() {
        return Err(PawError::refused(format!(
            "no branch `{}`",
            args.branch.as_deref().unwrap_or_default()
        )));
    }
    print(env, &rows, args.branch.is_some(), out);
    out.doc(&Doc {
        mode: mode(env),
        base: env.loaded.base.as_ref().map(|b| b.name.clone()),
        merged_since_last_land: merged_since(&rows),
        rows: &rows,
    });
    Ok(Exit::Done)
}

fn mode(env: &Env) -> &'static str {
    match env.loaded.config.land.mode {
        Mode::Host => "host",
        Mode::Local => "local",
    }
}

fn merged_since(rows: &[Row]) -> Vec<String> {
    rows.iter()
        .filter(|r| r.to_record)
        .map(|r| r.branch.clone())
        .collect()
}

/// The branches the board shows: recorded ones, ones matching a type, and
/// with `only` just that one.
fn shown(env: &Env, only: Option<&str>) -> Result<Vec<String>> {
    let all = env.git.branches()?;
    let exists = |b: &str| all.iter().any(|x| x.name == b);
    if let Some(b) = only {
        return Ok(if exists(b) {
            vec![b.to_string()]
        } else {
            Vec::new()
        });
    }
    let cfg = &env.loaded.config;
    let mut names: Vec<String> = Worktrees::load(&*env.store)?
        .list
        .into_iter()
        .filter(|w| w.purpose != "scratch")
        .map(|w| w.branch)
        .collect();
    names.extend(BranchRec::all(&*env.store)?.into_iter().map(|r| r.branch));
    names.extend(
        all.iter()
            .filter(|b| !matches!(cfg.type_of(&b.name), crate::config::TypeMatch::None))
            .map(|b| b.name.clone()),
    );
    names.sort();
    names.dedup();
    names.retain(|b| exists(b));
    Ok(names)
}

/// The board's rows, held ones first.
pub fn board(env: &Env, only: Option<&str>) -> Result<Vec<Row>> {
    let host = env.loaded.config.land.mode == Mode::Host;
    let names = shown(env, only)?;
    let mut offline = None;
    let followed = BranchRec::all(&*env.store)?;
    if host && !names.is_empty() {
        let mut refs = names.clone();
        let shown = followed.iter().filter(|r| names.contains(&r.branch));
        refs.extend(shown.filter_map(|r| r.target.clone()));
        refs.extend(env.loaded.base_name());
        refs.sort();
        refs.dedup();
        let remote = &env.loaded.config.land.remote;
        offline = env.git.fetch(remote, &refs).err().map(|e| e.to_string());
    }
    let wts = env.git.worktrees()?;
    let recs = Worktrees::load(&*env.store)?;
    let (all, me) = (env.git.branches()?, logins(env)?);
    let (mut rows, mut looks) = (Vec::new(), Vec::new());
    // What happens to a branch depends on the ones it is stacked on.
    let mut known = BTreeMap::new();
    let mut parents_first = names;
    // One may be deleted while the fetch runs.
    parents_first.retain(|b| env.tip_of(b).is_ok_and(|t| t.is_some()));
    parents_first.sort_by_cached_key(|b| depth(&followed, b));
    let on = all_under(env, &parents_first)?;
    let given_up = GivenUp::load(&*env.store)?.tips;
    for b in parents_first {
        let rec = BranchRec::load(&*env.store, &b)?;
        let tip = env.tip_of(&b)?.unwrap_or_default();
        let (target, parent) = goes_to(env, &rec, &tip, on.get(&b))?;
        let picked = match &offline {
            _ if !host => Ok(Pick::None),
            Some(why) => Err(why.clone()),
            None => request_of(env, &b, &target, &rec, &tip)?,
        };
        let request = match &picked {
            Ok(Pick::One(r, _)) => Some(r.clone()),
            _ => None,
        };
        let no_target = match env.git.tip(&target_ref(env, &target))? {
            None if parent.is_none() => Some(no_target(env, &target, &env.loaded.base_name()?)?),
            _ => None,
        };
        let opened = rec.request.as_ref().is_some_and(|q| q.opened);
        let placed = rec.target.is_some() || opened;
        let sent = !(rec.landed || rec.merged_requests.is_empty());
        let info = all.iter().find(|x| x.name == b);
        let theirs = info.and_then(|i| others(env, i, Some(&rec), &me, &recs.list));
        let mut row = row(env, rec, &tip, target.clone(), request, &wts, &recs)?;
        row.request_error = picked.as_ref().map_or_else(|e| Some(e.clone()), unclear);
        row.no_target = no_target;
        let action = match picked {
            Ok(p) if host && row.request_error.is_none() => {
                let item = Item {
                    branch: b.clone(),
                    tip: tip.clone(),
                    target: target.clone(),
                    parent: parent.clone(),
                    ..Item::default()
                };
                match next_action(env, &item, p, &mut known)? {
                    Ok(a) => {
                        row.to_record &= matches!(a, HostAction::Landed { .. });
                        Some(a)
                    }
                    // For example, a merge that can't be matched to a commit.
                    Err(why) => {
                        (row.request_error, row.to_record) = (Some(why), false);
                        None
                    }
                }
            }
            _ => None,
        };
        (row.sent, row.placed) = (sent, placed);
        row.by_name |= theirs.is_some();
        row.next = next_step(&row, action.as_ref());
        if row.next.starts_with("nothing; delete it") {
            row.next += &super::deleted::left_out(env, &b)?;
        }
        let made = recs.list.iter().any(|w| w.branch == b);
        let dropped = !made && !followed.iter().any(|r| r.branch == b);
        if dropped && given_up.get(&b) == Some(&tip) && row.next.starts_with("git paw land ") {
            row.next = format!("you gave it up; to land it after all: {}", row.next);
        }
        rows.push(row);
        looks.push(Look {
            branch: b,
            tip,
            target,
            parent,
        });
    }
    note_others(env, &mut rows, looks, &on)?;
    rows.sort_by(|a, b| {
        let key = |r: &Row| (r.hold.is_none(), r.landed);
        key(a).cmp(&key(b)).then_with(|| a.branch.cmp(&b.branch))
    });
    Ok(rows)
}

/// Where `land` would take a branch, and the parent it is stacked on.
fn goes_to(
    env: &Env,
    rec: &BranchRec,
    tip: &Sha,
    under: Option<&Vec<String>>,
) -> Result<(String, Option<String>)> {
    if env.loaded.config.land.mode == Mode::Host
        && rec.parent.is_some()
        && let Some(under) = under
        && let Some(p) = sent_parent(env, &rec.branch, under, &BTreeMap::new())?
    {
        return Ok((p.clone(), Some(p)));
    }
    let gone = |t: &str| Ok::<_, PawError>(env.git.tip(&target_ref(env, t))?.is_none());
    let left = env.loaded.config.land.mode == Mode::Host && rec.parent.is_none() && !rec.landed;
    let target = match &rec.into {
        Some(t) if env.git.tip(&target_ref(env, t))?.is_some() => t.clone(),
        // What it got since goes where `land` takes it, not where it landed.
        _ if rec.landed && !rec.landed_at(tip) && rec.parent.is_none()
            || moved_off(env, rec)?
            || left && gone(&target_of(env, rec)?)? =>
        {
            let kind = env.kind_of(&rec.branch)?.unwrap_or(None);
            own_target(env, rec, kind.as_deref(), &env.loaded.base_name()?)
        }
        _ => target_of(env, rec)?,
    };
    Ok((target, on_record(env, rec)?))
}

/// Why a branch's request can't be told, when it can't.
fn unclear(picked: &Pick) -> Option<String> {
    match picked {
        Pick::One(..) | Pick::None => None,
        Pick::Gone(id) => Some(format!(
            "request {id}, which git-paw recorded, is gone from the host"
        )),
        Pick::Several(l) => Some(format!("{} open requests could be its own", l.len())),
    }
}

/// What one branch's records, worktree and request say of it.
fn row(
    env: &Env,
    rec: BranchRec,
    tip: &str,
    target: String,
    request: Option<Request>,
    wts: &[WorktreeEntry],
    recs: &Worktrees,
) -> Result<Row> {
    let b = rec.branch.clone();
    // None while the target isn't there.
    let counts = env.git.ahead_behind(tip, &target_ref(env, &target)).ok();
    let (ahead, behind) = counts.unwrap_or((0, 0));
    let wt = wts.iter().find(|w| w.branch.as_ref() == Some(&b));
    let path = wt.map(|w| w.path.display().to_string());
    let made = recs.list.iter().find(|r| Some(&r.path) == path.as_ref());
    let made_by = wt.map(|w| match made {
        Some(r) if r.made_worktree => "git-paw",
        Some(_) => "adopted",
        None if w.main => "main checkout",
        None => "other",
    });
    let busy = match wt.filter(|w| !w.main && !w.prunable) {
        Some(w) => in_use(env, &w.path, &b)?.why,
        None => None,
    };
    let start = made.and_then(|r| r.start.as_deref());
    let landed =
        !bound(env, &rec, tip) && has_landed(env, &rec, tip, start, &target, request.as_ref())?;
    // Merged on the host, but for `land` to record and act on.
    let to_record =
        !rec.landed_at(tip) && request.as_ref().is_some_and(|q| q.state == State::Merged);
    let by_name = lasting(env, &b)?;
    let home = if landed && !rec.cleaned {
        kept_for(env, &rec, tip)?
    } else {
        None
    };
    // One whose target has all of it by now has nothing left to hold.
    let mut hold = rec
        .hold
        .filter(|h| h.tip == tip && (ahead > 0 || counts.is_none()));
    // The steps to solve a conflict may name a branch that is gone by now.
    let onto = target_ref(env, &target);
    let name = onto.trim_start_matches("refs/remotes/");
    let named = format!(" onto {} ", name.trim_start_matches("refs/heads/"));
    if let Some(h) = hold.as_mut().filter(|h| h.kind == HoldKind::Conflict)
        && h.next.iter().any(|step| step.contains(&named))
        && env.git.tip(&onto)?.is_none()
    {
        h.next = vec![format!(
            "{target} is gone since: `git paw land {}` tells what to do now",
            arg(&b)
        )];
    }
    let gated = hold.as_ref().is_some_and(|h| h.kind == HoldKind::Gate);
    let gate = rec.gate;
    let held_commit = gate.as_ref().filter(|_| gated).map(|g| g.commit.clone());
    let held_ref_moved = match &held_commit {
        Some(c) => env.git.tip(&format!("refs/paw/held/{b}"))?.as_ref() != Some(c),
        None => false,
    };
    let checks = match &gate {
        Some(g) => kept(env, &g.commit)?.checks,
        None => BTreeMap::new(),
    };
    Ok(Row {
        branch_type: env.kind_of(&b)?.unwrap_or(None),
        branch: b.clone(),
        target,
        worktree: path,
        made_by: made_by.map(str::to_string),
        ahead,
        behind,
        target_conflicts: Vec::new(),
        collides_with: Vec::new(),
        gate_current: gate.as_ref().is_some_and(|g| g.commit == tip),
        gate,
        checks: checks
            .into_iter()
            .map(|(name, c)| Kept {
                name,
                outcome: c.outcome,
                secs: c.secs,
                log: c.log,
            })
            .collect(),
        hold,
        held_commit,
        held_ref_moved,
        waiting: Vec::new(),
        in_use: busy,
        landed: landed && !to_record,
        cleaned: rec.cleaned && rec.pushed.is_empty(),
        lasts: by_name,
        home,
        request,
        request_error: None,
        no_target: None,
        sent: false,
        placed: false,
        by_name,
        to_record,
        next: String::new(),
    })
}

/// Under each branch still to land, the ones it is built on.
fn all_under(env: &Env, names: &[String]) -> Result<Names> {
    let (mut tips, mut within) = (BTreeMap::new(), Names::new());
    if env.loaded.base.is_none() {
        return Ok(within);
    }
    for b in names {
        let tip = env.tip_of(b)?.unwrap_or_default();
        if BranchRec::load(&*env.store, b)?.landed_at(&tip) {
            continue;
        }
        within.insert(b.clone(), env.git.branches_within(&tip)?);
        tips.insert(b.clone(), tip);
    }
    under(env, &tips, &within)
}

/// Adds what each branch still to land collides with, and under each held
/// one those built on it, which wait for it.
fn note_others(env: &Env, rows: &mut [Row], mut looks: Vec<Look>, on: &Names) -> Result<()> {
    looks.retain(|l| {
        rows.iter()
            .any(|r| r.branch == l.branch && !r.landed && r.ahead > 0)
    });
    let mut within = BTreeMap::new();
    for l in &looks {
        within.insert(l.branch.clone(), env.git.branches_within(&l.tip)?);
    }
    let (standing, _) = forecast(env, &looks, &within)?;
    let mut held = Vec::new();
    for rec in BranchRec::all(&*env.store)? {
        let tip = env.tip_of(&rec.branch)?;
        if rec.hold.is_some_and(|h| Some(h.tip) == tip) {
            held.push(rec.branch);
        }
    }
    for r in rows {
        if let Some(s) = standing.get(&r.branch) {
            r.target_conflicts.clone_from(&s.target_conflicts);
            r.collides_with.clone_from(&s.collides_with);
        }
        if r.hold.is_some() {
            let on_it = looks.iter().map(|l| &l.branch);
            let on_it = on_it.filter(|b| on.get(*b).is_some_and(|u| u.contains(&r.branch)));
            r.waiting = on_it.cloned().collect();
        } else if let Some(p) = on
            .get(&r.branch)
            .and_then(|u| u.iter().find(|p| held.contains(p)))
            && !r.to_record
        {
            r.next = format!("waits for {p}, which is held");
        } else if let Some([p, ..]) = on.get(&r.branch).map(Vec::as_slice)
            && looks
                .iter()
                .any(|l| l.branch == r.branch && l.parent.is_none())
            && !r.placed
            && ["git paw land ", "you gave it up"]
                .iter()
                .any(|s| r.next.starts_with(s))
        {
            r.next = format!("{}; it is built on {p}, which hasn\'t landed", r.next);
        }
    }
    Ok(())
}

/// The command for a branch's next step; in host mode `action` is what `land`
/// would do with it.
fn next_step(r: &Row, action: Option<&HostAction>) -> String {
    let b = arg(&r.branch);
    let settled = r.landed && !r.lasts;
    if r.hold.is_none() && !settled && matches!(action, Some(HostAction::FastForward { .. })) {
        return format!("git paw land {b} (takes the commits on its remote copy first)");
    }
    if r.landed && r.cleaned && r.worktree.is_none() {
        return if r.lasts {
            "nothing".into()
        } else {
            format!("nothing; delete it when you like: git branch -D {b}")
        };
    }
    if r.landed && r.cleaned && matches!(r.made_by.as_deref(), Some("other" | "main checkout")) {
        return "nothing".into();
    }
    if let Some(home) = &r.home {
        let (on, into) = (&r.target, arg(home));
        return format!(
            "git paw land {b} --into {into} (it landed on {on}, and git-paw doesn't see it on {home} yet)"
        );
    }
    if r.landed {
        return format!("git paw clean {b}");
    }
    if let Some(h) = &r.hold {
        // Only a failed gate or a conflict always needs a commit.
        let how = match h.kind {
            HoldKind::Other => "settle what the hold names",
            _ => "fix what the hold names, commit",
        };
        return format!("{how}, then: git paw land {b}");
    }
    if r.request_error.is_some() {
        return format!("once that is settled: git paw land {b}");
    }
    if let Some(how) = &r.no_target {
        return how.clone();
    }
    match &r.request {
        Some(q) if q.state == State::Merged && r.to_record => {
            let which = if r.by_name {
                format!(" {b}")
            } else {
                String::new()
            };
            return format!("git paw land{which} (records the merge and restacks what needs it)");
        }
        Some(q) if q.state == State::Closed => {
            return format!("reopen it on the host, or: git paw clean {b}");
        }
        _ => {}
    }
    match action {
        _ if r.ahead == 0 && r.request.is_none() && !r.sent => {
            return "nothing to land yet".into();
        }
        Some(HostAction::Push {
            rebase,
            open,
            rewrites_theirs,
            ..
        }) => {
            let does = match (rebase, open) {
                (_, true) => "pushes and opens its request",
                (true, _) => "rebases it and pushes",
                _ => "pushes its new commits",
            };
            let over = ["", " --rewrite-remote"][usize::from(*rewrites_theirs)];
            return format!("git paw land {b}{over} ({does})");
        }
        Some(HostAction::Hold { reason }) => return reason.replace("<branch>", &b),
        Some(HostAction::Diverged { commits }) => {
            return format!(
                "pull the {commits} commit(s) only its remote copy has, then: git paw land {b}"
            );
        }
        _ => {}
    }
    match &r.request {
        Some(q) if r.placed && q.target.as_ref().is_some_and(|t| *t != r.target) => {
            format!("git paw land {b} (moves its request to {})", arg(&r.target))
        }
        Some(q) if q.checks.as_deref() == Some("failing") => format!(
            "fix the failing checks ({}), commit, then: git paw land {b}",
            q.failing.join(", ")
        ),
        Some(q) if q.review.as_deref() == Some("changes") => {
            format!("address the review, commit, then: git paw land {b}")
        }
        Some(_) => "waiting for review and merge on the host".into(),
        None => format!("git paw land {b}"),
    }
}

/// A request's state, checks, review and link.
fn request_text(q: &Request) -> String {
    let mut bits = vec![format!("request {:?}", q.state).to_lowercase()];
    bits.extend(q.checks.as_ref().map(|c| format!("checks {c}")));
    match q.review.as_deref() {
        Some("approved") => bits.push("approved".into()),
        Some("changes") => bits.push("changes requested".into()),
        _ => {}
    }
    if q.conflicting == Some(true) {
        bits.push("conflicting".into());
    }
    bits.extend(q.url.clone());
    bits.join(", ")
}

fn print(env: &Env, rows: &[Row], detail: bool, out: &mut Output) {
    if rows.is_empty() {
        out.line("no branches to show: `git paw provision <branch>` sets one up, and `git paw land --dry-run` lists what could land");
        return;
    }
    let base = env.loaded.base.as_ref();
    let base = base.map_or_else(String::new, |b| format!(", base {}", b.name));
    out.line(&format!("{} mode{base}", mode(env)));
    let merged = merged_since(rows);
    for r in rows {
        let mut bits = vec![
            format!("-> {}", r.target),
            format!("{} ahead, {} behind", r.ahead, r.behind),
        ];
        if let Some(g) = &r.gate {
            let what = if g.passed {
                "gate passed".to_string()
            } else {
                format!("gate failed ({})", g.failed.join(", "))
            };
            bits.push(if r.gate_current {
                what
            } else {
                format!("{what}, not on its current tip")
            });
        }
        bits.extend(r.in_use.as_ref().map(|why| format!("active: {why}")));
        bits.extend(r.landed.then(|| "landed".to_string()));
        bits.extend(r.request.as_ref().map(request_text));
        let unclear = r.request_error.as_ref();
        bits.extend(unclear.map(|why| format!("its request is unclear: {why}")));
        let flag = if r.hold.is_some() { "HELD " } else { "" };
        out.line(&format!("{flag}{}: {}", r.branch, bits.join("; ")));
        if let Some(h) = &r.hold {
            out.line(&format!("  held: {}", h.reason));
            if !h.files.is_empty() {
                out.line(&files_line(h.kind, &h.files));
            }
            for (c, log) in &h.checks {
                out.line(&format!("  {c} failed; output: {log}"));
            }
            if let Some(c) = r.held_commit.as_ref().filter(|_| r.held_ref_moved) {
                out.line(&format!(
                    "  refs/paw/held/{} was changed since, and not by git-paw; the commit that failed is {c}",
                    r.branch
                ));
            }
            for n in h.next.iter().filter(|_| detail) {
                out.line(&format!("  {n}"));
            }
            if !r.waiting.is_empty() {
                out.line(&format!("  waiting on it: {}", r.waiting.join(", ")));
            }
        }
        if !r.target_conflicts.is_empty() {
            out.line(&format!(
                "  conflicts with {} in {}",
                r.target,
                names(&r.target_conflicts)
            ));
        }
        if !r.collides_with.is_empty() {
            out.line(&format!("  collides with {}", r.collides_with.join(", ")));
        }
        for c in r.checks.iter().filter(|_| detail) {
            let took = format_duration(Duration::from_secs(c.secs));
            out.line(&format!(
                "  check {}: {} in {took}; output: {}",
                c.name,
                word(c.outcome),
                c.log
            ));
        }
        if (detail || r.worktree.is_some())
            && let (Some(w), Some(by)) = (&r.worktree, &r.made_by)
        {
            out.line(&format!("  worktree: {w} ({by})"));
        }
        out.line(&format!("  next: {}", r.next));
    }
    if !merged.is_empty() {
        out.line(&format!(
            "merged since the last land: {} — their next step records that",
            merged.join(", ")
        ));
    }
}

/// `git paw` with no command.
pub fn bare(env: Result<&Env>, out: &mut Output) -> Result<Exit> {
    let env = match env {
        Ok(e) => e,
        Err(e) => {
            out.line("git-paw lands the branches agents built: forecast, order, rebase, re-test once, then fast-forward or push.");
            return Err(e);
        }
    };
    let mut left = leftovers::find(env).unwrap_or_default();
    // The rules `setup-cli` wrote are the person's to keep.
    left.retain(|l| l.kind != Kind::SetupRule);
    if env.loaded.old_version || !left.is_empty() {
        out.line("This repository has what git-paw v0.23.0 left behind.");
        if env.loaded.old_version {
            out.line("To move to v0.24.0:");
            out.line("  1. git paw doctor        (lists it)");
            out.line("  2. git paw doctor --fix  (clears what is this clone's own; keeps your worktrees and branches)");
            out.line("  3. git paw init          (writes a version 3 config; keeps the old one as config.v2.toml)");
            out.line("  4. commit the config, then git paw doctor --fix once more (clears its lines in AGENTS.md and .gitignore)");
            out.line("Why it changed: https://github.com/bearicorn/git-paw#why-git-paw-changed");
        } else {
            out.line("`git paw doctor` lists it and `git paw doctor --fix` clears it.");
        }
        for l in left.iter().filter(|l| l.kind == Kind::TmuxSession) {
            out.line(&format!("v0.23.0 recorded tmux session `{}`, which may still be running: tmux kill-session -t {}", l.what, l.what));
        }
        if env.loaded.old_version {
            return Ok(Exit::Done);
        }
    }
    let no_config = env.loaded.sources.iter().all(|s| !s.exists);
    if no_config {
        out.line("git-paw lands the branches agents built. To start:");
        out.line("  git paw land --dry-run   what would land, in which order, and what collides (needs no config)");
        out.line("  git paw init             write the config: branch types, checks, the gate");
        out.line("Agent sessions: point them at `git paw help agents`.");
        return Ok(Exit::Done);
    }
    env.print_notes(out);
    env.loaded.require()?;
    let rows = board(env, None)?;
    print(env, &rows, false, out);
    let held = rows.iter().filter(|r| r.hold.is_some()).count();
    let ready = rows
        .iter()
        .filter(|r| !r.landed && r.hold.is_none())
        .count();
    let next = match (held, ready) {
        (h, _) if h > 0 => "next: fix the held branches above, then `git paw land`".to_string(),
        (_, r) if r > 0 => "next: `git paw land --dry-run`, then `git paw land`".to_string(),
        _ => "next: nothing to land; `git paw clean` removes the worktrees of landed branches"
            .to_string(),
    };
    out.line(&next);
    out.line("Agent sessions: point them at `git paw help agents`.");
    Ok(Exit::Done)
}

#[cfg(test)]
mod tests {
    use super::{bare, run};
    use crate::args::{ProvisionArgs, StatusArgs};
    use crate::testing::{Fakes, GATED, Repo, exits, json, text};

    #[test]
    fn a_new_worktree_with_nothing_of_its_own_is_not_landed() {
        let r = Repo::new();
        r.config(GATED);
        let f = Fakes::default();
        let (mut out, _cap) = text();
        let new = ProvisionArgs {
            name: Some("search".into()),
            kind: Some("feature".into()),
            ..ProvisionArgs::default()
        };
        crate::app::provision::run(&r.env(&f), &new, &mut out).unwrap();
        let (mut out, cap) = json();
        let args = StatusArgs {
            json: true,
            ..StatusArgs::default()
        };
        run(&r.env(&f), &args, &mut out).unwrap();
        let doc = cap.json();
        let row = doc["rows"]
            .as_array()
            .unwrap()
            .iter()
            .find(|b| b["branch"] == "feat/search")
            .unwrap_or_else(|| panic!("no row: {doc}"));
        assert_eq!(row["landed"], false, "{row}");
    }

    #[test]
    fn a_broken_version_3_config_is_named_not_taken_for_v023() {
        let r = Repo::new();
        r.config("version = 3\n[verify\n");
        let f = Fakes::default();
        let (mut out, cap) = text();
        let err = bare(Ok(&r.env(&f)), &mut out).unwrap_err();
        assert!(!cap.stdout().contains("v0.23.0"), "{}", cap.stdout());
        assert!(err.to_string().contains("config.toml"), "{err}");
    }

    #[test]
    fn a_version_2_config_gets_the_steps_to_move() {
        let r = Repo::new();
        r.config("version = 2\n");
        let f = Fakes::default();
        let (mut out, cap) = text();
        bare(Ok(&r.env(&f)), &mut out).unwrap();
        assert!(
            cap.stdout().contains("git paw doctor --fix"),
            "{}",
            cap.stdout()
        );
    }

    fn rows(r: &Repo, f: &Fakes) -> serde_json::Value {
        let (mut out, cap) = json();
        run(&r.env(f), &StatusArgs::default(), &mut out).unwrap();
        cap.json()["rows"].clone()
    }

    #[test]
    fn a_held_branch_lists_the_ones_waiting_on_it_and_a_landed_one_with_new_work_is_not_landed() {
        let r = Repo::new();
        r.config(GATED);
        r.branch("feat/a", "a.txt", "a\n");
        r.branch("feat/held", "h.txt", "h\n");
        r.git(&["branch", "feat/on-top", "feat/held"]);
        let wt = r.tmp.path().join("on-top");
        r.git(&["worktree", "add", "-q", wt.to_str().unwrap(), "feat/on-top"]);
        r.git_in(&wt, &["commit", "-q", "--allow-empty", "-m", "more"]);
        let f = Fakes::default();
        let land = |branch: &str| {
            let (mut out, _cap) = text();
            let args = crate::args::LandArgs {
                branches: vec![branch.into()],
                ..crate::args::LandArgs::default()
            };
            crate::app::land::run(&r.env(&f), &args, &mut out).unwrap()
        };
        land("feat/a");
        f.procs.on(&["run-tests"], |_, _| exits(1, ""));
        land("feat/held");
        r.git(&["checkout", "-q", "feat/a"]);
        r.write("more.txt", "more\n");
        r.commit_all("more");
        r.git(&["checkout", "-q", "main"]);
        let rows = rows(&r, &f);
        assert_eq!(rows[0]["branch"], "feat/held", "held ones first");
        assert_eq!(rows[0]["waiting"][0], "feat/on-top");
        let a = rows
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["branch"] == "feat/a")
            .unwrap();
        assert_eq!(a["landed"], false, "{a}");
        assert_eq!(a["next"], "git paw land feat/a");
    }

    #[test]
    fn a_worktree_whose_folder_is_gone_does_not_stop_the_board() {
        let r = Repo::new();
        r.config(GATED);
        r.branch("feat/a", "a.txt", "a\n");
        let wt = r.tmp.path().join("gone");
        r.git(&["worktree", "add", "-q", wt.to_str().unwrap(), "feat/a"]);
        std::fs::remove_dir_all(&wt).unwrap();
        assert_eq!(rows(&r, &Fakes::default())[0]["branch"], "feat/a");
    }

    fn land(r: &Repo, f: &Fakes, branch: &str) {
        let (mut out, _cap) = text();
        let args = crate::args::LandArgs {
            branches: vec![branch.into()],
            ..crate::args::LandArgs::default()
        };
        crate::app::land::run(&r.env(f), &args, &mut out).unwrap();
    }

    fn one(r: &Repo, f: &Fakes, branch: &str) -> String {
        let (mut out, cap) = text();
        let args = StatusArgs {
            branch: Some(branch.into()),
            ..StatusArgs::default()
        };
        run(&r.env(f), &args, &mut out).unwrap();
        cap.stdout()
    }

    #[test]
    fn one_held_branch_shows_each_check_and_every_way_on() {
        let r = Repo::new();
        r.config(GATED);
        r.branch("feat/a", "a.txt", "a\n");
        r.branch("feat/b", "a.txt", "b\n");
        r.branch("feat/held", "h.txt", "h\n");
        let f = Fakes::default();
        f.procs.on(&["run-tests"], |_, _| exits(1, ""));
        land(&r, &f, "feat/held");
        let said = one(&r, &f, "feat/held");
        assert!(said.contains("check test: failed in"), "{said}");
        assert!(said.contains("refs/paw/held/feat/held"), "{said}");
        assert!(!said.contains("was changed since"), "{said}");
        // Something else wrote the ref that keeps the commit.
        r.git(&["update-ref", "refs/paw/held/feat/held", "main"]);
        let said = one(&r, &f, "feat/held");
        assert!(said.contains("was changed since"), "{said}");
        let board = rows(&r, &f);
        let a = board
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["branch"] == "feat/a");
        assert_eq!(a.unwrap()["collides_with"][0], "feat/b", "{board}");
    }

    #[test]
    fn a_request_shows_its_state_and_what_to_do_next() {
        let f = Fakes::default();
        let r = Repo::new();
        let remote = r.tmp.path().join("remote.git");
        let remote = remote.to_str().unwrap();
        r.git(&["init", "-q", "--bare", remote]);
        r.git(&["remote", "add", "origin", remote]);
        r.config(&format!(
            "{GATED}[land]\nmode = \"host\"\nrequest = [\"host\"]\nstate = [\"state\"]\n"
        ));
        r.git(&["push", "-q", "origin", "main"]);
        r.branch("feat/a", "a.txt", "a\n");
        r.git(&["push", "-q", "origin", "feat/a"]);
        let answer = std::rc::Rc::new(std::cell::RefCell::new((0, String::new())));
        let a = std::rc::Rc::clone(&answer);
        f.procs
            .on(&["state"], move |_, _| exits(a.borrow().0, &a.borrow().1));
        let request = |more: &str| {
            let head = r.tip("feat/a");
            let text = format!("[{{\"state\":\"open\",\"id\":1,\"head\":\"{head}\"{more}}}]");
            *answer.borrow_mut() = (0, text);
            one(&r, &f, "feat/a")
        };
        let said = request(",\"review\":\"approved\",\"conflicting\":true");
        assert!(said.contains("approved, conflicting"), "{said}");
        assert!(said.contains("next: git paw land feat/a"), "{said}");
        let said = request(",\"checks\":\"failing\",\"failing\":[\"lint\"]");
        assert!(said.contains("fix the failing checks (lint)"), "{said}");
        let said = request("");
        assert!(said.contains("waiting for review"), "{said}");
        // What the request doesn't have yet comes first.
        r.git(&["checkout", "-q", "feat/a"]);
        r.write("a.txt", "fixed\n");
        r.commit_all("fix");
        r.git(&["checkout", "-q", "main"]);
        let said = one(&r, &f, "feat/a");
        assert!(said.contains("(pushes its new commits)"), "{said}");
        *answer.borrow_mut() = (1, String::new());
        let said = one(&r, &f, "feat/a");
        assert!(said.contains("its request is unclear"), "{said}");
        let row = &rows(&r, &f)[0];
        assert!(row["request_error"].is_string(), "{row}");
        assert_eq!(row["landed"], false);
    }

    #[test]
    fn the_rows_keep_their_documented_keys() {
        let r = Repo::new();
        r.config(GATED);
        r.branch("feat/a", "a.txt", "a\n");
        let board = rows(&r, &Fakes::default());
        let mut keys: Vec<&str> = board[0]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "ahead",
                "behind",
                "branch",
                "branch_type",
                "checks",
                "collides_with",
                "gate",
                "gate_current",
                "held_commit",
                "held_ref_moved",
                "hold",
                "in_use",
                "landed",
                "made_by",
                "next",
                "no_target",
                "request",
                "request_error",
                "target",
                "target_conflicts",
                "to_record",
                "waiting",
                "worktree",
            ]
        );
    }

    #[test]
    fn a_branch_whose_target_is_missing_says_how_to_make_it() {
        let r = Repo::new();
        r.config(&format!(
            "{GATED}[branches.fix]\nname = \"fix/{{name}}\"\nland = \"release\"\n"
        ));
        r.branch("fix/b", "b.txt", "b\n");
        let f = Fakes::default();
        let row = &rows(&r, &f)[0];
        assert_eq!(row["landed"], false, "{row}");
        let next = row["next"].as_str().unwrap();
        assert!(next.contains("git branch release main"), "{row}");
    }

    #[test]
    fn what_needs_the_person_comes_first_and_what_landed_last() {
        let r = Repo::new();
        r.config(GATED);
        for b in ["a", "b", "c"] {
            r.branch(&format!("feat/{b}"), &format!("{b}.txt"), "x\n");
        }
        let f = Fakes::default();
        land(&r, &f, "feat/a");
        f.procs.on(&["run-tests"], |_, _| exits(1, ""));
        land(&r, &f, "feat/c");
        let board = rows(&r, &f);
        let order: Vec<_> = (0..3).map(|i| board[i]["branch"].clone()).collect();
        assert_eq!(order, ["feat/c", "feat/b", "feat/a"], "{board}");
    }
}
