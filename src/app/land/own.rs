//! What a branch would land, read for [`judge`] from git's logs and from what
//! git-paw wrote down.

use super::plan::target_ref;
use super::{has_still, type_target};
use crate::app::Env;
use crate::app::records::{Landed, LandedRec, Starts};
use crate::core::own::{
    Facts, How, Known, MIXED, Own, between, held_by, how, judge, lost, made_from, worked,
};
use crate::error::{PawError, Result};
use crate::ports::{Commit, Sha, Step};

/// What a branch would land.
#[derive(Debug, Clone, Default)]
pub struct Whose {
    /// The commits that land, oldest first; a merge only when it holds changes of its
    /// own and wasn't made on the branch.
    pub lands: Vec<Commit>,
    /// Whether all it has that the target lacks is what it was built on.
    pub nothing: bool,
    /// Whether a person said with `--base` where its own work starts.
    pub cut: bool,
    /// The commits it was built on that stay out, and that no landing before
    /// its own brings.
    pub out: Vec<Commit>,
    /// Where its rebase starts.
    pub base: Option<Sha>,
    /// Why some of it may not have been made on it.
    pub asks: Vec<String>,
    /// The commits of it that landed before and that the target undid since:
    /// they stay out.
    pub undone: Vec<Commit>,
}

/// How many of the last landings on a target are looked at for each branch.
const NEWEST: usize = 50;

/// The full name of a local branch.
pub fn head(b: &str) -> String {
    format!("refs/heads/{b}")
}

/// The full name of the remote's copy of a branch, as last fetched.
pub fn copy(env: &Env, b: &str) -> String {
    format!("refs/remotes/{}/{b}", env.loaded.config.land.remote)
}

/// Where a target's work is: the branch it is read from, and the other copy of
/// it, since one may only be behind.
pub fn both(env: &Env, target: &str) -> Result<Vec<String>> {
    let mut found = Vec::new();
    for at in [target_ref(env, target), head(target), copy(env, target)] {
        if !found.contains(&at) && env.git.tip(&at)?.is_some() {
            found.push(at);
        }
    }
    Ok(found)
}

/// What a landing of a branch of this type on `target` has or brings by the
/// config: the target, and the branch the type starts from.
fn meant(env: &Env, target: &str, kind: Option<&str>) -> Result<Vec<String>> {
    let mut all = both(env, target)?;
    let base = env.loaded.base_name()?;
    for at in both(env, &env.loaded.config.start_point(kind, &base))? {
        if !all.contains(&at) {
            all.push(at);
        }
    }
    Ok(all)
}

/// Where git-paw knows a branch to start: from the person's last answer, else
/// from what `provision` noted; none when another branch got the name since.
pub fn known(env: &Env, b: &str) -> Result<Option<Known>> {
    let Some(known) = Starts::load(&*env.store)?.of.remove(b) else {
        return Ok(None);
    };
    let log = env.git.log_of(&head(b))?;
    Ok(known.is_of(b, &log).then_some(known))
}

/// As [`known`], for a landing on `target`: an answer for another says nothing here.
fn known_for(env: &Env, b: &str, target: &str) -> Result<Option<Known>> {
    let here = |k: &Known| k.on.as_ref().is_none_or(|on| on == target);
    Ok(known(env, b)?.filter(here))
}

/// Whether that is what a person said with `--base` of a part of it.
pub fn cut(known: &Known) -> bool {
    known.base.is_some() && known.from.is_none()
}

/// The branch that a branch without any work of its own yet was made from.
pub fn fresh(env: &Env, b: &str) -> Result<Option<Known>> {
    let log = env.git.log_of(&head(b))?;
    let none = log.len() == 1;
    Ok(started(env, b, &log)?.filter(|_| none))
}

/// The branch that `b` was made from, by the first line of its log.
fn started(env: &Env, b: &str, log: &[Step]) -> Result<Option<Known>> {
    let Some(first) = log.first() else {
        return Ok(None);
    };
    let from = made_from(log).map(|f| f.trim_start_matches("refs/heads/"));
    let remote = format!("{}/", env.loaded.config.land.remote);
    let from = from.map(|f| f.trim_start_matches("refs/remotes/"));
    let from = from.map(|f| f.strip_prefix(&remote).unwrap_or(f));
    let Some(from) = from.filter(|f| *f != b && *f != "HEAD") else {
        return Ok(None);
    };
    let there = env.git.tip(&head(from))?.or(env.git.tip(&copy(env, from))?);
    Ok(there.map(|_| Known {
        base: Some(first.at.clone()),
        from: Some(from.into()),
        tip: first.at.clone(),
        nth: 1,
        on: None,
    }))
}

/// The branch that was at the commit `at` when that was new: the one a rebase
/// onto that commit put another on.
fn was_at(env: &Env, b: &str, at: &str) -> Result<Option<String>> {
    let into = target_ref(env, &type_target(env, b)?);
    if env.git.is_ancestor(at, &into).unwrap_or(true) {
        return Ok(None);
    }
    let made = |s: &Step| {
        let rebased = matches!(how(&s.why), How::Rebased(_) | How::Landing(_));
        s.at == at && (rebased || worked(&s.why))
    };
    for x in env.git.branches()? {
        if x.name != b && env.git.log_of(&head(&x.name))?.iter().any(made) {
            return Ok(Some(x.name));
        }
    }
    Ok(None)
}

/// The branch `b`, at `tip`, was made from or put on and still is on: by the last
/// rebase in git's log of it, by git-paw's note or by the name that log starts
/// with; none when that has landed.
pub fn made_on(env: &Env, b: &str, tip: &str) -> Result<Option<String>> {
    let log = env.git.log_of(&head(b))?;
    let onto = log.iter().rev().find_map(|s| match how(&s.why) {
        How::Rebased(onto) => Some(onto),
        _ => None,
    });
    let onto = match onto {
        Some(at) => was_at(env, b, at)?.map(|x| (x, at.to_string())),
        None => None,
    };
    let noted = || Ok::<_, PawError>(known(env, b)?.and_then(|k| Some((k.from?, k.base?))));
    let by_log = || {
        let from = made_from(&log).map(|f| f.strip_prefix("refs/heads/").unwrap_or(f));
        Some((from?.to_string(), log.first()?.at.clone()))
    };
    let found = onto.map_or_else(noted, |on| Ok(Some(on)))?;
    let Some((from, at)) = found.or_else(by_log) else {
        return Ok(None);
    };
    let within = |a: &str, b: &str| env.git.is_ancestor(a, b).unwrap_or(false);
    if from == b || env.tip_of(&from)?.is_none() || !within(&at, tip) {
        return Ok(None);
    }
    // One whose commits the other gave up, or that had none, isn't on it.
    let into = both(env, &type_target(env, b)?)?;
    let mut now = Vec::new();
    for name in [head(&from), copy(env, &from)] {
        now.extend(env.git.tip(&name)?);
    }
    let (then, now) = (
        env.git.history(std::slice::from_ref(&at), &into)?,
        env.git.history(&now, &into)?,
    );
    let work = then.iter().filter(|c| !c.merge()).count();
    if lost(&then, &now).len() == work {
        return Ok(None);
    }
    // Tried on another branch, such as `staging`, it hasn't.
    let to = [type_target(env, &from)?, type_target(env, b)?];
    let landed = Landed::load(&*env.store)?.list;
    let gone = landed.iter().any(|l| {
        let left = l.base.iter().any(|x| within(&at, x));
        let here = l.branch == from && to.contains(&l.target);
        here && !left && had(l).iter().any(|x| within(&at, x))
    });
    Ok((!gone).then_some(from))
}

/// The tips a branch has or had, here and on the remote, the present one first.
fn tips_of(env: &Env, b: &str) -> Result<Vec<Sha>> {
    let mut all = Vec::new();
    let both = [head(b), copy(env, b)];
    for name in &both {
        all.extend(env.git.tip(name)?);
    }
    for name in &both {
        all.extend(env.git.log_of(name)?.into_iter().map(|s| s.at));
    }
    Ok(all)
}

/// The landings on `target`, the last one first: the newest, and each older one
/// of a commit that `tip` holds.
fn landed(env: &Env, target: &str, tip: &str) -> Result<Vec<LandedRec>> {
    let list = Landed::load(&*env.store)?.list.into_iter().rev();
    let mut list: Vec<LandedRec> = list.filter(|l| l.target == target).collect();
    if list.len() > NEWEST {
        let holds = env.git.history(&[tip.into()], &[target_ref(env, target)])?;
        let held = |l: &LandedRec| had(l).iter().any(|at| holds.iter().any(|c| c.sha == *at));
        let mut n = 0;
        list.retain(|l| {
            n += 1;
            n <= NEWEST || held(l)
        });
    }
    Ok(list)
}

/// The tips under which a landing had its commits before.
fn had(l: &LandedRec) -> Vec<Sha> {
    l.from.iter().chain([&l.tip]).cloned().collect()
}

/// The commits of landings on `target` that share some with `tip`, in `commits`,
/// or are of the branch it was made `from`: there these have other ids, or are
/// one commit of a squash. Also apart, those of which the target undid the work
/// since.
fn apart(
    env: &Env,
    target: &str,
    (b, tip, from): (&str, &str, Option<&str>),
    commits: &[Commit],
    landed: &[LandedRec],
) -> Result<(Vec<Sha>, Vec<Sha>)> {
    let on = target_ref(env, target);
    let (mut found, mut undone) = (Vec::new(), Vec::new());
    let back = reverted(env, &on, tip)?;
    for l in landed {
        // What it had been built on stayed out.
        let all = between(commits, &had(l), l.base.as_slice());
        let mut held = held_by(commits, &had(l), tip);
        held.retain(|sha| all.contains(sha));
        let shares = from == Some(&l.branch) || !held.is_empty();
        if !shares || env.git.tip(&l.tip)?.is_none() {
            continue;
        }
        let gone = |c: &Commit| held.contains(&c.sha) && back.iter().any(|b| b.key() == c.key());
        if commits.iter().any(gone) {
            undone.extend(all.clone());
        }
        if !has_still(env, &on, &l.tip)? {
            // Moved back to before that landing, it never had it.
            let squashed = l.request.is_some() || l.how == "squashed";
            if !squashed && !keeps(env, &on, &l.tip, None)? {
                continue;
            }
            // Rewritten since, a branch is there to bring its own back.
            let holds = |at: &Sha| env.git.is_ancestor(at, tip).unwrap_or(false);
            if l.branch == b && !had(l).iter().any(holds) {
                continue;
            }
            undone.extend(all.clone());
        }
        found.extend(all);
    }
    Ok((found, undone))
}

/// The commits of `on` that it reverted and `tip` lacks.
fn reverted(env: &Env, on: &str, tip: &str) -> Result<Vec<Commit>> {
    if env.git.tip(on)?.is_none() {
        return Ok(Vec::new());
    }
    let mut gone = env.git.reverts(on, tip)?;
    gone.retain(|sha| sha.len() >= 40);
    env.git.each(&gone)
}

/// Where `b` starts by the log, for one that lands on `target` after `parent`, which
/// it was made from.
pub fn after(env: &Env, b: &str, parent: &str, target: &str) -> Result<Option<Known>> {
    if known_for(env, b, target)?.is_some() {
        return Ok(None);
    }
    let from = started(env, b, &env.git.log_of(&head(b))?)?;
    Ok(from.filter(|k| k.from.as_deref() == Some(parent)))
}

/// What `b`, at `tip`, would land on `target`. `before` has the tips that land
/// there ahead of it, each with the commit its own work starts after, `beside`
/// those that land elsewhere, and `said` what the person said just now.
pub fn whose(
    env: &Env,
    (b, tip): (&str, &Sha),
    (target, kind): (&str, Option<&str>),
    (before, beside): (&[(Sha, Option<Sha>)], &[Sha]),
    said: Option<Known>,
) -> Result<Whose> {
    let not = meant(env, target, kind)?;
    let log = env.git.log_of(&head(b))?;
    let known = match said {
        Some(k) if k.nth == 0 => Some(k.now(&log)),
        Some(k) => Some(k),
        None => known_for(env, b, target)?,
    };
    let (base, from) = known
        .as_ref()
        .map_or((None, None), |k| (k.base.clone(), k.from.clone()));
    let within = |a: &str, b: &str| env.git.is_ancestor(a, b).unwrap_or(false);
    let outside = |at: &Sha| !not.iter().any(|n| within(at, n));
    let mut parent = match from.as_ref().filter(|_| base.as_ref().is_some_and(outside)) {
        Some(p) => tips_of(env, p)?,
        None => Vec::new(),
    };
    let still: Vec<Sha> = parent.first().into_iter().chain(beside).cloned().collect();
    parent.extend(beside.iter().cloned());
    let landed = landed(env, target, tip)?;
    let mut tips: Vec<Sha> = log.iter().map(|s| s.at.clone()).collect();
    tips.extend([tip.clone()].into_iter().chain(puts(&log).map(Into::into)));
    tips.extend(known.iter().map(|k| k.tip.clone()).chain(base.clone()));
    tips.extend(parent.iter().cloned());
    tips.extend(before.iter().map(|(at, _)| at.clone()));
    tips.extend(landed.iter().flat_map(had));
    // A rebase that a log cut short names no commit.
    tips.retain(|t| t.len() >= 40);
    let commits = env.git.history(&tips, &not)?;
    let (mut apart, mut undone) = apart(env, target, (b, tip, from.as_deref()), &commits, &landed)?;
    let here = |c: &&Commit| log.iter().any(|s| s.at == c.sha && worked(&s.why));
    // What was made on it can have landed with another branch.
    let went = |c: &Commit| here(&c) && apart.contains(&c.sha) && within(&c.sha, tip);
    let went = commits.iter().any(went);
    for (at, base) in before {
        let at = std::slice::from_ref(at);
        apart.extend(between(&commits, at, base.as_slice()));
    }
    let has = if parent.is_empty() && apart.is_empty() && from.is_none() {
        Vec::new()
    } else {
        since(env, target, base, tip)?
    };
    // The commits of its own that landed by themselves aren't in `commits`.
    let mut made: Vec<Sha> = log.iter().map(|s| s.at.clone()).collect();
    made.retain(|sha| !commits.iter().any(|c| c.sha == *sha));
    let there = env.git.each(&made)?;
    let list = Landed::load(&*env.store)?.list.into_iter();
    let brought: Vec<Sha> = list.filter(|l| l.target == b).map(|l| l.tip).collect();
    let facts = |apart| Facts {
        log: &log,
        commits: &commits,
        tip,
        target,
        has: &has,
        brought: &brought,
        there: &there,
        known: known.as_ref(),
        parent: &parent,
        still: &still,
        apart,
    };
    let kept: Vec<Sha> = (apart.iter().filter(|x| !undone.contains(x)))
        .cloned()
        .collect();
    let mut own = judge(facts(&apart));
    if own.lands.is_empty() && !undone.is_empty() {
        // With nothing else in it, it is there to bring that back.
        own = judge(facts(&kept));
        undone.clear();
        apart = kept;
    }
    let strange = commits.iter().filter(|c| c.merge() && !here(c));
    let strange: Vec<_> = strange.map(|c| &c.sha).collect();
    let said = known.as_ref().filter(|k| k.from.is_none());
    let odd = odd_merges(env, &commits, &strange, (tip, &not), &mut own, said)?;
    if own.asks.is_empty() {
        apart.retain(|x| within(x, tip) && !own.base.as_ref().is_some_and(|b| within(x, b)));
        own.asks.extend(brought_back(env, target, &apart, &undone)?);
    }
    let undone = still_undone(env, target, tip, (&commits, &undone), &has)?;
    let its = commits.iter().chain(&there).filter(here);
    let its: Vec<_> = its.map(Commit::key).collect();
    let base = own.base.as_ref().filter(|_| own.asks.is_empty());
    let (mut lands, mut under) = above(env, target, tip, base)?;
    let nothing = base.is_some() && lands.is_empty() && !went;
    under.retain(|c| !commits.contains(c));
    // A rebase keeps who made a commit and when.
    if under.iter().any(|c| its.contains(&c.key())) {
        own.asks.push(MIXED.into());
        lands = above(env, target, tip, None)?.0;
    }
    let sure = own.asks.is_empty();
    let stays = |sha: &Sha| sure && own.all.contains(sha) && !own.lands.contains(sha);
    lands.retain(|c| (!c.merge() || odd.contains(&c.sha)) && !stays(&c.sha));
    under.extend((commits.iter().filter(|c| own.out.contains(&c.sha))).cloned());
    under.retain(|_| sure);
    Ok(Whose {
        lands,
        nothing,
        cut: known.as_ref().is_some_and(cut),
        out: under,
        undone,
        base: own.base,
        asks: own.asks,
    })
}

/// Why a rebase may bring back what `target` undid: work that landed there, `among`
/// the branch's own, so that no start leaves it out.
fn brought_back(env: &Env, target: &str, among: &[Sha], undone: &[Sha]) -> Result<Option<String>> {
    let on = target_ref(env, target);
    // A parent that was never sent has no copy there, and undid nothing.
    if among.is_empty() || env.git.tip(&on)?.is_none() {
        return Ok(None);
    }
    let now = env.git.merge_tree(&on, &on)?.tree;
    for x in among {
        let with = env.git.merge_tree(&on, x)?.tree;
        if undone.contains(x) || with.is_some() && with != now {
            let why = format!("it holds work that {target} undid, among its own");
            return Ok(Some(why));
        }
    }
    Ok(None)
}

/// The commits of `target` that `base` lacks, else `tip`: put on the target's copy
/// of what it was built on, a branch has that too.
fn since(env: &Env, target: &str, base: Option<Sha>, tip: &Sha) -> Result<Vec<Commit>> {
    let there = |at: &Sha| env.git.tip(at).is_ok_and(|t| t.is_some());
    let from = base.filter(there).unwrap_or_else(|| tip.clone());
    env.git.history(&both(env, target)?, &[from])
}

/// Which of the commits `gone`, among `commits`, that `tip` holds `target` undid:
/// of a landing it took back only in part, the rest is there.
fn still_undone(
    env: &Env,
    target: &str,
    tip: &Sha,
    (commits, gone): (&[Commit], &[Sha]),
    has: &[Commit],
) -> Result<Vec<Commit>> {
    let back = reverted(env, &target_ref(env, target), tip)?;
    let among = |list: &[Commit], c: &Commit| list.iter().any(|x| x.key() == c.key());
    let held = held_by(commits, std::slice::from_ref(tip), tip);
    let undone = commits.iter().filter(|c| {
        let was = held.contains(&c.sha) && gone.contains(&c.sha);
        was && (among(&back, c) || !among(has, c))
    });
    Ok(undone.cloned().collect())
}

/// What `tip` holds that `target` lacks: what comes after `base`, and what is under
/// that without the merges. What the branch its type starts from brings, or a local
/// target that is behind lacks, is among it.
fn above(
    env: &Env,
    target: &str,
    tip: &Sha,
    base: Option<&Sha>,
) -> Result<(Vec<Commit>, Vec<Commit>)> {
    let (tip, on) = (std::slice::from_ref(tip), target_ref(env, target));
    let all = env.git.history(tip, std::slice::from_ref(&on))?;
    let Some(base) = base else {
        return Ok((all, Vec::new()));
    };
    let own = env.git.history(tip, &[on, base.clone()])?;
    let mut under = all;
    under.retain(|c| !c.merge() && !own.contains(c));
    Ok((own, under))
}

/// The ones of these `merges` that a branch would land and that hold what a clean
/// merge of their parents wouldn't. One that came after what a person `said` is a
/// reason to ask.
fn odd_merges(
    env: &Env,
    commits: &[Commit],
    merges: &[&Sha],
    (tip, not): (&Sha, &[String]),
    own: &mut Own,
    said: Option<&Known>,
) -> Result<Vec<Sha>> {
    // An answer was about the ones there were by then as well.
    let old = |sha: &Sha| said.is_some_and(|k| env.git.is_ancestor(sha, &k.tip).unwrap_or(false));
    let above = |base: &[Sha]| -> Result<Vec<Sha>> {
        let mut odd = between(commits, std::slice::from_ref(tip), base);
        odd.retain(|sha| merges.contains(&sha));
        if !odd.is_empty() {
            let own = env.git.own_merges(tip, not)?;
            odd.retain(|sha| own.iter().any(|(x, _)| x == sha));
        }
        Ok(odd)
    };
    // After a yes, what it was built on lands too.
    let sure = own.asks.is_empty();
    let base = if sure { own.base.as_slice() } else { &[] };
    let mut odd = above(base)?;
    if let Some(sha) = odd.iter().find(|sha| !old(sha)) {
        let at = super::short(sha);
        own.asks.push(format!(
            "the merge commit {at}, which wasn't made on it, holds changes of its own"
        ));
        if sure {
            odd = above(&[])?;
        }
    }
    Ok(odd)
}

/// Whether `now` still has each commit of `old`, but for those of `not`, amended
/// or not: a rebase and an amend keep who made a commit and when.
pub fn keeps(env: &Env, now: &str, old: &str, not: Option<&str>) -> Result<bool> {
    let without: Vec<String> = not.into_iter().chain([now]).map(Into::into).collect();
    let theirs = env.git.history(&[old.into()], &without)?;
    if theirs.iter().all(Commit::merge) {
        return Ok(true);
    }
    let has = env.git.history(&[now.into()], &[old.into()])?;
    Ok(lost(&theirs, &has).is_empty())
}

/// The newest tip `p` had, here or on the remote, that is in the history of
/// `local`, when `p` still has that work: where a branch made on it starts.
pub fn left_at(env: &Env, p: &str, local: &str) -> Result<Vec<Sha>> {
    let mut found = Vec::new();
    for name in [head(p), copy(env, p)] {
        let Some(now) = env.git.tip(&name)? else {
            continue;
        };
        if let Some(at) = env.git.fork_point(&name, local)?
            && keeps(env, &now, &at, None)?
        {
            found.push(at);
        }
    }
    Ok(found)
}

/// Whether all that happened to a branch since it was at `was` is that git-paw
/// moved it: a rebase by hand can change a commit too.
pub fn only_rebased(log: &[Step], was: &str) -> bool {
    let at = log.iter().rposition(|s| s.at == was);
    at.is_some_and(|i| {
        let mut since = log[i + 1..].iter().map(|s| how(&s.why));
        since.all(|h| matches!(h, How::Landing(_) | How::Moved))
    })
}

/// The commit that the last rebase of a branch put it on.
pub fn put_on(log: &[Step]) -> Option<&str> {
    puts(log).last()
}

/// The commits that rebases put a branch on, oldest first.
fn puts(log: &[Step]) -> impl Iterator<Item = &str> {
    log.iter().filter_map(|s| match how(&s.why) {
        How::Rebased(onto) | How::Landing(onto) => Some(onto),
        _ => None,
    })
}
