//! Which branches `land` takes, where each lands, and the plan: stacks,
//! collisions and the order.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use super::host::{HostStep, plan_step};
use super::own::{after, both, copy, head, known, made_on, whose};
use super::type_target;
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
use crate::core::own::{How, Known, lost, made_from, taken_off};
use crate::core::ticks;
use crate::error::{PawError, Result};
use crate::output::Output;
use crate::ports::{BranchInfo, Commit, Sha};
use crate::util::{arg, names as listed};

/// For each branch, some others.
pub type Names = BTreeMap<String, Vec<String>>;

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
    /// Unlanded branches it is built on that this landing doesn't take, and whose
    /// commits go along with it.
    pub carries: Vec<String>,
    /// The commits that land, oldest first; in local mode a merge only when it was
    /// made elsewhere and holds changes of its own.
    pub commits: Vec<Commit>,
    /// The commits it was built on that stay out.
    pub leaves_out: Vec<Commit>,
    /// The commits of it that landed and that its target reverted since: they
    /// stay out as well.
    pub reverted: Vec<Commit>,
    /// Why not all of it may have been made on it. Local mode asks first; in host
    /// mode the request shows its commits.
    pub asks: Vec<String>,
    /// The commit its rebase starts after, when that isn't its target.
    pub base: Option<Sha>,
    /// What `--base` said of it, to remember.
    #[serde(skip)]
    pub said: Option<Known>,
    /// A person's `--base` said where its own work starts.
    #[serde(skip)]
    pub cut: bool,
    /// All it has that its target lacks is what it was built on, or `--base` left out.
    #[serde(skip)]
    pub empty: bool,
    /// It changes git-paw's own config, which counts only once it has landed.
    pub changes_config: bool,
    /// What host mode will do with it, as its request and remote copy stand.
    pub host: Option<HostStep>,
}

impl Item {
    /// Why its landing needs an answer, in words.
    pub fn why_ask(&self) -> String {
        let (b, why) = (&self.branch, self.asks.join(", and "));
        format!("not all of {b} is known to be made on it: {why}")
    }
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
    /// Its commits, when what to do depends on them.
    pub commits: Vec<Commit>,
}

impl Left {
    fn new(branch: &str, reason: String) -> Self {
        Left {
            branch: branch.to_string(),
            reason,
            stuck: false,
            commits: Vec::new(),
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
    /// Where `--base` says that the one there is starts.
    #[serde(skip)]
    from: Option<String>,
}

impl Plan {
    /// Leaves out each branch that `why` gives a reason for, and the ones built
    /// on it.
    pub fn leave_out(&mut self, why: &mut dyn FnMut(&mut Item) -> Option<String>) {
        let mut gone: Vec<String> = Vec::new();
        for mut i in std::mem::take(&mut self.items) {
            let under = i.under.iter().chain(&i.parent).find(|p| gone.contains(p));
            let waits = under.map(|p| waits_on(p));
            let left = match waits {
                Some(reason) => Some(Left::stuck(&i.branch, reason)),
                None => why(&mut i).map(|reason| Left {
                    commits: i.commits.clone(),
                    ..Left::stuck(&i.branch, reason)
                }),
            };
            if let Some(left) = left {
                gone.push(i.branch);
                self.left_out.push(left);
            } else {
                self.items.push(i);
            }
        }
        for i in &mut self.items {
            i.restack_after.take_if(|p| gone.contains(p));
        }
        self.name_all();
    }

    /// Leaves out the branches that need an answer when nobody can give one, and
    /// says how to.
    fn wait_for_answers(&mut self, env: &Env) {
        self.leave_out(&mut |i| {
            (!i.asks.is_empty()).then(|| {
                format!(
                    "{}. To land all of it: {}; to land only what comes after one of these commits: {}",
                    i.why_ask(),
                    with_base(env, i, &arg(&i.target)),
                    with_base(env, i, "<commit>")
                )
            })
        });
    }

    /// Writes the command that lands exactly these branches.
    fn name_all(&mut self) {
        let mut command = vec!["git paw land".to_string()];
        command.extend(self.items.iter().map(|i| arg(&i.branch)));
        if let Some(at) = &self.from {
            command.extend(["--base".to_string(), arg(at)]);
        }
        if let Some(into) = &self.into {
            command.extend(["--into".to_string(), arg(into)]);
        }
        self.command = command.join(" ");
    }
}

/// The command that lands a branch with this `--base`, on the target it has now.
pub fn with_base(env: &Env, i: &Item, base: &str) -> String {
    let main = env.loaded.base_name().unwrap_or_default();
    // A target given earlier with `--into`, which the branch never landed on, goes
    // before the one of its type.
    let rec = BranchRec::load(&*env.store, &i.branch).unwrap_or_default();
    let own = |kind: Option<String>| own_target(env, &rec, kind.as_deref(), &main);
    // A name of two types has no target of its own.
    let goes = matches!(env.kind_of(&i.branch), Ok(Ok(kind)) if own(kind.clone()) == i.target);
    let command = format!("git paw land {} --base {base}", arg(&i.branch));
    if goes {
        command
    } else {
        format!("{command} --into {}", arg(&i.target))
    }
}

/// Says which branches are left out, and why.
pub fn say_left_out(env: &Env, left: &[Left], out: &mut Output) {
    for l in left {
        out.line(&format!("  left out: {} — {}", l.branch, l.reason));
        for c in listing(env, &l.commits) {
            out.line(&format!("       {c}"));
        }
    }
}

/// How many commits a plan lists for one branch.
const LISTED: usize = 30;

/// Commits as a person reads them, one per line; of many, the newest.
pub fn listing(env: &Env, commits: &[Commit]) -> Vec<String> {
    let me = env.git.config_get("user.email").ok().flatten();
    let now = env.clock.now();
    let more = commits.len().saturating_sub(LISTED);
    let mut lines: Vec<String> = (more > 0)
        .then(|| format!("{more} older ones, and:"))
        .into_iter()
        .collect();
    lines.extend(commits[more..].iter().map(|c| {
        let who = [c.author.as_str(), "you"][usize::from(me.as_ref() == Some(&c.email))];
        let ago = crate::util::format_ago(now.saturating_sub(c.at));
        format!("{}  {}  ({who}, {ago})", super::short(&c.sha), c.subject)
    }));
    lines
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

/// The branches a landing takes, with what each is.
#[derive(Default)]
struct Taken {
    cands: Vec<Cand>,
    kinds: BTreeMap<String, Option<String>>,
    tips: BTreeMap<String, Sha>,
    /// Where each goes without `--into`.
    own: BTreeMap<String, String>,
    /// Those whose target has their commits already.
    in_target: BTreeSet<String>,
}

/// Looks at each named or chosen branch: what it is and whether it has anything
/// to land; the rest is left out.
fn taken(
    env: &Env,
    args: &LandArgs,
    names: &[String],
    base: &str,
    left_out: &mut Vec<Left>,
) -> Result<Taken> {
    let host = env.loaded.config.land.mode == Mode::Host;
    let mut all = Taken::default();
    for (n, b) in names.iter().enumerate() {
        let kind = match env.kind_of(b)? {
            Ok(k) => k,
            Err(types) if args.into.is_none() => {
                let types = types.join(" and ");
                let why = format!(
                    "its name matches branch types {types}: land it with `--into <branch>`"
                );
                left_out.push(Left::stuck(b, why));
                continue;
            }
            Err(_) => None,
        };
        let tip = env.tip_of(b)?.unwrap_or_default();
        let rec = BranchRec::load(&*env.store, b)?;
        let kt = own_target(env, &rec, kind.as_deref(), base);
        let into = args.into.clone();
        let t = into
            .filter(|_| into_moves(&kt, base, names.len() == 1))
            .unwrap_or_else(|| kt.clone());
        if target_tip(env, &t)?.is_none() {
            left_out.push(Left::stuck(b, no_target(env, &t, base)?));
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
            all.in_target.insert(b.clone());
            continue;
        }
        let (ahead, _) = env.git.ahead_behind(&at, &target_ref(env, &t))?;
        // A `git pull --rebase` there gives what landed other ids.
        let there = || env.git.lacking(&target_ref(env, &t), &at, None);
        let landed = ahead != 0 && !host && rec.landed_at(&at) && there()? == 0;
        // A branch git-paw follows still has its merge to record.
        if ahead == 0 && !(host && rec.request.is_some()) || landed {
            let why = format!("nothing to land: {t} already has its commits");
            left_out.push(Left::new(b, why));
            all.in_target.insert(b.clone());
            continue;
        }
        all.kinds.insert(b.clone(), kind);
        all.own.insert(b.clone(), kt);
        all.tips.insert(b.clone(), tip);
        all.cands.push(Cand {
            name: b.clone(),
            ahead,
            named: (!args.branches.is_empty()).then_some(n),
        });
    }
    Ok(all)
}

/// Each branch's parent among those taken, and in host mode also one whose
/// request is on the host. `on` has all that each is built on.
fn stacks(
    env: &Env,
    args: &LandArgs,
    all: &Taken,
    within: &Names,
    made: &BTreeMap<String, String>,
    on: &Names,
) -> Result<BTreeMap<String, String>> {
    let host = env.loaded.config.land.mode == Mode::Host;
    // Host mode remembers a parent across days, while it hasn't landed.
    let (mut recorded, mut was) = (BTreeMap::new(), BTreeMap::new());
    for c in all.cands.iter().filter(|_| host) {
        let rec = BranchRec::load(&*env.store, &c.name)?;
        if let Some(p) = on_record(env, &rec)?
            .filter(|p| !BranchRec::load(&*env.store, p).map_or(true, |r| r.landed))
        {
            recorded.insert(c.name.clone(), p);
            was.extend(rec.parent_tip.map(|tip| (c.name.clone(), tip)));
        }
    }
    // A parent a child was merged into holds that child, and stays its parent.
    let above = |x: &str, y: &str| {
        let chain = std::iter::successors(recorded.get(x), |p| recorded.get(*p));
        chain.take(recorded.len()).any(|p| p == y)
    };
    let holds = |x: &str, y: &str| within.get(y).is_some_and(|w| w.iter().any(|b| b == x));
    let is_on = |x: &str, y: &str| holds(x, y) || made.get(y).is_some_and(|p| p == x);
    let mut stack = parents(&all.cands, &|x, y| is_on(x, y) && !above(x, y));
    for (b, p) in &recorded {
        // The one on record may have commits this branch lacks by now. It
        // gives way only to a branch put in between.
        let had = |near: &str| {
            let within = |tip: &Sha| env.git.is_ancestor(tip, &head(near)).unwrap_or(false);
            was.get(b).is_some_and(within)
        };
        let stays = |near: &String| !is_on(p, near) && !above(near, p) && !had(near);
        if stack.get(b).is_none_or(stays) {
            stack.insert(b.clone(), p.clone());
        }
    }
    if host && args.into.is_none() {
        for c in &all.cands {
            // One put in between, or that this was moved onto, comes before
            // the one on record.
            if let Some(p) = sent_parent(env, &c.name, &on[&c.name], &all.tips)? {
                stack.insert(c.name.clone(), p);
            }
        }
    }
    Ok(stack)
}

/// The name a `rev` starts from, and the steps from there.
fn split(rev: &str) -> (&str, &str) {
    let end = ["~", "^", "@{"].iter().filter_map(|s| rev.find(s)).min();
    rev.split_at(end.unwrap_or(rev.len()))
}

/// `--base` for a command that may run in another folder, where `HEAD~1`, `@{u}` or
/// `ORIG_HEAD` can be another commit: those by the commit they are here.
fn anywhere(rev: &str, said: Option<&Known>) -> String {
    let (name, _) = split(rev);
    let moves = ["", "@"].contains(&name) || name.to_ascii_uppercase().ends_with("HEAD");
    let at = said.and_then(|k| k.base.as_deref()).filter(|_| moves);
    at.map_or(rev, super::short).to_string()
}

/// The commit that `rev` names for the branch at `tip`: a branch here, or a commit
/// of that one by its short id, goes before a branch only the remote has and a tag,
/// which anybody can push.
fn named(env: &Env, rev: &str, tip: &str) -> Result<Option<Sha>> {
    let (name, rest) = split(rev);
    // Before a branch of that name, as in git: a clone has the remote's `HEAD` too,
    // which a disk that ignores case also finds as `head`.
    if name == "@" || name.eq_ignore_ascii_case("HEAD") {
        return env.git.tip_in(&env.cwd, rev);
    }
    let there = format!("refs/remotes/{name}");
    for full in [format!("refs/heads/{name}"), there] {
        if env.git.tip(&full)?.is_some() {
            return env.git.tip(&format!("{full}{rest}"));
        }
    }
    if name.len() >= 7 {
        let its = env.git.commits(tip, &[])?;
        if let Some(sha) = its.iter().find(|sha| sha.starts_with(name)) {
            return env.git.tip(&format!("{sha}{rest}"));
        }
    }
    let there = copy(env, name);
    if env.git.tip(&there)?.is_some() {
        return env.git.tip(&format!("{there}{rest}"));
    }
    env.git.tip_in(&env.cwd, rev)
}

/// The commit `--base` names, as what it says of the branch: its own work comes
/// after that one.
fn said(env: &Env, args: &LandArgs) -> Result<Option<Known>> {
    let Some(rev) = &args.base else {
        return Ok(None);
    };
    let [b] = args.branches.as_slice() else {
        let why = "`--base` says where one branch starts: name that branch, and only that one";
        return Err(PawError::refused(why));
    };
    let tip = env.tip_of(b)?.unwrap_or_default();
    let Some(at) = named(env, rev, &tip)? else {
        return Err(PawError::refused(format!("no commit `{rev}` for --base")));
    };
    let base = env.git.merge_base(&at, &tip)?;
    // Its target's name means all of it, also when they have nothing in common.
    let mut there = vec![target_ref(env, &type_target(env, b)?)];
    there.extend(args.into.iter().map(|t| target_ref(env, t)));
    let all = targets(env).contains(rev)
        || args.into.as_ref() == Some(rev)
        || there
            .iter()
            .any(|t| env.git.is_ancestor(&at, t).unwrap_or(false));
    if !all && base.as_ref() != Some(&at) {
        let why = format!(
            "{rev} isn't in {b}, so it can't be its --base: name one of its commits, as `git log {}` lists them",
            arg(b)
        );
        return Err(PawError::refused(why));
    }
    if base.as_ref() == Some(&tip) {
        let why = format!("--base {rev} leaves nothing of {b} to land");
        return Err(PawError::refused(why));
    }
    let known = Known {
        base,
        tip,
        ..Known::default()
    };
    Ok(Some(known.now(&env.git.log_of(&head(b))?)))
}

/// Reads for each item of a local landing which commits land, and whether to ask.
fn read_commits(env: &Env, items: &mut [Item], said: Option<&Known>) -> Result<()> {
    for n in 0..items.len() {
        let (ahead, rest) = items.split_at_mut(n);
        let i = &mut rest[0];
        let mut below: Vec<&Item> = Vec::new();
        let mut names: Vec<&String> = i.under.iter().chain(&i.parent).collect();
        while let Some(p) = names.pop() {
            if let Some(p) = ahead.iter().find(|x| x.branch == *p)
                && !below.iter().any(|x| x.branch == p.branch)
            {
                names.extend(p.under.iter().chain(&p.parent));
                below.push(p);
            }
        }
        let (same, other): (Vec<&Item>, Vec<&Item>) =
            below.into_iter().partition(|p| p.target == i.target);
        let same: Vec<_> = (same.iter().map(|p| (p.tip.clone(), p.base.clone()))).collect();
        let other: Vec<_> = other.iter().map(|p| p.tip.clone()).collect();
        let kind = i.branch_type.as_deref();
        let mut start = said.cloned();
        if let Some(p) = i.parent.as_ref().filter(|_| start.is_none())
            && ahead.iter().any(|x| x.branch == *p)
        {
            start = after(env, &i.branch, p, &i.target)?;
        }
        let w = whose(
            env,
            (&i.branch, &i.tip),
            (&i.target, kind),
            (&same, &other),
            start,
        )?;
        (i.empty, i.cut) = (w.nothing, w.cut);
        // All that others landed on such a branch is meant to go.
        let long = targets(env).contains(&i.branch) || kind.is_none() && shared(env, i)?;
        (i.commits, i.leaves_out, i.base) = (w.lands, w.out, w.base);
        i.asks = if long { Vec::new() } else { w.asks };
        only_tried(env, i)?;
        i.said = said.cloned().map(|k| Known {
            on: Some(i.target.clone()),
            ..k
        });
        add_undone(i, w.undone);
    }
    Ok(())
}

/// Whether others landed on this branch, and not only on one of its name before:
/// its log has where that took it.
fn shared(env: &Env, i: &Item) -> Result<bool> {
    let log = env.git.log_of(&head(&i.branch))?;
    let on = |l: &LandedRec| l.target == i.branch && !l.stacked;
    let has = |l: &LandedRec| log.iter().skip(1).any(|s| s.at == l.tip);
    let list = Landed::load(&*env.store)?.list;
    Ok(list.iter().any(|l| on(l) && has(l)))
}

/// Notes what host mode will do with each branch.
fn host_steps(env: &Env, args: &LandArgs, items: &mut [Item]) -> Result<()> {
    let mut known = BTreeMap::new();
    for i in &mut *items {
        i.host = Some(plan_step(env, args, i, &mut known)?);
    }
    // The steps of a branch go by the one under it, which then stays too.
    let under: BTreeSet<String> = items.iter().filter_map(|i| i.parent.clone()).collect();
    for i in items {
        i.empty &= !under.contains(&i.branch);
    }
    Ok(())
}

/// Takes out the branches with nothing of their own, such as a child no one has
/// worked on yet: once such a one counts as landed, `clean` deletes it.
fn without_empty(env: &Env, items: &mut Vec<Item>) -> Vec<Left> {
    let (gone, stay): (Vec<_>, Vec<_>) = items.drain(..).partition(|i| i.empty);
    let one = |b: &String| gone.iter().find(|g| g.branch == *b);
    *items = stay;
    for i in items {
        i.under.retain(|p| one(p).is_none());
        i.restack_after.take_if(|p| one(p).is_some());
        // What is built on it is built on what that was built on.
        while let Some(p) = i.parent.as_ref().and_then(one) {
            i.parent.clone_from(&p.parent);
        }
    }
    let why = |i: &Item| {
        let on = &i.target;
        if i.cut {
            let all = with_base(env, i, &arg(on));
            return format!(
                "nothing to land: `--base` left out all it has that {on} lacks. To land that: {all}"
            );
        }
        format!("nothing to land: all it has that {on} lacks is what it was built on")
    };
    gone.iter().map(|i| Left::new(&i.branch, why(i))).collect()
}

/// Notes the commits that stay out as their target undid them.
pub(super) fn add_undone(i: &mut Item, more: Vec<Commit>) {
    i.reverted.extend(more);
    let mut seen = i.commits.clone();
    i.reverted.retain(|c| {
        let new = !seen.contains(c);
        seen.push(c.clone());
        new
    });
}

/// Takes off the branches whose commits go along the ones that stay out, and a
/// target such as `staging`, when all that it has of these were made on the branch.
pub(super) fn only_tried(env: &Env, i: &mut Item) -> Result<()> {
    // They may have been rebased or reworded there since.
    let lands: BTreeSet<_> = i.commits.iter().map(|c| &c.by).collect();
    let on = [target_ref(env, &i.target)];
    for x in std::mem::take(&mut i.carries) {
        let holds = env.git.history(&both(env, &x)?, &on)?;
        if holds.iter().any(|c| lands.contains(&c.by)) {
            i.carries.push(x);
        }
    }
    let config = &env.loaded.config;
    let start = config.start_point(i.branch_type.as_deref(), &env.loaded.base_name()?);
    let on = targets(env);
    if i.asks.is_empty() {
        i.carries.retain(|x| *x == start || !on.contains(x));
    }
    Ok(())
}

/// The other branches ahead of the base, for a bare landing to name; one that
/// landed and has further to go is left out with how.
fn rest(env: &Env, names: &[String], base: &str, left_out: &mut Vec<Left>) -> Result<Vec<String>> {
    let mut others = ahead_of_base(env, &target_ref(env, base), base)?;
    others.retain(|b| {
        let seen = names.contains(b) || left_out.iter().any(|l| &l.branch == b);
        !seen && !settled(env, b)
    });
    if env.loaded.config.land.mode == Mode::Local {
        return Ok(others);
    }
    for b in others.clone() {
        let (rec, tip) = (BranchRec::load(&*env.store, &b)?, env.tip_of(&b)?);
        let tip = tip.filter(|t| rec.landed_at(t)).unwrap_or_default();
        // Named alone it would stay where it landed.
        if !tip.is_empty()
            && let Some(home) = super::yet_to_reach(env, &rec, &tip)?
        {
            let on = rec.target.as_deref().unwrap_or_default();
            let why = format!("already landed on {on}; {}", onward(&b, &home));
            left_out.push(Left::new(&b, why));
            others.retain(|x| *x != b);
        }
    }
    Ok(others)
}

/// The branches `args` names, or a bare landing takes, with what that leaves out.
fn chosen(env: &Env, args: &LandArgs, base: &str) -> Result<(Vec<String>, Vec<Left>)> {
    if args.branches.is_empty() {
        let no_config = env.loaded.sources.iter().all(|s| !s.exists);
        return bare_set(env, no_config, base, &target_ref(env, base));
    }
    for b in &args.branches {
        if env.tip_of(b)?.is_none() {
            return Err(PawError::refused(format!("no branch `{b}`")));
        }
    }
    let mut names = args.branches.clone();
    let mut seen = BTreeSet::new();
    names.retain(|b| seen.insert(b.clone()));
    Ok((names, Vec::new()))
}

/// Refuses a landing whose default branch or `--into` isn't there.
fn check_targets(env: &Env, args: &LandArgs, base: &str) -> Result<()> {
    if target_tip(env, base)?.is_none() {
        return Err(PawError::refused(no_target(env, base, base)?));
    }
    if let Some(into) = &args.into
        && target_tip(env, into)?.is_none()
    {
        let host = env.loaded.config.land.mode == Mode::Host;
        let (make, push) = (arg(into), if host { " and push it" } else { "" });
        return Err(PawError::refused(format!(
            "no branch `{into}` to land on; make it with `git branch {make} {}`{push}",
            arg(base)
        )));
    }
    Ok(())
}

/// Where each branch goes in this landing, and why.
fn goes_to(
    env: &Env,
    args: &LandArgs,
    all: &Taken,
    stack: &BTreeMap<String, String>,
    (base, alone): (&str, bool),
) -> BTreeMap<String, crate::core::land::Target> {
    let host = env.loaded.config.land.mode == Mode::Host;
    let one = |c: &Cand| {
        let (kind, kt) = (all.kinds[&c.name].as_deref(), &all.own[&c.name]);
        let into = (args.into.as_deref()).filter(|_| into_moves(kt, base, alone));
        let parent = stack.get(&c.name).map(String::as_str);
        let mut t = target(kind, kt, parent, into, host);
        if parent.is_none() && into.is_none() && *kt != env.loaded.config.land_target(kind, base) {
            let rec = BranchRec::load(&*env.store, &c.name).unwrap_or_default();
            let sent = rec.into.as_ref() == Some(kt);
            t.why = ["its request goes there", "an earlier --into"][usize::from(sent)].into();
        }
        (c.name.clone(), t)
    };
    all.cands.iter().map(one).collect()
}

/// The branches whose commits `b` takes along: unlanded ones it is built on that
/// this landing doesn't take, and the one its type starts from when it brings
/// more than that one's.
fn carried(
    env: &Env,
    b: &str,
    all: &Taken,
    on: &[String],
    (goes, parent): (&str, Option<&String>),
) -> Result<Vec<String>> {
    let told = |x: &str| x == b || on.iter().any(|c| c == x);
    let mut carries: Vec<String> = on
        .iter()
        .filter(|x| !all.tips.contains_key(*x) && !arrived(env, x, goes, &told))
        .cloned()
        .collect();
    if let Some(p) = parent.filter(|_| env.loaded.config.land.mode == Mode::Host) {
        // Its request is into its parent, so what that has doesn't go.
        let mut below = env.git.branches_within(&head(p)).unwrap_or_default();
        below.extend(chain(env, p)?);
        // What landed where it goes in the end isn't unlanded either.
        carries.retain(|x| !below.contains(x) && !arrived(env, x, &all.own[b], &told));
        return Ok(carries);
    }
    let base = env.loaded.base_name()?;
    let first = (env.loaded.config).start_point(all.kinds[b].as_deref(), &base);
    let there = both(env, goes)?;
    if first != goes && !targets(env).contains(b) && !there.is_empty() {
        for at in both(env, &first)? {
            if let Some(at) = env.git.merge_base(&at, &all.tips[b])?
                && at != all.tips[b]
                && !(there.iter()).any(|t| env.git.is_ancestor(&at, t).unwrap_or(false))
                && !carries.contains(&first)
            {
                carries.push(first.clone());
            }
        }
    }
    Ok(carries)
}

/// Builds the plan for `args`.
pub fn build(env: &Env, args: &LandArgs) -> Result<Plan> {
    let cfg = &env.loaded.config;
    let host = cfg.land.mode == Mode::Host;
    let base = env.loaded.base_name()?;
    let is_bare = args.branches.is_empty();
    check_targets(env, args, &base)?;
    let (names, mut left_out) = chosen(env, args, &base)?;
    let said = said(env, args)?;
    let mut all = taken(env, args, &names, &base, &mut left_out)?;
    let (mut within, mut made) = (BTreeMap::new(), BTreeMap::new());
    for (b, tip) in &all.tips {
        within.insert(b.clone(), env.git.branches_within(tip)?);
        if let Some(p) = made_on(env, b, tip)?
            && !targets(env).contains(&p)
        {
            made.insert(b.clone(), p);
        }
    }
    let into = target_ref(env, args.into.as_deref().unwrap_or(&base));
    let on = built_on(
        env,
        &all.cands,
        &all.tips,
        &into,
        &all.in_target,
        (&within, &made),
    )?;
    if is_bare {
        leave_out_stacked(&mut all.cands, &on, &mut left_out);
    }
    let stack = stacks(env, args, &all, &within, &made, &on)?;
    let targets = goes_to(env, args, &all, &stack, (&base, names.len() == 1));
    let look = |c: &Cand| Look {
        branch: c.name.clone(),
        tip: all.tips[&c.name].clone(),
        target: targets[&c.name].branch.clone(),
        parent: stack.get(&c.name).cloned(),
    };
    let looks: Vec<Look> = all.cands.iter().map(look).collect();
    let (standing, changed) = forecast(env, &looks, &within)?;
    let mut under = on.clone();
    for (b, p) in &stack {
        under.entry(b.clone()).or_default().push(p.clone());
    }
    let ordered = order(&all.cands, &under, &standing);
    let marks = restack_marks(&ordered, &standing);
    let mut items = Vec::new();
    for b in &ordered {
        let (t, tip, parent) = (&targets[b], &all.tips[b], stack.get(b));
        let counts = env.git.ahead_behind(tip, &target_ref(env, &t.branch));
        let (ahead, behind) = counts.unwrap_or((0, 0));
        let moved = into_moves(&all.own[b], &base, names.len() == 1);
        items.push(Item {
            branch: b.clone(),
            tip: tip.clone(),
            branch_type: all.kinds[b].clone(),
            target: t.branch.clone(),
            why: t.why.clone(),
            parent: parent.cloned(),
            named: !is_bare,
            ahead,
            behind,
            forecast: standing.get(b).cloned().unwrap_or_default(),
            restack_after: marks.get(b).cloned(),
            under: under.remove(b).unwrap_or_default(),
            into: args.into.clone().filter(|_| moved),
            carries: carried(env, b, &all, &on[b], (&t.branch, parent))?,
            reverted: reverted(env, b, &t.branch, tip)?,
            changes_config: (changed.get(b)).is_some_and(|c| c.iter().any(|p| p == REPO_FILE)),
            base: said.as_ref().and_then(|k| k.base.clone()),
            said: said.clone(),
            ..Item::default()
        });
    }
    if !host {
        read_commits(env, &mut items, said.as_ref())?;
    } else if cfg.land.state.is_some() {
        host_steps(env, args, &mut items)?;
    }
    left_out.extend(without_empty(env, &mut items));
    let mut others = Vec::new();
    if is_bare && !env.loaded.sources.iter().all(|s| !s.exists) {
        others = rest(env, &names, &base, &mut left_out)?;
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
        from: (args.base.as_ref()).map(|rev| anywhere(rev, said.as_ref())),
    };
    if !host && !env.ask.can_ask() {
        plan.wait_for_answers(env);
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

/// The commits of `b`, at `tip`, that `target` has as they were and that a commit
/// there reverted since: a rebase doesn't bring them back. What the target
/// had already when the branch was made from it isn't told.
fn reverted(env: &Env, b: &str, target: &str, tip: &str) -> Result<Vec<Commit>> {
    let on = target_ref(env, target);
    if env.git.tip(&on)?.is_none() {
        return Ok(Vec::new());
    }
    let within = |a: &str, b: &str| env.git.is_ancestor(a, b).unwrap_or(false);
    let mut gone: Vec<Commit> = Vec::new();
    for sha in env.git.reverts(&on, tip)?.iter().rev() {
        let Ok(Some(_)) = env.git.tip(sha) else {
            continue;
        };
        // A reverted merge took back what it had merged.
        let merged = env.git.tip(&format!("{sha}^2")).is_ok_and(|x| x.is_some());
        let under = format!("{sha}{}", ["^@", "^1"][usize::from(merged)]);
        for c in env.git.history(std::slice::from_ref(sha), &[under])? {
            if !c.merge() && within(&c.sha, tip) && !gone.contains(&c) {
                gone.push(c);
            }
        }
    }
    if gone.is_empty() {
        return Ok(Vec::new());
    }
    let log = env.git.log_of(&head(b))?;
    let from = match known(env, b)?.and_then(|k| k.from) {
        Some(from) => Some(from),
        None => made_from(&log).map(|f| name_of(f).to_string()),
    };
    let remote = format!("{}/", env.loaded.config.land.remote);
    let shared = from.is_some_and(|f| targets(env).contains(f.strip_prefix(&remote).unwrap_or(&f)));
    if let Some(start) = log.first().filter(|_| shared) {
        gone.retain(|c| !within(&c.sha, &start.at));
    }
    Ok(gone)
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

/// For each branch, the feature branches under it, as `land` would find them:
/// in it, the one it was made from, or on record.
pub fn under(env: &Env, tips: &BTreeMap<String, Sha>, within: &Names) -> Result<Names> {
    let into = target_ref(env, &env.loaded.base_name()?);
    let landed = env.git.branches_within(&into)?;
    let mut on = Names::new();
    for (b, tip) in tips {
        // What others land on is built on what landed there.
        if targets(env).contains(b) {
            on.insert(b.clone(), Vec::new());
            continue;
        }
        let mut under = within[b].clone();
        under.extend(made_on(env, b, tip)?);
        under.extend(on_record(env, &BranchRec::load(&*env.store, b)?)?);
        let to = type_target(env, b)?;
        let there = env.git.branches_within(&target_ref(env, &to));
        let there = there.unwrap_or_default();
        let done = |p: &String| {
            let there = landed.contains(p) || there.contains(p) || targets(env).contains(p);
            there || arrived(env, p, &to, &|_| false)
        };
        let same = |p: &str| env.tip_of(p).is_ok_and(|t| t.as_ref() == Some(tip));
        under.sort();
        under.dedup();
        under.retain(|p| p != b && !p.starts_with("paw/") && !done(p) && !same(p));
        on.insert(b.clone(), under);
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

/// Whether the person rebased a branch off the parent on record: that rebase left
/// all of the parent's own commits behind, and none of them is in the branch
/// under another id.
pub fn moved_off(env: &Env, rec: &BranchRec) -> Result<bool> {
    let (Some(was), Some(p)) = (&rec.parent_tip, &rec.parent) else {
        return Ok(false);
    };
    let to = target_ref(env, &type_target(env, &rec.branch)?);
    let Some(tip) = env.tip_of(&rec.branch)? else {
        return Ok(false);
    };
    if env.git.is_ancestor(was, &tip).unwrap_or(false) || env.git.tip(&to)?.is_none() {
        return Ok(false);
    }
    let log = env.git.log_of(&head(&rec.branch))?;
    let had: Vec<Sha> = log.iter().map(|s| s.at.clone()).collect();
    let since = env.git.history(&had, &[format!("{was}^@")])?;
    if !matches!(taken_off(&log, &since, was), Some(How::Rebased(_))) {
        return Ok(false);
    }
    let mut parent = vec![was.clone()];
    parent.extend(env.git.tip(&head(p))?);
    parent.extend(env.git.tip(&copy(env, p))?);
    // What the parent is built on itself isn't its own.
    let mut not = vec![to.clone()];
    let under = BranchRec::load(&*env.store, p)?;
    not.extend(under.parent_tip.filter(|_| under.parent.is_some()));
    let theirs = env.git.history(&parent, &not)?;
    let its = env.git.history(&[tip], &[to])?;
    let own = theirs.iter().filter(|c| !c.merge()).count();
    Ok(lost(&theirs, &its).len() == own)
}

/// For each candidate, the other unlanded branches it is built on: their
/// commits are in it, and landing it would land them too.
fn built_on(
    env: &Env,
    cands: &[Cand],
    tips: &BTreeMap<String, Sha>,
    into: &str,
    in_target: &BTreeSet<String>,
    (within, made): (&Names, &BTreeMap<String, String>),
) -> Result<Names> {
    let all = env.git.branches()?;
    let landed = env.git.branches_within(into)?;
    let mut on = BTreeMap::new();
    for c in cands {
        let tip = &tips[&c.name];
        let mut under = within[&c.name].clone();
        under.extend(
            made.get(&c.name)
                .filter(|p| !within[&c.name].contains(p))
                .cloned(),
        );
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

/// What else the plan has to say of a branch.
fn print_notes(i: &Item, out: &mut Output) {
    let f = &i.forecast;
    let mut note = |list: &[String], what: &dyn Fn(&str) -> String| {
        if !list.is_empty() {
            out.line(&format!("     {}", what(&listed(list))));
        }
    };
    note(&i.carries, &|l| {
        format!("takes along the commits of {l}, which it is built on and which haven't landed")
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

/// The plan as text; `asking` when its questions come right after it.
pub fn print(env: &Env, plan: &Plan, asking: bool, out: &mut Output) {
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
    let commits = |list: &[Commit], what: &str, out: &mut Output| {
        if !list.is_empty() {
            out.line(&format!("     {what}:"));
            for c in listing(env, list) {
                out.line(&format!("       {c}"));
            }
        }
    };
    for (n, i) in plan.items.iter().enumerate() {
        let what = if let Some(h) = &i.host {
            h.text.clone()
        } else {
            let step = match &i.parent {
                Some(p) if *p != i.target => format!("rebase onto {} once {p} lands, ", i.target),
                _ if i.behind > 0 => format!("rebase onto {} ({} behind), ", i.target, i.behind),
                // It takes what stays out off it.
                _ if !i.leaves_out.is_empty() => format!("rebase onto {}, ", i.target),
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
        if !i.asks.is_empty() {
            let how = if plan.mode == "local" {
                "asks first: "
            } else {
                ""
            };
            out.line(&format!("     {how}{}", i.why_ask()));
        }
        // The question lists them again, right before it.
        if i.asks.is_empty() || !asking || plan.mode != "local" {
            commits(&i.commits, "lands", out);
        }
        commits(
            &i.leaves_out,
            if i.cut {
                "leaves out, as its own work starts after them by `--base`"
            } else {
                "leaves out, as it was only built on them"
            },
            out,
        );
        commits(
            &i.reverted,
            &format!(
                "leaves out, as they landed on {} and were undone or changed there since; if they were reverted, revert that to bring them back",
                i.target
            ),
            out,
        );
        print_notes(i, out);
    }
    say_left_out(env, &plan.left_out, out);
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
