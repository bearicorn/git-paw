//! Which branches `land` takes, where each lands, and the plan: stacks,
//! collisions and the order.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use super::host::{HostStep, plan_step};
use super::local::landed_under;
use super::{tip_before, type_target};
use crate::app::Env;
use crate::app::records::{
    BranchRec, GivenUp, HoldKind, Landed, LandedRec, WorktreeRec, Worktrees, logins,
};
use crate::args::LandArgs;
use crate::config::{HostChecks, Mode, REPO_FILE};
use crate::core::forecast::{Pair, Standing, may_collide, overlap, standings};
use crate::core::land::{
    Cand, OwnFacts, Theirs, into_moves, not_ours, order, parents, restack_marks, target,
};
use crate::core::ticks;
use crate::error::{PawError, Result};
use crate::output::Output;
use crate::ports::{Authored, BranchInfo, Move, Past, Sha};
use crate::util::{arg, names as listed};

/// For each branch, some others.
pub type Names = BTreeMap<String, Vec<String>>;

#[allow(clippy::trivially_copy_pass_by_ref)] // serde passes a reference
fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// One branch in the plan.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Item {
    /// The branch.
    pub branch: String,
    /// Its tip when planned.
    pub tip: Sha,
    /// Its type.
    pub branch_type: Option<String>,
    /// Where it lands: its target, or in host mode its parent.
    pub target: String,
    /// Why there.
    pub why: String,
    /// The branch it is stacked on.
    pub parent: Option<String>,
    /// Named on the command line.
    pub named: bool,
    /// Commits it has that its target lacks.
    pub ahead: usize,
    /// Commits its target has that it lacks.
    pub behind: usize,
    /// The forecast for it.
    pub forecast: Standing,
    /// The earlier branch it collides with: it needs a restack once that merges.
    pub restack_after: Option<String>,
    /// Every unlanded branch it is built on: when one doesn't land, neither
    /// does this one.
    #[serde(skip)]
    pub under: Vec<String>,
    /// Where `--into` sends it.
    #[serde(skip)]
    pub into: Option<String>,
    /// Its target is only where its request was found to go.
    #[serde(skip)]
    pub found: bool,
    /// Branches it is built on that merged, and are gone from the host.
    #[serde(skip)]
    pub past: Vec<String>,
    /// Unlanded branches it is built on that this landing doesn't take: their
    /// commits go along with it.
    pub carries: Vec<String>,
    /// What it takes along that nobody said to land, in words: in local mode
    /// the person is asked first.
    #[serde(skip)]
    pub brings: Option<String>,
    /// The branches whose commits it has as they were before an amend, a reset or
    /// a rebase there, each with the last of them: they land with it.
    pub outdated: Vec<(String, Sha)>,
    /// Where its rebase starts, when that is known: what is under them stays out.
    #[serde(skip)]
    pub starts: Vec<Sha>,
    /// What rebases made on it.
    #[serde(skip)]
    pub rebased: Rebased,
    /// How many more of the remote's branches may go along, when it has too many
    /// to look at each.
    #[serde(skip_serializing_if = "is_zero")]
    pub carries_more: usize,
    /// Branches whose commits it has that landed there before, which the target
    /// has undone or changed since: the rebase leaves those commits out.
    pub leaves_out: Vec<String>,
    /// The commit its rebase starts after, when that has work which the branch
    /// it was built on has lost since, such as by an amend: that stays out too.
    pub drops: Option<Sha>,
    /// It changes git-paw's own config, which counts only once it has landed.
    pub changes_config: bool,
    /// What host mode will do with it, as its request and remote copy stand.
    pub host: Option<HostStep>,
}

/// A branch left out, and why.
#[derive(Debug, Clone, Serialize)]
pub struct Left {
    /// The branch.
    pub branch: String,
    /// Why.
    pub reason: String,
    /// It has work to land that this landing can't take: for a named branch
    /// that is stopping short.
    #[serde(skip)]
    pub stuck: bool,
}

impl Left {
    fn new(branch: &str, reason: String) -> Self {
        Left {
            branch: branch.to_string(),
            reason,
            stuck: false,
        }
    }

    fn stuck(branch: &str, reason: String) -> Self {
        Left {
            stuck: true,
            ..Left::new(branch, reason)
        }
    }
}

/// The plan.
#[derive(Debug, Clone, Serialize)]
pub struct Plan {
    /// `local` or `host`.
    pub mode: &'static str,
    /// The default branch.
    pub base: String,
    /// The branches, in landing order.
    pub items: Vec<Item>,
    /// Branches left out of the set, with why.
    pub left_out: Vec<Left>,
    /// Other branches ahead of the base, with the command naming them.
    pub others: Vec<String>,
    /// The command that lands exactly this set.
    pub command: String,
    /// No branch was named.
    pub bare: bool,
    /// Where `--into` sends them.
    #[serde(skip)]
    into: Option<String>,
}

impl Plan {
    /// Leaves out each branch that takes along what nobody said to land, when
    /// `why` gives a reason, and the branches built on it.
    pub fn leave_out(&mut self, why: impl Fn(&Item, &str) -> Option<String>) {
        let mut gone: Vec<String> = Vec::new();
        for i in std::mem::take(&mut self.items) {
            let under = i.under.iter().chain(&i.parent).find(|p| gone.contains(p));
            let reason = match (under, &i.brings) {
                (Some(p), _) => Some(waits_on(p)),
                (None, Some(what)) => why(&i, what),
                (None, None) => None,
            };
            if let Some(reason) = reason {
                gone.push(i.branch.clone());
                self.left_out.push(Left::stuck(&i.branch, reason));
            } else {
                self.items.push(i);
            }
        }
        for i in &mut self.items {
            i.restack_after.take_if(|p| gone.contains(p));
        }
        self.name_all();
    }

    /// Writes the command that lands exactly these branches.
    fn name_all(&mut self) {
        let mut command = vec!["git paw land".to_string()];
        command.extend(self.items.iter().map(|i| arg(&i.branch)));
        if let Some(into) = &self.into {
            command.extend(["--into".to_string(), arg(into)]);
        }
        self.command = command.join(" ");
    }
}

/// Says which branches are left out, and why.
pub fn say_left_out(left: &[Left], out: &mut Output) {
    for l in left {
        out.line(&format!("  left out: {} — {}", l.branch, l.reason));
    }
}

/// Why a branch built on `p` is left out with it.
fn waits_on(p: &str) -> String {
    format!("waits on {p}, which it is built on and which is left out too")
}

/// The ref a branch's target is read from: the remote's copy in host mode.
pub fn target_ref(env: &Env, target: &str) -> String {
    match env.loaded.config.land.mode {
        Mode::Host => format!("refs/remotes/{}/{target}", env.loaded.config.land.remote),
        Mode::Local => format!("refs/heads/{target}"),
    }
}

/// A branch's name from its full one, as a person types it.
fn name_of(full: &str) -> &str {
    let name = full.strip_prefix("refs/heads/").unwrap_or(full);
    name.strip_prefix("refs/remotes/").unwrap_or(name)
}

/// The commit a branch would land on now. A local target goes by its exact
/// name, as [`Env::tip_of`] does.
pub fn target_tip(env: &Env, target: &str) -> Result<Option<Sha>> {
    match env.loaded.config.land.mode {
        Mode::Host => env.git.tip(&target_ref(env, target)),
        Mode::Local => env.tip_of(target),
    }
}

/// The branches others land on or start from: the default one and each type's.
pub fn targets(env: &Env) -> BTreeSet<String> {
    let types = env.loaded.config.branches.values();
    types
        .flat_map(|t| [t.land.clone(), t.base.clone()])
        .flatten()
        .chain(env.loaded.base_name())
        .collect()
}

/// Whether others land on a branch, or start from it, so that it stays when it
/// lands itself: one the config names, or that a `land --into` used.
pub fn lasting(env: &Env, b: &str) -> Result<bool> {
    let used = |l: &LandedRec| l.target == b && !l.stacked;
    Ok(targets(env).contains(b) || Landed::load(&*env.store)?.list.iter().any(used))
}

/// Every local branch with commits the base lacks.
fn ahead_of_base(env: &Env, base_ref: &str, base: &str) -> Result<Vec<String>> {
    let within = env.git.branches_within(base_ref)?;
    Ok(env
        .git
        .branches()?
        .into_iter()
        .map(|b| b.name)
        .filter(|b| b != base && !b.starts_with("paw/") && !within.contains(b))
        .collect())
}

/// Why a bare landing leaves a branch to someone else.
pub fn others(
    env: &Env,
    info: &BranchInfo,
    rec: Option<&BranchRec>,
    me: &[String],
    made: &[WorktreeRec],
) -> Option<String> {
    let copy = format!("{}/{}", env.loaded.config.land.remote, info.name);
    let request = rec.and_then(|r| r.request.as_ref());
    let opened = request.is_some_and(|q| q.opened);
    let facts = OwnFacts {
        opener: request
            .filter(|q| !q.opened)
            .and_then(|q| q.author.as_deref()),
        me,
        ours: opened
            || rec.is_some_and(|r| r.set_upstream || r.landed_at(&info.tip))
            || made.iter().any(|w| w.made_branch && w.branch == info.name),
        follows_copy: info.upstream.as_ref() == Some(&copy),
    };
    Some(match not_ours(&facts)? {
        Theirs::Opened(who) => format!("{who} opened its request; name it to land it"),
        Theirs::Pushed => {
            format!("git-paw didn't make it or push {copy} first; name it to land it")
        }
    })
}

/// The set a bare `land` takes, with what it leaves out.
fn bare_set(
    env: &Env,
    no_config: bool,
    base: &str,
    base_ref: &str,
) -> Result<(Vec<String>, Vec<Left>)> {
    let cfg = &env.loaded.config;
    let all = env.git.branches()?;
    let mut set: BTreeSet<String> = BTreeSet::new();
    let mut left = Vec::new();
    if no_config {
        set.extend(ahead_of_base(env, base_ref, base)?);
        return Ok((set.into_iter().collect(), left));
    }
    let recs = BranchRec::all(&*env.store)?;
    let made = Worktrees::load(&*env.store)?.list;
    let me = logins(env)?;
    match cfg.land.mode {
        // Pushing shows a branch to others, and nothing here says one is
        // finished: host mode takes only branches it already pushed or
        // follows a request for. The first time, name them.
        Mode::Host => set.extend(
            recs.iter()
                .filter(|r| !r.pushed.is_empty() || r.request.is_some())
                .map(|r| r.branch.clone()),
        ),
        Mode::Local => {
            set.extend(
                made.iter()
                    .filter(|w| w.purpose != "scratch")
                    .map(|w| w.branch.clone()),
            );
            set.extend(
                all.iter()
                    .filter(|b| !matches!(cfg.type_of(&b.name), crate::config::TypeMatch::None))
                    .map(|b| b.name.clone()),
            );
        }
    }
    let targets = targets(env);
    let given_up = GivenUp::load(&*env.store)?;
    let mut keep = Vec::new();
    for name in set {
        let Some(info) = all.iter().find(|b| b.name == name) else {
            continue;
        };
        if targets.contains(&name) {
            continue;
        }
        let rec = recs.iter().find(|r| r.branch == name);
        // What failed on this very commit fails again; anything else that
        // held it may have passed.
        if let Some(h) = rec
            .and_then(|r| r.hold.as_ref())
            .filter(|h| h.tip == info.tip && h.kind != HoldKind::Other)
        {
            left.push(Left::new(
                &name,
                format!("held, unchanged since: {}; name it to try again", h.reason),
            ));
            continue;
        }
        if let Some(reason) = others(env, info, rec, &me, &made) {
            left.push(Left::new(&name, reason));
            continue;
        }
        let followed = rec.is_some() || made.iter().any(|w| w.branch == name);
        if !followed && given_up.tips.get(&name) == Some(&info.tip) {
            let why = "you gave it up with `git paw clean`; name it to land it";
            left.push(Left::new(&name, why.into()));
            continue;
        }
        keep.push(name);
    }
    Ok((keep, left))
}

/// Where a branch lands without `--into`: where an earlier one sent it, or
/// git-paw's request for it already goes, while that branch exists, else its
/// type's target. A stacked branch's request goes to its
/// parent, which is no answer.
pub fn own_target(env: &Env, rec: &BranchRec, kind: Option<&str>, base: &str) -> String {
    let open = env.loaded.config.land.mode == Mode::Host && rec.request.is_some();
    let there = |t: &str| matches!(target_tip(env, t), Ok(Some(_)));
    let sent = rec.target.clone();
    let sent = sent.filter(|t| open && rec.parent.is_none() && !rec.was_on(t) && there(t));
    let into = rec.into.clone().filter(|t| there(t));
    into.or(sent)
        .unwrap_or_else(|| env.loaded.config.land_target(kind, base))
}

/// How to get a target that isn't where a landing needs it.
pub fn no_target(env: &Env, t: &str, base: &str) -> Result<String> {
    let land = &env.loaded.config.land;
    let copy = format!("{}/{t}", land.remote);
    Ok(if land.mode == Mode::Host {
        format!(
            "{} has no {t}: push it first, or land with `--into`",
            land.remote
        )
    } else if env.git.tip(&format!("refs/remotes/{copy}"))?.is_some() {
        format!(
            "{t} is only on {}: make it here with `git branch {} {}`",
            land.remote,
            arg(t),
            arg(&copy)
        )
    } else {
        format!(
            "there is no branch {t}: make it with `git branch {} {}`",
            arg(t),
            arg(base)
        )
    })
}

/// Builds the plan for `args`.
#[allow(clippy::too_many_lines, reason = "the plan, step by step")]
pub fn build(env: &Env, args: &LandArgs) -> Result<Plan> {
    let cfg = &env.loaded.config;
    let host = cfg.land.mode == Mode::Host;
    let base = env.loaded.base_name()?;
    let base_ref = target_ref(env, &base);
    let no_config = env.loaded.sources.iter().all(|s| !s.exists);
    let is_bare = args.branches.is_empty();
    if env.git.tip(&base_ref)?.is_none() {
        return Err(PawError::refused(no_target(env, &base, &base)?));
    }
    if let Some(into) = &args.into
        && target_tip(env, into)?.is_none()
    {
        let (make, push) = (arg(into), if host { " and push it" } else { "" });
        return Err(PawError::refused(format!(
            "no branch `{into}` to land on; make it with `git branch {make} {}`{push}",
            arg(&base)
        )));
    }
    let (names, mut left_out) = if is_bare {
        bare_set(env, no_config, &base, &base_ref)?
    } else {
        for b in &args.branches {
            if env.tip_of(b)?.is_none() {
                return Err(PawError::refused(format!("no branch `{b}`")));
            }
        }
        let mut names = args.branches.clone();
        let mut seen = BTreeSet::new();
        names.retain(|b| seen.insert(b.clone()));
        (names, Vec::new())
    };
    // Types and targets.
    let (mut kinds, mut tips, mut own) = (BTreeMap::new(), BTreeMap::new(), BTreeMap::new());
    let (mut cands, mut in_target) = (Vec::new(), BTreeSet::new());
    let into_for = |kind_target: &str| {
        args.into
            .as_deref()
            .filter(|_| into_moves(kind_target, &base, names.len() == 1))
    };
    for (i, b) in names.iter().enumerate() {
        let kind = match env.kind_of(b)? {
            Ok(k) => k,
            Err(types) if args.into.is_none() => {
                left_out.push(Left::stuck(
                    b,
                    format!(
                        "its name matches branch types {}: land it with `--into <branch>`",
                        types.join(" and ")
                    ),
                ));
                continue;
            }
            Err(_) => None,
        };
        let tip = env.tip_of(b)?.unwrap_or_default();
        let rec = BranchRec::load(&*env.store, b)?;
        let kt = own_target(env, &rec, kind.as_deref(), &base);
        let t = into_for(&kt).map_or_else(|| kt.clone(), str::to_string);
        if target_tip(env, &t)?.is_none() {
            left_out.push(Left::stuck(b, no_target(env, &t, &base)?));
            continue;
        }
        let at = released(env, b, &tip, &t)?;
        // Landed on one branch, it can still be taken to another.
        let elsewhere =
            (args.into.is_some() || rec.into.is_some()) && rec.target.as_ref() != Some(&t);
        if host && rec.landed_at(&at) && !elsewhere {
            let then = match super::yet_to_reach(env, &rec, &tip)? {
                Some(home) => onward(b, &home),
                None => format!("`git paw clean {}` removes what it left", arg(b)),
            };
            let on = rec.target.as_deref().unwrap_or(&t);
            left_out.push(Left::new(b, format!("already landed on {on}; {then}")));
            in_target.insert(b.clone());
            continue;
        }
        let (ahead, _) = env.git.ahead_behind(&at, &target_ref(env, &t))?;
        // A `git pull --rebase` there gives what landed other ids.
        let there = || env.git.lacking(&target_ref(env, &t), &at, None);
        let landed = ahead != 0 && !host && rec.landed_at(&at) && there()? == 0;
        // A branch git-paw follows still has its merge to record.
        if ahead == 0 && !(host && rec.request.is_some()) || landed {
            left_out.push(Left::new(
                b,
                format!("nothing to land: {t} already has its commits"),
            ));
            in_target.insert(b.clone());
            continue;
        }
        kinds.insert(b.clone(), kind);
        own.insert(b.clone(), kt);
        tips.insert(b.clone(), tip);
        cands.push(Cand {
            name: b.clone(),
            ahead,
            named: (!is_bare).then_some(i),
        });
    }
    let into = target_ref(env, args.into.as_deref().unwrap_or(&base));
    let mut within = BTreeMap::new();
    for (b, tip) in &tips {
        within.insert(b.clone(), env.git.branches_within(tip)?);
    }
    let leans = leans_on(env, &tips, &into, &in_target, &within)?;
    let on = built_on(env, &cands, &tips, &into, &in_target, (&within, &leans))?;
    if is_bare {
        leave_out_stacked(&mut cands, &on, &mut left_out);
    }
    // Host mode remembers a parent across days, while it hasn't landed.
    let mut recorded = BTreeMap::new();
    for c in cands.iter().filter(|_| host) {
        let rec = BranchRec::load(&*env.store, &c.name)?;
        if let Some(p) = on_record(env, &rec)?
            .filter(|p| !BranchRec::load(&*env.store, p).map_or(true, |r| r.landed))
        {
            recorded.insert(c.name.clone(), p);
        }
    }
    // A parent a child was merged into holds that child, and stays its parent.
    let above = |x: &str, y: &str| {
        let chain = std::iter::successors(recorded.get(x), |p| recorded.get(*p));
        chain.take(recorded.len()).any(|p| p == y)
    };
    let holds = |x: &str, y: &str| within.get(y).is_some_and(|w| w.iter().any(|b| b == x));
    let contains =
        |x: &str, y: &str| (holds(x, y) || leans[y].iter().any(|b| b == x)) && !above(x, y);
    let mut stack = parents(&cands, &contains);
    let at = |b: &str| format!("refs/heads/{b}");
    for (b, p) in &recorded {
        // The one on record may have commits this branch lacks by now. It
        // gives way to a branch put in between, or one this was moved onto.
        let stays = |near: &String| {
            let still = holds(p, b) || leans[b].contains(p) || above(p, near);
            !holds(p, near) && (still || env.git.is_ancestor(&at(near), &at(p)).unwrap_or(false))
        };
        if stack.get(b).is_none_or(stays) {
            stack.insert(b.clone(), p.clone());
        }
    }
    if host && args.into.is_none() {
        for c in &cands {
            // One put in between, or that this was moved onto, comes before
            // the one on record.
            if let Some(p) = sent_parent(env, &c.name, &on[&c.name], &tips)? {
                stack.insert(c.name.clone(), p);
            }
        }
    }
    let targets: BTreeMap<String, crate::core::land::Target> = cands
        .iter()
        .map(|c| {
            let kind = kinds[&c.name].as_deref();
            let kt = &own[&c.name];
            let parent = stack.get(&c.name).map(String::as_str);
            let mut t = target(kind, kt, parent, into_for(kt), host);
            if parent.is_none()
                && into_for(kt).is_none()
                && *kt != env.loaded.config.land_target(kind, &base)
            {
                let rec = BranchRec::load(&*env.store, &c.name).unwrap_or_default();
                let sent = rec.into.as_ref() == Some(kt);
                t.why = ["its request goes there", "an earlier --into"][usize::from(sent)].into();
            }
            (c.name.clone(), t)
        })
        .collect();
    let looks: Vec<Look> = cands
        .iter()
        .map(|c| Look {
            branch: c.name.clone(),
            tip: tips[&c.name].clone(),
            target: targets[&c.name].branch.clone(),
            parent: stack.get(&c.name).cloned(),
        })
        .collect();
    let (standing, changed) = forecast(env, &looks, &within)?;
    let mut under = on.clone();
    for (b, p) in &stack {
        under.entry(b.clone()).or_default().push(p.clone());
    }
    let ordered = order(&cands, &under, &standing);
    let marks = restack_marks(&ordered, &standing);
    let mut items = Vec::new();
    for b in &ordered {
        let t = &targets[b];
        let (ahead, behind) = env
            .git
            .ahead_behind(&tips[b], &target_ref(env, &t.branch))
            .unwrap_or((0, 0));
        let rebased = rebased(env, b)?;
        let strays = match stack.get(b) {
            Some(p) if tips.contains_key(p) => Vec::new(),
            _ => strays(env, b, &tips[b], &t.branch, &rebased)?,
        };
        let mut more = 0;
        let told = |x: &str| x == b || on[b].iter().chain(&strays).any(|c| c == x);
        // Its parent on record may have been taken from under it by hand.
        let is_in = |x: &str| holds(x, b) || leans[b].iter().any(|l| l == x);
        let mut carries: Vec<String> = on[b]
            .iter()
            .filter(|x| !tips.contains_key(*x) && !strays.contains(x) && is_in(x))
            .filter(|x| !arrived(env, x, &t.branch, &told))
            .cloned()
            .collect();
        if let Some(p) = stack.get(b).filter(|_| host) {
            // Its request is into its parent, so what that has doesn't go.
            let mut below = env.git.branches_within(&at(p)).unwrap_or_default();
            below.extend(chain(env, p)?);
            // What landed where it goes in the end isn't unlanded either.
            carries.retain(|x| !below.contains(x) && !arrived(env, x, &own[b], &told));
        } else {
            carries.extend(strays);
            let (theirs, rest) = theirs(env, b, &tips[b], &t.branch, &rebased)?;
            carries.extend(theirs);
            more = rest;
        }
        items.push(Item {
            branch: b.clone(),
            tip: tips[b].clone(),
            branch_type: kinds[b].clone(),
            target: t.branch.clone(),
            why: t.why.clone(),
            parent: stack.get(b).cloned(),
            named: !is_bare,
            ahead,
            behind,
            forecast: standing.get(b).cloned().unwrap_or_default(),
            restack_after: marks.get(b).cloned(),
            under: under.remove(b).unwrap_or_default(),
            into: into_for(&own[b]).map(Into::into),
            found: false,
            past: Vec::new(),
            carries,
            brings: None,
            outdated: Vec::new(),
            starts: Vec::new(),
            rebased,
            carries_more: more,
            leaves_out: Vec::new(),
            drops: None,
            changes_config: changed
                .get(b)
                .is_some_and(|c| c.iter().any(|p| p == REPO_FILE)),
            host: None,
        });
    }
    for i in &mut items {
        i.outdated = outdated(env, i)?;
    }
    for i in items.iter_mut().filter(|_| !host) {
        if let Some(p) = i.parent.clone() {
            if let Some(start) = tip_before(env, &p, &i.branch, &i.tip)? {
                i.starts_at(env, &start);
                i.drops = lost(env, i, Some(&p), &i.target, &start)?;
            } else if let Some(at) = tips.get(&p).filter(|_| holds(&p, &i.branch)) {
                // It is rebased along with its parent, which tells of its own.
                i.starts_at(env, at);
            }
        } else if let Some(on) = env.tip_of(&i.target)?
            && let Some(start) = landed_under(env, i, &BTreeMap::new(), &i.tip, &on)?
        {
            i.starts_at(env, &start);
            i.leaves_out = undone(env, &i.target, &start)?;
            i.drops = lost(env, i, None, &i.target, &start)?;
        }
    }
    if host && cfg.land.state.is_some() {
        let mut known = BTreeMap::new();
        for i in &mut items {
            i.host = Some(plan_step(env, args, i, &mut known)?);
        }
    }
    for i in &mut items {
        for b in reverted(env, &i.branch, &i.target, &i.tip)? {
            if !i.leaves_out.contains(&b) {
                i.leaves_out.push(b);
            }
        }
    }
    let mut others = Vec::new();
    if is_bare && !no_config {
        others = ahead_of_base(env, &base_ref, &base)?;
        others.retain(|b| {
            let seen = names.contains(b) || left_out.iter().any(|l| &l.branch == b);
            !seen && !settled(env, b)
        });
        for b in others.clone().iter().filter(|_| host) {
            let (rec, tip) = (BranchRec::load(&*env.store, b)?, env.tip_of(b)?);
            let tip = tip.filter(|t| rec.landed_at(t)).unwrap_or_default();
            // Named alone it would stay where it landed.
            if !tip.is_empty()
                && let Some(home) = super::yet_to_reach(env, &rec, &tip)?
            {
                let on = rec.target.as_deref().unwrap_or_default();
                let why = format!("already landed on {on}; {}", onward(b, &home));
                left_out.push(Left::new(b, why));
                others.retain(|x| x != b);
            }
        }
    }
    let mut plan = Plan {
        mode: if host { "host" } else { "local" },
        base,
        items,
        left_out,
        others,
        command: String::new(),
        bare: is_bare,
        into: args.into.clone(),
    };
    let all = plan.items.clone();
    for i in plan.items.iter_mut().filter(|_| !host) {
        i.brings = brings(env, i, &all)?;
    }
    if is_bare && !env.ask.can_ask() {
        plan.leave_out(|i, what| {
            Some(format!(
                "it would take {what} to {} too; name it to land all of that",
                i.target
            ))
        });
    }
    plan.name_all();
    Ok(plan)
}

/// How to take a branch that landed elsewhere to its own target.
fn onward(b: &str, home: &str) -> String {
    let (b, into) = (arg(b), arg(home));
    format!("to land it on {home} too: git paw land {b} --into {into}")
}

/// The commit a branch others land on is at: its remote copy's, when that has
/// work the local branch, at `tip`, was never moved to. Else `tip`.
fn released(env: &Env, b: &str, tip: &Sha, target: &str) -> Result<Sha> {
    let land = &env.loaded.config.land;
    let copy = env.git.tip(&format!("refs/remotes/{}/{b}", land.remote))?;
    Ok(match copy {
        Some(c)
            if land.mode == Mode::Host
                && c != *tip
                && env.git.is_ancestor(tip, &c)?
                && lasting(env, b)?
                && env.git.lacking(&target_ref(env, target), &c, Some(tip))? > 0 =>
        {
            c
        }
        _ => tip.clone(),
    })
}

/// Whether a branch landed where it goes when it is named.
fn settled(env: &Env, b: &str) -> bool {
    let done = || {
        let rec = BranchRec::load(&*env.store, b)?;
        let there = rec.target == Some(super::type_target(env, b)?);
        Ok::<_, PawError>(there && rec.landed_at(&env.tip_of(b)?.unwrap_or_default()))
    };
    done().unwrap_or(false)
}

/// Whether nothing of `b` is left to land for a branch that lands on `target`.
fn arrived(env: &Env, b: &str, target: &str, told: &dyn Fn(&str) -> bool) -> bool {
    let done = || {
        let tip = env.tip_of(b)?.unwrap_or_default();
        let rec = BranchRec::load(&*env.store, b)?;
        let on = target_ref(env, target);
        // Landed elsewhere, it counts once that branch is told of too. A local
        // landing may have been undone since.
        let host = env.loaded.config.land.mode == Mode::Host;
        let has =
            |t: &str| Ok::<_, PawError>(env.git.lacking(&target_ref(env, t), &tip, None)? == 0);
        let there = match rec.target.as_deref().filter(|_| rec.landed_at(&tip)) {
            Some(t) => (t == target || told(t)) && (host || has(t)?),
            None => false,
        };
        Ok::<_, PawError>(there || env.git.is_ancestor(&tip, &on)?)
    };
    done().unwrap_or(false)
}

/// The branches that landed on `target` before under `start`, where a rebase
/// starts, and that it doesn't hold as they landed: merging them again would
/// bring something back. One whose lines it changed since conflicts, and isn't
/// told of.
pub fn undone(env: &Env, target: &str, start: &str) -> Result<Vec<String>> {
    let on = target_ref(env, target);
    // A parent landing in the same run isn't on the host yet.
    if env.git.tip(&on)?.is_none() {
        return Ok(Vec::new());
    }
    let own = env.git.commits(start, std::slice::from_ref(&on))?;
    let mut found = Vec::new();
    let before = Landed::load(&*env.store)?.list.into_iter().rev();
    for l in before.filter(|l| l.target == target).take(50) {
        let old = l.replaced.iter().any(|was| own.contains(was));
        let was = l.from.filter(|was| own.contains(was));
        let was = was.unwrap_or_else(|| l.tip.clone());
        // Git may have deleted it since.
        if env.git.tip(&l.tip)?.is_none() || env.git.tip(&was)?.is_none() {
            continue;
        }
        if !old && !own.contains(&was) {
            continue;
        }
        let again = env.git.merge_tree(&on, &was)?.tree;
        // As it landed it is in the target's history, reverted or not.
        let back = old && env.git.reverts(&on, &l.tip)?.contains(&l.tip);
        if back || again.is_some() && again != env.git.merge_tree(&on, &on)?.tree {
            found.push(l.branch);
        }
    }
    Ok(found)
}

/// `start`, where the rebase of `item` starts, when it has work that `parent`,
/// or else the target, doesn't have any more and the plan doesn't tell of yet.
/// Lines both changed count only for a parent that was amended.
pub fn lost(
    env: &Env,
    item: &Item,
    parent: Option<&str>,
    target: &str,
    start: &str,
) -> Result<Option<Sha>> {
    let mut on = parent.map_or_else(|| target_ref(env, target), |p| format!("refs/heads/{p}"));
    if let (Some(p), Mode::Host) = (parent, env.loaded.config.land.mode) {
        // Only behind its remote copy, the local branch isn't what counts.
        let copy = target_ref(env, p);
        if env.git.tip(&copy)?.is_some() && env.git.is_ancestor(&on, &copy).unwrap_or(false) {
            on = copy;
        }
    }
    if !item.leaves_out.is_empty() || env.git.tip(&on)?.is_none() {
        return Ok(None);
    }
    let gone = match (env.git.merge_tree(&on, start)?.tree, parent) {
        (Some(with), _) => Some(with) != env.git.merge_tree(&on, &on)?.tree,
        (None, Some(p)) => {
            let past = env.git.past()?.remove(p).unwrap_or_default();
            past.amended.contains_key(start)
        }
        (None, None) => false,
    };
    Ok(gone.then(|| start.to_string()))
}

/// The branches whose work `b`, at `tip`, has, that landed on `target` as it was
/// and that a commit there reverted since: a rebase doesn't bring it back. One
/// started from where others land had that work from there, and isn't told.
fn reverted(env: &Env, b: &str, target: &str, tip: &str) -> Result<Vec<String>> {
    let on = target_ref(env, target);
    if env.git.tip(&on)?.is_none() {
        return Ok(Vec::new());
    }
    let mut gone = Vec::new();
    for sha in env.git.reverts(&on, tip)? {
        // A reverted merge took back what it had merged.
        gone.extend(env.git.tip(&format!("{sha}^2")).unwrap_or(None));
        gone.push(sha);
    }
    gone.retain(|sha| env.git.is_ancestor(sha, tip).unwrap_or(false));
    if gone.is_empty() {
        return Ok(gone);
    }
    let moves = env.git.moves(b)?;
    let put = rebased(env, b)?;
    let rebased = |sha: &Sha| put.own.contains(sha) || put.copied.contains(sha);
    let made = |sha: &Sha| moves.iter().any(|(s, how)| s == sha && *how == Move::Made);
    let mut found = BTreeSet::new();
    if gone.iter().any(|sha| made(sha) || rebased(sha)) {
        found.insert(b.to_string());
    }
    // `provision` starts one from a commit of the target, whose work it had.
    let starts = moves.iter().filter_map(|(_, how)| match how {
        Move::Started(from) if from.len() >= 40 => Some(from),
        _ => None,
    });
    for id in starts.filter(|id| id.bytes().all(|c| c.is_ascii_hexdigit())) {
        if env.git.is_ancestor(id, &on).unwrap_or(false) {
            gone.retain(|sha| !env.git.is_ancestor(sha, id).unwrap_or(false));
        }
    }
    let (all, remote) = (targets(env), &env.loaded.config.land.remote);
    let shared = moves.iter().any(|(_, how)| {
        let Move::Started(from) = how else {
            return false;
        };
        let from = from.split(['~', '^', '@']).next().unwrap_or(from);
        let from = name_of(from);
        let copy = from
            .strip_prefix(remote.as_str())
            .and_then(|f| f.strip_prefix('/'));
        all.contains(copy.unwrap_or(from))
    });
    if !shared && !all.contains(b) {
        let list = Landed::load(&*env.store)?.list;
        let first = |sha: &Sha| {
            let has = |l: &&LandedRec| env.git.is_ancestor(sha, &l.tip).unwrap_or(false);
            let new = list.iter().rev().filter(|l| l.target == target).take(50);
            let l = new.filter(has).last();
            l.map(|l| l.branch.clone())
        };
        found.extend(gone.iter().filter_map(first));
    }
    Ok(found.into_iter().collect())
}

/// The commits that rebases made on a branch, by its log.
#[derive(Clone, Debug, Default)]
pub struct Rebased {
    /// Those of its own work.
    own: BTreeSet<Sha>,
    /// The copies of what it only had from another branch.
    copied: BTreeSet<Sha>,
    /// The tips it had before those, with the commits they are copies of.
    before: Vec<Sha>,
}

/// What rebases made on `b`. A plain `git rebase main` copies all that `main`
/// lacks: also what a parent or a branch such as `staging` had.
fn rebased(env: &Env, b: &str) -> Result<Rebased> {
    let (mut all, moves) = (Rebased::default(), env.git.moves(b)?);
    let put = |how: &Move| matches!(how, Move::Rebased(_) | Move::Rewritten);
    if !moves.iter().any(|(_, how)| put(how)) {
        return Ok(all);
    }
    let own = env.git.past()?.remove(b).unwrap_or_default().own;
    let made = |sha: &Sha| moves.iter().any(|(s, how)| s == sha && *how == Move::Made);
    for (i, (sha, how)) in moves.iter().enumerate().rev() {
        let onto = match how {
            Move::Rebased(onto) => Some(onto.clone()),
            Move::Rewritten => None,
            _ => continue,
        };
        let was = moves.get(i + 1).map(|(was, _)| was.clone());
        let not: Vec<Sha> = onto.iter().chain(&was).cloned().collect();
        let new = env.git.authored(sha, &not).unwrap_or_default();
        let not: Vec<Sha> = onto.iter().chain([sha]).cloned().collect();
        let old = was.iter().map(|was| env.git.authored(was, &not));
        let old = old.flat_map(Result::unwrap_or_default).collect::<Vec<_>>();
        for Authored { sha, by, .. } in new {
            let of = old.iter().find(|o| o.by == by).map(|o| &o.sha);
            let others = |of: &Sha| {
                let known = all.own.contains(of) || own.contains(of) || made(of);
                all.copied.contains(of) || !known
            };
            if of.is_some_and(others) {
                all.copied.insert(sha);
                all.before.extend(was.clone());
            } else if of.is_some() || onto.is_some() {
                all.own.insert(sha);
            }
        }
    }
    all.before.dedup();
    Ok(all)
}

/// The remote's own copy of a branch, as last fetched.
fn copy_ref(env: &Env, b: &str) -> String {
    format!("refs/remotes/{}/{b}", env.loaded.config.land.remote)
}

/// `target`, and the remote's copy of it: with what was merged there it is only
/// this clone's that is behind.
fn both(env: &Env, target: &str) -> Result<Vec<String>> {
    let mut found = Vec::new();
    for at in [target_ref(env, target), copy_ref(env, target)] {
        if env.git.tip(&at)?.is_some() && !found.contains(&at) {
            found.push(at);
        }
    }
    Ok(found)
}

/// The branches others land on that brought commits into `b`, whose own target
/// lacks them: a fix for `release` started from `main`. One that has only what
/// was committed on `b`, since `b` landed there too, brought nothing.
fn strays(env: &Env, b: &str, tip: &str, target: &str, rebased: &Rebased) -> Result<Vec<String>> {
    // A release of `develop` is no fix cut from `release`, which has its work.
    let there = env.git.tip(&target_ref(env, target))?;
    if targets(env).iter().any(|t| t == b) || there.is_none() {
        return Ok(Vec::new());
    }
    let not = both(env, target)?;
    let moves = env.git.moves(b)?;
    let made = |sha: &Sha| moves.iter().any(|(s, how)| s == sha && *how == Move::Made);
    let mut foreign = env.git.authored(tip, &not)?;
    foreign.retain(|c| !made(&c.sha) && !rebased.own.contains(&c.sha));
    let mut found = Vec::new();
    if foreign.is_empty() {
        return Ok(found);
    }
    // Under another id it is the same work.
    let has = |at: &str, not: &[String]| {
        let all = env.git.authored(at, not)?;
        Ok::<_, PawError>(all.iter().any(|x| foreign.iter().any(|c| c.by == x.by)))
    };
    // Where it landed before may have brought it commits too.
    let before = BranchRec::load(&*env.store, b)?.target;
    let before = before.filter(|t| t != target && lasting(env, t).unwrap_or(false));
    let mut from = targets(env);
    from.extend(before);
    for t in from {
        for at in both(env, &t)? {
            if !found.contains(&t) && has(&at, &not)? {
                found.push(t.clone());
            }
        }
    }
    // What a landing elsewhere put it on stays in it, whatever became of that
    // branch and of the ones that had landed there.
    for l in Landed::load(&*env.store)?.list {
        let Some(from) = l.from.filter(|_| l.branch == b && !l.stacked) else {
            continue;
        };
        if l.target == target || found.contains(&l.target) || env.git.tip(&l.tip)?.is_none() {
            continue;
        }
        let mut not = vec![from];
        not.retain(|from| matches!(env.git.tip(from), Ok(Some(_))));
        if has(&l.tip, &not)? {
            found.push(l.target);
        }
    }
    Ok(found)
}

/// What `item` takes along that nobody said to land, in words. What the branch
/// its type starts from has is meant to go, and so is all that a branch others
/// land on has, but for a task branch that a fix was landed on once. What one of
/// `all` under it takes along is asked about there.
fn brings(env: &Env, item: &Item, all: &[Item]) -> Result<Option<String>> {
    let b = &item.branch;
    if targets(env).contains(b) || item.branch_type.is_none() && lasting(env, b)? {
        return Ok(None);
    }
    let base = env.loaded.base_name()?;
    let first = (env.loaded.config).start_point(item.branch_type.as_deref(), &base);
    let mut not = item.starts.clone();
    not.extend(both(env, &item.target)?);
    not.extend(both(env, &first)?);
    let mut parents = item.under.iter().chain(&item.parent);
    let under = all.iter().filter(|i| parents.any(|p| *p == i.branch));
    not.extend(under.map(|i| i.tip.clone()));
    let own = env.git.past()?.remove(b).unwrap_or_default().own;
    let put = &item.rebased;
    let mut goes = env.git.authored(&item.tip, &not)?;
    goes.retain(|c| {
        put.copied.contains(&c.sha) || !own.contains(&c.sha) && !put.own.contains(&c.sha)
    });
    // A merge commit alone brings no work, unless it holds some of its own.
    if goes.iter().all(|c| c.merge) && !goes.is_empty() {
        let holds = env.git.own_merges(&item.tip, &not)?;
        goes.retain(|c| holds.iter().any(|(m, _)| *m == c.sha));
    }
    let mut foreign = Vec::new();
    for x in &item.carries {
        // It may have been reset since the work came from there.
        if lasting(env, x)? {
            foreign.extend((!goes.is_empty()).then(|| x.clone()));
            continue;
        }
        let at = match env.tip_of(x)? {
            Some(at) => Some(at),
            None => env.git.tip(&format!("refs/remotes/{x}"))?,
        };
        // An older copy of it, such as a backup, is its own work.
        if let Some(at) = at.filter(|at| !own.contains(at)) {
            // Rebased since, here or there, it has them under other ids.
            let has = env.git.authored(&at, &not)?;
            if goes.iter().any(|c| has.iter().any(|x| x.by == c.by)) {
                foreign.push(x.clone());
            }
        }
    }
    let mut what = Vec::new();
    if !foreign.is_empty() {
        what.push(format!("the commits of {}", listed(&foreign)));
    }
    if item.carries.is_empty() && item.carries_more > 0 && !goes.is_empty() {
        let n = item.carries_more;
        what.push(format!(
            "commits of up to {n} branch(es) of the remote that this plan didn't look at"
        ));
    }
    for (p, sha) in &item.outdated {
        what.push(format!("{}, which {p} gave up,", super::short(sha)));
    }
    Ok((!what.is_empty()).then(|| what.join(" and ")))
}

/// Says which old commits of other branches go along, and that the remote's may
/// when the plan names none of those.
fn say_outdated(env: &Env, i: &Item, out: &mut Output) {
    if i.carries.is_empty() && i.carries_more > 0 {
        out.line(&format!(
            "     may take along the commits of {} branch(es) of the remote that this plan didn't look at",
            i.carries_more
        ));
    }
    let b = arg(&i.branch);
    for (p, sha) in &i.outdated {
        let (sha, target) = (super::short(sha), target_ref(env, &i.target));
        let there = env.tip_of(p).is_ok_and(|at| at.is_some());
        let onto = arg(if there { p } else { name_of(&target) });
        out.line(&format!(
            "     takes along {sha}, which {p} had and has changed or given up since; unless that is meant to land, first run in its worktree: git rebase --onto {onto} {sha} {b}"
        ));
    }
}

impl Item {
    /// Notes that its rebase starts at `start`: what is under that stays out.
    pub fn starts_at(&mut self, env: &Env, start: &str) {
        let out = |sha: &str| env.git.is_ancestor(sha, start).unwrap_or(false);
        self.outdated.retain(|(_, sha)| !out(sha));
        self.starts.push(start.into());
    }
}

/// The branches whose commits `item` has as they were before a reset or an amend
/// there, each with the last one, but for those that are another's own.
/// One at its very tip was moved to it: without that it would have nothing.
fn outdated(env: &Env, item: &Item) -> Result<Vec<(String, Sha)>> {
    let onto = target_ref(env, &item.target);
    if env.git.tip(&onto)?.is_none() {
        return Ok(Vec::new());
    }
    let has = env.git.commits(&item.tip, std::slice::from_ref(&onto))?;
    let mut found = Vec::new();
    let all = env.git.past()?;
    for (p, past) in all.iter().filter(|(p, _)| **p != item.branch) {
        let old = |sha: &&Sha| {
            let own = |(x, o): (&String, &Past)| x != p && o.own.contains(*sha);
            // Of a rebase, the log has the tips before it, not what each became.
            let gone = past.undone.contains(*sha) || past.amended.contains_key(*sha);
            (gone || past.own.contains(*sha) && past.tips.contains(sha)) && !all.iter().any(own)
        };
        if targets(env).contains(p) {
            continue;
        }
        if let Some(sha) = has.iter().find(old).filter(|sha| **sha != item.tip)
            && let Some(at) = env.tip_of(p)?
            && !super::has_work(env, &at, sha)?
        {
            found.push((p.clone(), sha.clone()));
        }
    }
    found.extend(copied(env, item, &onto, &all)?);
    // A branch that is gone since left what it gave up with its landing.
    for l in Landed::load(&*env.store)?.list {
        let old =
            |sha: &&Sha| l.given_up.contains(*sha) && !all.values().any(|o| o.own.contains(*sha));
        if !all.contains_key(&l.branch)
            && let Some(sha) = has.iter().find(old).filter(|sha| **sha != item.tip)
            && !found.iter().any(|(_, at)| at == sha)
            && env.git.tip(&l.tip)?.is_some()
            && !super::has_work(env, &l.tip, sha)?
        {
            found.push((l.branch.clone(), sha.clone()));
        }
    }
    Ok(found)
}

/// As [`outdated`], for the copies that a rebase of `item` by itself, such as
/// `git rebase main`, made of a commit that another branch has amended since.
fn copied(
    env: &Env,
    item: &Item,
    onto: &str,
    all: &BTreeMap<String, Past>,
) -> Result<Vec<(String, Sha)>> {
    let put = &item.rebased;
    let mut found = Vec::new();
    if put.own.is_empty() && put.copied.is_empty() {
        return Ok(found);
    }
    for (p, past) in all.iter().filter(|(p, _)| **p != item.branch) {
        let Some(at) = env.tip_of(p)? else {
            continue;
        };
        let mut old = BTreeSet::new();
        for was in past.amended.keys().chain(&past.moved) {
            old.extend(env.git.commits(was, &[at.clone(), onto.to_string()])?);
        }
        let old: Vec<Sha> = old.into_iter().collect();
        for (sha, was) in env.git.copies(&item.tip, &[onto.to_string()], &old)? {
            let ours = put.own.contains(&sha) || put.copied.contains(&sha);
            if ours && sha != item.tip && !super::has_work(env, &at, &was)? {
                found.push((p.clone(), sha));
                break;
            }
        }
    }
    Ok(found)
}

/// How many of the remote's branches a plan looks at for one branch.
const THEIRS: usize = 10;

/// The remote's branches without one here that `b` is built on and `target`
/// lacks, such as a colleague's, and how many more there are: a long-lived
/// branch has every one that was ever merged into it.
fn theirs(
    env: &Env,
    b: &str,
    tip: &str,
    target: &str,
    rebased: &Rebased,
) -> Result<(Vec<String>, usize)> {
    let onto = target_ref(env, target);
    let Some(at) = env.git.tip(&onto)? else {
        return Ok((Vec::new(), 0));
    };
    // What others land on brought is told of by its name.
    let mut not = vec![onto];
    let remote = &env.loaded.config.land.remote;
    for t in targets(env) {
        not.extend(both(env, &t)?);
    }
    let landed = Landed::load(&*env.store)?.list;
    let past = env.git.past()?;
    let own = past.get(b).map(|past| &past.own);
    let mut found = Vec::new();
    let mut all = env.git.copies_within(remote, tip, &not)?;
    // A rebase left them under it with other ids.
    let has = env.git.authored(tip, &not)?;
    let has = has.iter().filter(|c| rebased.copied.contains(&c.sha));
    let copied: BTreeSet<&String> = has.map(|c| &c.by).collect();
    for was in rebased.before.iter().filter(|_| !copied.is_empty()) {
        for (x, at) in env.git.copies_within(remote, was, &not)? {
            let its = env.git.authored(&at, &not)?;
            if its.iter().any(|c| copied.contains(&c.by)) && !all.iter().any(|(o, _)| *o == x) {
                all.push((x, at));
            }
        }
    }
    all.retain(|(x, sha)| {
        x != b
            && !past.contains_key(x)
            && !own.is_some_and(|own| own.contains(sha))
            && !landed.iter().any(|l| {
                let mut had = l.replaced.iter().chain(&l.given_up).chain(&l.from);
                l.branch == *x && (l.tip == *sha || had.any(|was| was == sha))
            })
    });
    let more = all.len().saturating_sub(THEIRS);
    for (x, sha) in all.into_iter().take(THEIRS) {
        let known = env.tip_of(&x)?.is_some() || targets(env).contains(&x);
        if !known && !super::has_work(env, &at, &sha)? {
            found.push(format!("{remote}/{x}"));
        }
    }
    Ok((found, more))
}

/// A branch and the parents under it, as recorded.
fn chain(env: &Env, b: &str) -> Result<Vec<String>> {
    let mut all = Vec::new();
    let mut next = Some(b.to_string());
    while let Some(b) = next.filter(|b| !all.contains(b)) {
        next = BranchRec::load(&*env.store, &b)?.parent;
        all.push(b);
    }
    Ok(all)
}

/// The branch a child is built on that has no request yet, or one into its
/// parent on record, when this landing
/// doesn't take that one but its request is on the host: the child's goes into
/// it. None when the child has the commits of a second one that isn't under
/// the first, or when others land on it, so that it stays.
pub fn sent_parent(
    env: &Env,
    child: &str,
    on: &[String],
    tips: &BTreeMap<String, Sha>,
) -> Result<Option<String>> {
    let into = target_ref(env, &env.loaded.base_name()?);
    let rec = BranchRec::load(&*env.store, child)?;
    if rec.request.is_some() && rec.parent.is_none() {
        return Ok(None);
    }
    let mut best = None;
    for p in on {
        let rec = BranchRec::load(&*env.store, p)?;
        let sent = rec.request.is_some() && !rec.pushed.is_empty();
        // One it took in itself, such as its own child, isn't under it.
        let above = chain(env, p)?.iter().any(|b| b == child);
        if sent && !above && env.tip_of(p)?.is_some() && !tips.contains_key(p) && !lasting(env, p)?
        {
            let (ahead, _) = env.git.ahead_behind(&format!("refs/heads/{p}"), &into)?;
            best = best.max(Some((ahead, p.clone())));
        }
    }
    let Some((_, best)) = best else {
        return Ok(None);
    };
    let mut under = env.git.branches_within(&format!("refs/heads/{best}"))?;
    under.extend(chain(env, &best)?);
    Ok(on.iter().all(|p| under.contains(p)).then_some(best))
}

/// For each branch, the unlanded ones it was started from that have moved on
/// since, so that their tips aren't in it: it holds commits that were made on
/// them, by their logs, and that neither its own target nor theirs has.
fn leans_on(
    env: &Env,
    tips: &BTreeMap<String, Sha>,
    into: &str,
    in_target: &BTreeSet<String>,
    within: &Names,
) -> Result<Names> {
    let (landed, stay) = (env.git.branches_within(into)?, targets(env));
    let left = env.git.past()?;
    let mut on = Names::new();
    for (b, tip) in tips {
        let to = type_target(env, b)?;
        let mut not = vec![into.to_string()];
        if target_tip(env, &to)?.is_some() {
            not.push(target_ref(env, &to));
        }
        let has: BTreeSet<Sha> = env.git.commits(tip, &not)?.into_iter().collect();
        // Its own last rebase copied what it was built on.
        let before = left.get(b).and_then(|past| past.rebased.as_ref());
        let had: BTreeSet<Sha> = match before {
            Some((old, _)) => env.git.commits(old, &not)?.into_iter().collect(),
            None => BTreeSet::new(),
        };
        // One rebased or amended since, by `land` or by hand, still has the
        // work this one is built on.
        let its = left.get(b);
        let on_old = |p: &String| {
            let (has, past) = (&has, left.get(p));
            let tips = past.into_iter().flat_map(|past| &past.tips);
            tips.filter(move |s| has.contains(*s) && past.is_some_and(|p| p.lent(s, its)))
        };
        let mut near = env.git.sharing(tip, &not)?;
        near.extend(left.keys().filter(|p| on_old(p).next().is_some()).cloned());
        // What that rebase put it on tells what it was taken off.
        let mut onto = into.to_string();
        if let Some((old, to)) = before {
            near.extend(env.git.sharing(old, &not)?);
            if env.git.tip(to)?.is_some() {
                onto.clone_from(to);
            }
        }
        near.sort();
        near.dedup();
        let mut under = Vec::new();
        for p in near {
            let passed = p == *b
                || within[b].contains(&p)
                || within.get(&p).is_some_and(|w| w.contains(b))
                || landed.contains(&p)
                || in_target.contains(&p)
                || stay.contains(&p)
                || p.starts_with("paw/");
            if passed {
                continue;
            }
            // What it landed where it belongs isn't its own any more, unlike
            // what only a branch such as `staging` has, or what it got since.
            let (rec, home) = (BranchRec::load(&*env.store, &p)?, type_target(env, &p)?);
            let there = rec.landed && rec.target.as_ref().is_none_or(|t| *t == to || *t == home);
            let log = if there {
                since_landed(env, &rec)?
            } else {
                env.git.moves(&p)?
            };
            let own = |sha: &Sha| {
                log.iter()
                    .any(|(s, how)| s == sha && !matches!(how, Move::Started(_) | Move::Other))
            };
            let got = |sha: &Sha| {
                let theirs = left.get(&p).is_some_and(|l| l.own.contains(sha));
                theirs && log.iter().any(|(s, _)| s == sha)
            };
            // One deleted meanwhile holds nothing up.
            let Some(at) = env.tip_of(&p)? else { continue };
            let mut old = on_old(&p).filter(|sha| got(sha));
            let amended = |sha: &Sha| {
                let past = left.get(&p);
                past.is_some_and(|l| {
                    super::has_amended(env, l, &at, sha, &mut BTreeMap::new()).unwrap_or(false)
                })
            };
            if old.any(|sha| amended(sha) || !taken_out(env, &at, sha, into).unwrap_or(false)) {
                under.push(p);
                continue;
            }
            let mut not = not.clone();
            if target_tip(env, &home)?.is_some() {
                not.push(target_ref(env, &home));
            }
            // What was amended away since is no longer its own.
            let theirs = env.git.commits(&at, &not)?;
            let shared = |with: &BTreeSet<Sha>| theirs.iter().any(|s| with.contains(s) && own(s));
            // One that others land on has the work of what was tried there.
            let copied = || Ok::<_, PawError>(!lasting(env, &p)?);
            if shared(&has) || shared(&had) && copied()? && !none_left(env, tip, &at, &onto)? {
                under.push(p);
            }
        }
        on.insert(b.clone(), under);
    }
    Ok(on)
}

/// Whether the work up to `old`, a tip of the branch now at `now`, was taken out
/// of it since, such as into a branch of its own: none of its commits is there
/// under another id, amended or not, and merging it brings something, without a
/// conflict.
fn taken_out(env: &Env, now: &str, old: &str, into: &str) -> Result<bool> {
    let with = env.git.merge_tree(now, old)?.tree;
    Ok(none_left(env, now, old, into)?
        && with.is_some()
        && with != env.git.merge_tree(now, now)?.tree)
}

/// Whether `now` still has some of what the commit `sha` itself changed.
pub(super) fn some_left(env: &Env, now: &str, sha: &str) -> Result<bool> {
    let under = format!("{sha}^");
    // A first commit has nothing under it, and an empty one nothing to lose.
    Ok(env.git.tip(&under)?.is_none()
        || env.git.changed_paths(&under, sha)?.is_empty()
        || !none_left(env, now, sha, &under)?)
}

/// Whether none of the commits up to `old`, beyond `into`, is in `now` under
/// another id, amended or not, or squashed.
fn none_left(env: &Env, now: &str, old: &str, into: &str) -> Result<bool> {
    let all = env.git.commits(old, &[into.to_string()])?.len();
    if env.git.lacking(now, old, Some(into))? != all
        || env.git.dropped(now, old, Some(into))? != all
    {
        return Ok(false);
    }
    // Squashed, or changed on top, it brings less than it would without them,
    // be it in one file.
    let brings = |at: &str| {
        let with = env.git.merge_tree(at, old)?;
        Ok::<_, PawError>(match with.tree {
            Some(tree) => Ok(env.git.line_counts(at, &tree)?),
            None => Err(with.conflicts),
        })
    };
    let (here, there) = (brings(now)?, brings(into)?);
    Ok(match (&here, &there) {
        (Ok(here), Ok(there)) => there.iter().all(|p| here.contains(p)),
        _ => here == there,
    })
}

/// A branch's log since it landed; empty when that isn't in it. A host may have
/// put commits of its own on top of what landed.
fn since_landed(env: &Env, rec: &BranchRec) -> Result<Vec<(Sha, Move)>> {
    let mut log = env.git.moves(&rec.branch)?;
    let landed = rec.landed_tip.as_deref().unwrap_or_default();
    let at = |(sha, _): &(Sha, Move)| env.git.is_ancestor(sha, landed).unwrap_or(false);
    log.truncate(log.iter().position(at).unwrap_or(0));
    Ok(log)
}

/// For each branch, the feature branches under it, as `land` would find them:
/// in it, moved on since, or on record.
pub fn under(env: &Env, tips: &BTreeMap<String, Sha>, within: &Names) -> Result<Names> {
    let into = target_ref(env, &env.loaded.base_name()?);
    let landed = env.git.branches_within(&into)?;
    let mut on = leans_on(env, tips, &into, &BTreeSet::new(), within)?;
    for (b, under) in &mut on {
        // What others land on is built on what landed there.
        if targets(env).contains(b) {
            under.clear();
            continue;
        }
        under.extend(within[b].iter().cloned());
        under.extend(on_record(env, &BranchRec::load(&*env.store, b)?)?);
        let there = env
            .git
            .branches_within(&target_ref(env, &type_target(env, b)?));
        let there = there.unwrap_or_default();
        let to = type_target(env, b)?;
        let done = |p: &String| {
            let there = landed.contains(p) || there.contains(p) || targets(env).contains(p);
            there || arrived(env, p, &to, &|_| false)
        };
        let same = |p: &str| env.tip_of(p).is_ok_and(|t| t.as_ref() == tips.get(b));
        under.retain(|p| p != b && !done(p) && !same(p));
    }
    Ok(on)
}

/// The branch one is still stacked on, by its record.
pub fn on_record(env: &Env, rec: &BranchRec) -> Result<Option<String>> {
    let on = rec.stacked_on(&*env.store)?;
    Ok(if on.is_some() && moved_off(env, rec)? {
        None
    } else {
        on
    })
}

/// Whether the person rebased a branch off the parent on record, onto its
/// target or another branch.
pub fn moved_off(env: &Env, rec: &BranchRec) -> Result<bool> {
    let (Some(was), Some(tip)) = (&rec.parent_tip, env.tip_of(&rec.branch)?) else {
        return Ok(false);
    };
    let to = target_ref(env, &type_target(env, &rec.branch)?);
    if env.git.is_ancestor(was, &tip).unwrap_or(false) || env.git.tip(&to)?.is_none() {
        return Ok(false);
    }
    let moves = env.git.moves(&rec.branch)?;
    let last = moves.into_iter().find(|(_, how)| *how != Move::Made);
    let Some((_, Move::Rebased(onto))) = last else {
        return Ok(false);
    };
    // A plain rebase onto the target copies the parent's commits. One git
    // deleted since can't be compared: the record counts then.
    Ok(none_left(env, &tip, was, &onto).unwrap_or(false)
        && (env.git.is_ancestor(&onto, &to).unwrap_or(false) || others_work(env, rec, &onto, &to)?))
}

/// Whether `onto`, which a branch was rebased onto, was made on another branch
/// than itself and the parent on record. One that only sits on the parent, such
/// as another child of it, tells nothing.
fn others_work(env: &Env, rec: &BranchRec, onto: &Sha, to: &str) -> Result<bool> {
    for b in env.git.sharing(onto, &[to.to_string()])? {
        let made = |(sha, how): &(Sha, Move)| match how {
            _ if sha != onto => false,
            Move::Rebased(on) => on != onto,
            how => matches!(how, Move::Made | Move::Rewritten),
        };
        if b != rec.branch && Some(&b) != rec.parent.as_ref() && env.git.moves(&b)?.iter().any(made)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// For each candidate, the other unlanded branches it is built on: their
/// commits are in it, and landing it would land them too.
fn built_on(
    env: &Env,
    cands: &[Cand],
    tips: &BTreeMap<String, Sha>,
    into: &str,
    in_target: &BTreeSet<String>,
    (within, leans): (&Names, &Names),
) -> Result<Names> {
    let all = env.git.branches()?;
    let landed = env.git.branches_within(into)?;
    let mut on = BTreeMap::new();
    for c in cands {
        let tip = &tips[&c.name];
        let mut under = within[&c.name].clone();
        under.extend(leans[&c.name].iter().cloned());
        under.retain(|b| !landed.contains(b));
        let rec = BranchRec::load(&*env.store, &c.name)?;
        if !moved_off(env, &rec)? {
            under.extend(rec.parent.filter(|p| !under.contains(p)));
        }
        under.retain(|b| {
            !in_target.contains(b)
                && !b.starts_with("paw/")
                && all.iter().any(|x| x.name == *b && x.tip != *tip)
        });
        on.insert(c.name.clone(), under);
    }
    Ok(on)
}

/// A bare landing leaves out a branch built on one it left out itself, such
/// as a held one: landing it would land that one's commits.
fn leave_out_stacked(cands: &mut Vec<Cand>, on: &Names, left_out: &mut Vec<Left>) {
    let out: BTreeSet<String> = left_out.iter().map(|l| l.branch.clone()).collect();
    cands.retain(|c| {
        let Some(p) = on[&c.name].iter().find(|b| out.contains(*b)) else {
            return true;
        };
        left_out.push(Left::new(&c.name, waits_on(p)));
        false
    });
}

/// One branch for the forecast.
pub struct Look {
    /// Its name.
    pub branch: String,
    /// Its tip.
    pub tip: Sha,
    /// Where it lands.
    pub target: String,
    /// The branch it is stacked on.
    pub parent: Option<String>,
}

/// What each branch collides with, and the paths each changes.
pub type Forecast = (BTreeMap<String, Standing>, Names);

/// Conflicts with each branch's target and between branches, tick-only
/// overlaps in `[land] ticks` files left out. `within` gives the branches in
/// each one's history.
pub fn forecast(env: &Env, looks: &[Look], within: &Names) -> Result<Forecast> {
    let globs = env.loaded.config.land.tick_globs();
    let real = |a: &str, b: &str, paths: Vec<String>| -> Result<Vec<String>> {
        if paths.is_empty() {
            return Ok(paths);
        }
        let Some(mb) = env.git.merge_base(a, b)? else {
            return Ok(paths);
        };
        let mut keep = Vec::new();
        for p in paths {
            let v = [
                env.git.show_file(&mb, &p)?,
                env.git.show_file(a, &p)?,
                env.git.show_file(b, &p)?,
            ];
            if ticks::resolve(&p, &globs, &v).is_none() {
                keep.push(p);
            }
        }
        Ok(keep)
    };
    let mut target_conflicts = BTreeMap::new();
    let mut changed: Names = BTreeMap::new();
    let mut deleted = changed.clone();
    for l in looks {
        let Some(t_tip) = env.git.tip(&target_ref(env, &l.target))? else {
            continue;
        };
        let mt = env.git.merge_tree(&t_tip, &l.tip)?;
        target_conflicts.insert(l.branch.clone(), real(&t_tip, &l.tip, mt.conflicts)?);
        if let Some(mb) = env.git.merge_base(&t_tip, &l.tip)? {
            changed.insert(l.branch.clone(), env.git.changed_paths(&mb, &l.tip)?);
            deleted.insert(l.branch.clone(), env.git.deleted_paths(&mb, &l.tip)?);
        }
    }
    let on = |a: &Look, b: &Look| {
        a.parent.as_ref() == Some(&b.branch) || within[&a.branch].contains(&b.branch)
    };
    let mut pairs = Vec::new();
    for (i, a) in looks.iter().enumerate() {
        for b in &looks[i + 1..] {
            // Most pairs have no file in common: asking git about each one
            // takes minutes with tens of branches.
            let paths = |l: &Look| changed.get(&l.branch).map_or(&[][..], Vec::as_slice);
            let gone = |l: &Look| deleted.get(&l.branch).map_or(&[][..], Vec::as_slice);
            let apart = !may_collide((paths(a), gone(a)), (paths(b), gone(b)));
            if apart || on(a, b) || on(b, a) {
                continue;
            }
            let mt = env.git.merge_tree(&a.tip, &b.tip)?;
            pairs.push(Pair {
                a: a.branch.clone(),
                b: b.branch.clone(),
                conflicts: real(&a.tip, &b.tip, mt.conflicts)?,
                overlap: overlap(paths(a), paths(b)),
            });
        }
    }
    let names: Vec<String> = looks.iter().map(|l| l.branch.clone()).collect();
    Ok((standings(&names, &target_conflicts, &pairs), changed))
}

/// The checks that run on a branch before it lands or is pushed, in words.
pub(super) fn checks_text(env: &Env, item: &Item) -> String {
    let cfg = &env.loaded.config;
    let host = cfg.land.mode == Mode::Host;
    let named = |what: &str, list: &[String]| {
        if list.is_empty() {
            format!("{what}: none")
        } else {
            format!("{what}: {}", list.join(", "))
        }
    };
    match (host, cfg.land.checks) {
        (true, HostChecks::Quick) => named("quick checks", &cfg.verify.quick),
        (true, HostChecks::None) => "no checks (the request's CI is the gate)".into(),
        _ => cfg
            .gate_for(item.branch_type.as_deref())
            .map_or_else(|| "no gate configured".into(), |g| named("gate", &g)),
    }
}

/// The plan as text.
pub fn print(env: &Env, plan: &Plan, out: &mut Output) {
    let cfg = &env.loaded.config;
    let host = plan.mode == "host";
    let mut head = format!("land plan, {} mode", plan.mode);
    if host {
        let remote = &cfg.land.remote;
        head = format!("{head} (from {remote}; the local base is never moved)");
    }
    if let Some(s) = super::last_gate_secs(env) {
        let took = crate::util::format_duration(std::time::Duration::from_secs(s));
        head = format!("{head}; the slowest recorded gate took {took}");
    }
    out.line(&format!("{head}:"));
    if plan.items.is_empty() {
        out.line("  nothing to land");
    }
    for (n, i) in plan.items.iter().enumerate() {
        let what = if let Some(h) = &i.host {
            h.text.clone()
        } else {
            let step = match &i.parent {
                Some(p) if *p != i.target => format!("rebase onto {} once {p} lands, ", i.target),
                _ if i.behind > 0 => format!("rebase onto {} ({} behind), ", i.target, i.behind),
                _ => String::new(),
            };
            let last = if host { "push" } else { "fast-forward" };
            format!("{step}{}, {last}", checks_text(env, i))
        };
        out.line(&format!(
            "  {}. {} at {} -> {} ({}): {what}",
            n + 1,
            i.branch,
            super::short(&i.tip),
            i.target,
            i.why
        ));
        let f = &i.forecast;
        say_outdated(env, i, out);
        let mut note = |list: &[String], what: &dyn Fn(&str) -> String| {
            if !list.is_empty() {
                out.line(&format!("     {}", what(&listed(list))));
            }
        };
        let more = match i.carries_more {
            0 => String::new(),
            n => format!(", and of up to {n} more on the remote"),
        };
        note(&i.carries, &|l| {
            format!(
                "takes along the commits of {l}{more}, which it is built on and which haven't landed"
            )
        });
        note(&i.leaves_out, &|l| {
            format!(
                "leaves out the commits of {l}, which landed on {t} and were undone or changed there since; if they were reverted, revert that to bring them back",
                t = i.target
            )
        });
        let drops: Vec<String> = i.drops.iter().cloned().collect();
        note(&drops, &|l| {
            format!(
                "leaves out {l}, an earlier version of what this one was built on, changed since, such as by an amend; to land what only {l} had, commit it again",
                l = super::short(l)
            )
        });
        note(&f.target_conflicts, &|l| {
            format!("conflicts with {} in {l}", i.target)
        });
        note(&f.collides_with, &|l| format!("collides with {l}"));
        note(&f.overlaps_with, &|l| {
            format!("changes files {l} also changes; they merge cleanly")
        });
        if i.changes_config {
            out.line(&format!(
                "     changes {REPO_FILE}, which counts only once it has landed"
            ));
        }
        if let Some(e) = &i.restack_after {
            out.line(&format!("     needs a restack once {e} merges"));
        }
    }
    say_left_out(&plan.left_out, out);
    if !plan.others.is_empty() {
        let quoted: Vec<String> = plan.others.iter().map(|b| arg(b)).collect();
        out.line(&format!(
            "other branches ahead of {}: {} — to take them, name them: git paw land {}",
            plan.base,
            plan.others.join(", "),
            quoted.join(" ")
        ));
    }
    if !plan.items.is_empty() {
        out.line(&format!("to land exactly this set: {}", plan.command));
    }
}
