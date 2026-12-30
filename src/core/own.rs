//! What a branch would land, and whether all of it was made on it: by git's own
//! log of the branch and by what git-paw wrote down, never by a guess. What
//! those don't show is for the person to say.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::ports::{Commit, Sha, Step};

/// Why a branch has no commit that its own work starts after.
pub const MIXED: &str = "the work it was built on is mixed with its own";

/// What git-paw knows for sure of a branch: when it was at `tip`, its own work
/// was what comes after `base`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Known {
    /// Where its own work starts; none when all of it is to land.
    pub base: Option<Sha>,
    /// The branch it was made from, when `provision` noted this.
    pub from: Option<String>,
    /// The tip this was said of.
    pub tip: Sha,
    /// Which line of its log at that tip this was: a reset can bring the branch
    /// back there with more in its files.
    pub nth: usize,
    /// The target a person said it for: what a branch would land depends on that.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on: Option<String>,
}

impl Known {
    /// The line of the log it was said at.
    fn line(&self, log: &[Step]) -> Option<usize> {
        let mut at = (0..log.len()).filter(|i| log[*i].at == self.tip);
        let last = at.clone().next_back();
        at.nth(self.nth.max(1) - 1).or(last)
    }

    /// Whether it was said of the branch `b` with this log, and not of another that
    /// had its name before.
    pub fn is_of(&self, b: &str, log: &[Step]) -> bool {
        let since = match self.line(log) {
            Some(at) => &log[at + 1..],
            None if shortened(log) => log,
            None => return false,
        };
        let renamed = |s: &Step| {
            let from = s.why.strip_prefix("Branch: renamed refs/heads/")?;
            from.split(' ').next().map(|was| was == b)
        };
        since.iter().find_map(renamed).unwrap_or(true)
    }

    /// Notes that it is said now.
    #[must_use]
    pub fn now(self, log: &[Step]) -> Self {
        let nth = log.iter().filter(|s| s.at == self.tip).count();
        Known { nth, ..self }
    }
}

/// What a line of a branch's log says happened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How<'a> {
    /// A commit was made on it.
    Commit,
    /// Its last commit was amended.
    Amend,
    /// A commit was reverted.
    Revert,
    /// It was rebased onto this commit.
    Rebased(&'a str),
    /// git-paw rebased it onto this commit.
    Landing(&'a str),
    /// git-paw moved it, such as back to where it was.
    Moved,
    /// `git branch -c` made it, with the log of the branch it copied.
    Copied,
    /// Anything else, such as a merge, a pull, a reset or a cherry-pick.
    Other,
}

/// Reads one line of a branch's log.
pub fn how(why: &str) -> How<'_> {
    let onto = || why.rsplit_once(" onto ").map_or("", |(_, to)| to.trim());
    let ours = why.starts_with("git-paw");
    // A commit's subject can hold the same words.
    let moves = ours || why.starts_with("rebase") || why.starts_with("pull");
    if moves && why.contains(" (finish): ") {
        if ours {
            How::Landing(onto())
        } else {
            How::Rebased(onto())
        }
    } else if ours {
        How::Moved
    } else if why.starts_with("revert:") || why.starts_with("commit: Revert \"") {
        How::Revert
    } else if why.starts_with("commit (amend):") {
        How::Amend
    } else if why.starts_with("commit:") || why.starts_with("commit (initial):") {
        How::Commit
    } else if why.starts_with("Branch: copied ") {
        How::Copied
    } else {
        How::Other
    }
}

/// Whether a line of a branch's log says that work was done on it.
pub fn worked(why: &str) -> bool {
    let made = ["commit", "cherry-pick", "revert", "am:"];
    made.iter().any(|p| why.starts_with(p)) || why.contains(": Merge made by")
}

/// Whether git let go of the first lines of a branch's log: it starts with
/// something that only happens to a branch that is there.
fn shortened(log: &[Step]) -> bool {
    let moves = ["rebase", "reset", "merge", "git-paw"];
    log.first().is_none_or(|s| {
        let made = s.why.starts_with("commit (initial)");
        !made && (worked(&s.why) || moves.iter().any(|m| s.why.starts_with(m)))
    })
}

/// The branch or commit a branch's log says it was made from, or from a commit of.
pub fn made_from(log: &[Step]) -> Option<&str> {
    let from = log.first()?.why.strip_prefix("branch: Created from ")?;
    let end = ["~", "^", "@{"].iter().filter_map(|s| from.find(s)).min();
    Some(&from[..end.unwrap_or(from.len())])
}

/// What [`judge`] goes by.
#[derive(Debug, Clone, Copy)]
pub struct Facts<'a> {
    /// The branch's log, oldest line first.
    pub log: &'a [Step],
    /// Every commit that the tips named here hold and the target lacks, oldest
    /// first.
    pub commits: &'a [Commit],
    /// Its tip.
    pub tip: &'a str,
    /// Its target.
    pub target: &'a str,
    /// The commits that the target has beside or after what it was built on.
    pub has: &'a [Commit],
    /// The tips that landings on it moved it to: what these brought is its own.
    pub brought: &'a [Sha],
    /// The commits its log names that the target has already.
    pub there: &'a [Commit],
    /// What git-paw knows of it.
    pub known: Option<&'a Known>,
    /// The tips that the branch it was made from has or had, and those it is on
    /// that land elsewhere.
    pub parent: &'a [Sha],
    /// Those of them that are still there.
    pub still: &'a [Sha],
    /// The commits that land before it in the same landing, or landed under other
    /// ids.
    pub apart: &'a [Sha],
}

/// What a branch would land.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Own {
    /// All that its target lacks, oldest first, without merge commits.
    pub all: Vec<Sha>,
    /// What of that is its own.
    pub lands: Vec<Sha>,
    /// What isn't, and that no other landing brings.
    pub out: Vec<Sha>,
    /// The commit its own work starts after.
    pub base: Option<Sha>,
    /// Why it isn't certain that the rest was made on it.
    pub asks: Vec<String>,
}

type Ids<'a> = BTreeSet<&'a str>;
type Keys<'a> = BTreeSet<(&'a str, &'a str)>;

/// The commits of `old` that none of `now` stands for, as itself, rebased or
/// amended. One written before that is what an amend changed, and lacks that.
pub fn lost<'a>(
    old: impl IntoIterator<Item = &'a Commit>,
    now: impl IntoIterator<Item = &'a Commit>,
) -> Vec<&'a Commit> {
    let mut old: Vec<&Commit> = old.into_iter().filter(|c| !c.merge()).collect();
    let now: Vec<&Commit> = now.into_iter().collect();
    let before: Keys<'_> = old.iter().map(|c| c.key()).collect();
    let mut has = BTreeMap::new();
    for c in now {
        let at = has.entry(c.by.as_str()).or_insert_with(BTreeMap::new);
        let at: &mut u64 = at.entry(c.subject.as_str()).or_default();
        *at = c.written.max(*at);
    }
    // An amend can change what it says, but not to what another one said.
    let stands = |c: &Commit, says: &str| says == c.subject || !before.contains(&(&c.by, says));
    old.retain(|c| {
        let mut same = has.get(c.by.as_str()).into_iter().flatten();
        !same.any(|(says, at)| stands(c, says) && *at >= c.written)
    });
    old
}

/// The commits a target lacks, by id.
struct Graph<'a>(BTreeMap<&'a str, &'a Commit>);

impl<'a> Graph<'a> {
    fn get(&self, sha: &str) -> Option<&'a Commit> {
        self.0.get(sha).copied()
    }

    /// Adds what `tip` holds to `seen`, and gives what of that was new.
    fn add(&self, tip: &str, seen: &mut Ids<'a>) -> Ids<'a> {
        let (mut new, mut next) = (Ids::new(), vec![tip.to_string()]);
        while let Some(c) = next.pop().map(|sha| self.get(&sha)) {
            if let Some(c) = c.filter(|c| seen.insert(&c.sha)) {
                new.insert(&c.sha);
                next.extend(c.under.iter().cloned());
            }
        }
        new
    }

    /// All that these tips hold.
    fn held<'t>(&self, tips: impl IntoIterator<Item = &'t str>) -> Ids<'a> {
        let mut seen = Ids::new();
        for tip in tips {
            self.add(tip, &mut seen);
        }
        seen
    }

    /// Whether a commit brings work of its own: a merge only joins.
    fn work(&self, sha: &str) -> bool {
        self.get(sha).is_some_and(|c| !c.merge())
    }

    fn among(&self, sha: &str, keys: &Keys<'_>) -> bool {
        self.get(sha).is_some_and(|c| keys.contains(&c.key()))
    }

    /// The commits with these ids.
    fn all<'t>(&self, ids: impl IntoIterator<Item = &'t &'t str>) -> Vec<&'a Commit> {
        ids.into_iter().filter_map(|sha| self.get(sha)).collect()
    }

    /// The commit whose history holds the most of `out` and no other work.
    fn start(&self, out: &Ids<'a>, all: &Ids<'a>) -> (Option<&'a str>, Ids<'a>) {
        // A commit is one of those when it and all under it are.
        let mut mixed: Vec<&str> = Vec::new();
        let mut above: BTreeMap<&str, Vec<&'a str>> = BTreeMap::new();
        for c in all.iter().filter_map(|sha| self.get(sha)) {
            for under in &c.under {
                above.entry(under).or_default().push(&c.sha);
            }
            if !c.merge() && !out.contains(c.sha.as_str()) {
                mixed.push(&c.sha);
            }
        }
        let mut not = Ids::new();
        while let Some(sha) = mixed.pop() {
            if let Some(c) = self.get(sha).filter(|c| not.insert(&c.sha)) {
                mixed.extend(above.get(c.sha.as_str()).into_iter().flatten());
            }
        }
        let clean: Ids<'a> = all.difference(&not).copied().collect();
        let top = |sha: &&&str| {
            let on = above.get(**sha).into_iter().flatten();
            !on.into_iter().any(|x| clean.contains(x))
        };
        let tops = clean.iter().filter(top);
        let held = tops.map(|sha| (*sha, self.held([*sha])));
        let most = held.max_by_key(|(_, held)| held.iter().filter(|x| out.contains(*x)).count());
        most.map_or((None, Ids::new()), |(sha, held)| (Some(sha), held))
    }
}

/// What came in by a line of a branch's log, in words.
fn came_by(why: &str, target: &str) -> String {
    let what = why.split(':').next().unwrap_or(why);
    let starts = |with: &str| what.starts_with(with);
    if let How::Rebased(onto) = how(why) {
        let onto = &onto[..onto.len().min(10)];
        format!("it was rebased onto {onto}, which has work {target} lacks")
    } else if let Some(x) = what.strip_prefix("merge ") {
        let id = x.len() >= 40 && x.bytes().all(|b| b.is_ascii_hexdigit());
        format!("it merged {}", if id { &x[..10] } else { x })
    } else if starts("commit (merge)") {
        "it merged other work".into()
    } else if starts("pull") {
        "it pulled commits in".into()
    } else if starts("cherry-pick") || starts("commit (cherry-pick)") {
        "it copied commits in with `git cherry-pick`".into()
    } else if starts("reset") || starts("branch") {
        "it was moved onto commits made elsewhere".into()
    } else if what.is_empty() {
        "commits came in, and git's log of it doesn't say how".into()
    } else {
        format!("commits came in that weren't made on it (`{what}`)")
    }
}

/// Goes through a branch's log.
struct Walk<'a> {
    facts: Facts<'a>,
    graph: Graph<'a>,
    /// What isn't its own, and stays out.
    theirs: Ids<'a>,
    /// Of that, what the target has or gets by another landing.
    apart: Ids<'a>,
    /// Who made each commit made on it, and when: a rebase and an amend keep that.
    own: Keys<'a>,
    /// Every commit it has had so far.
    seen: Ids<'a>,
    asks: Vec<String>,
}

impl<'a> Walk<'a> {
    fn ask(&mut self, why: String) {
        if !self.asks.contains(&why) {
            self.asks.push(why);
        }
    }

    /// Notes a commit as made on it, which may have landed since.
    fn make(&mut self, at: &str) {
        let there = || self.facts.there.iter().find(|c| c.sha == at);
        let it = self.graph.get(at).or_else(there);
        self.own.extend(it.map(Commit::key));
    }

    /// Whether its log starts on work that neither it nor another landing brings.
    fn begin(&mut self, first: &Step, known: bool) {
        let (at, target) = (&first.at[..first.at.len().min(10)], self.facts.target);
        let holds = self.graph.add(&first.at, &mut self.seen);
        if how(&first.why) == How::Commit {
            // git dropped what was before it, or it is the first there is.
            self.make(&first.at);
        }
        let other = |sha: &&&str| {
            let known = self.theirs.contains(**sha) || self.graph.among(sha, &self.own);
            self.graph.work(sha) && !known
        };
        let other: Vec<_> = holds.iter().filter(other).collect();
        // Rebased together with the one under it, it has these by that one.
        let now = self.graph.held([self.facts.tip]);
        let left = !other.iter().any(|sha| now.contains(**sha));
        let brings = self.facts.has.iter().chain(self.graph.all(&self.apart));
        if !left || !lost(self.graph.all(other), brings).is_empty() {
            let from = made_from(self.facts.log).filter(|f| !known && *f != "HEAD");
            self.ask(match from {
                Some(from) if from == target => {
                    format!("it starts at {at}, which {target} doesn't have any more")
                }
                Some(from) => format!("it was made from {from}, which has work {target} lacks"),
                None => format!("it starts at {at}, which has work {target} lacks"),
            });
        }
    }

    fn step(&mut self, before: &Step, now: &'a Step) {
        let was = before.at.as_str();
        let how = how(&now.why);
        if self.facts.brought.contains(&now.at) {
            let came = self.graph.add(&now.at, &mut self.seen);
            let came = came.iter().filter(|x| !self.theirs.contains(*x));
            let came = self.graph.all(came);
            self.own.extend(came.into_iter().map(Commit::key));
            return;
        }
        if let How::Landing(onto) = how {
            // What git-paw put it on is somebody else's.
            self.theirs.extend(self.graph.held([onto]));
        }
        if matches!(how, How::Landing(_) | How::Moved) {
            self.graph.add(&now.at, &mut self.seen);
            return;
        }
        let made = matches!(how, How::Commit | How::Amend | How::Revert);
        let to = if let How::Rebased(onto) = how {
            onto
        } else {
            &now.at
        };
        // `git rebase --update-refs` of a branch on top of it rebased it too.
        let along = now.why == "rewritten during rebase";
        let ours = |x: &str| made && x == now.at || along && self.graph.among(x, &self.own);
        let mut came = self.graph.add(to, &mut self.seen);
        came.retain(|x| self.graph.work(x) && !self.theirs.contains(x) && !ours(x));
        let new = self.graph.add(&now.at, &mut self.seen);
        if along || matches!(how, How::Rebased(_)) {
            // A squash or a reword there keeps who made a commit and when.
            let mine: BTreeSet<&str> = self.own.iter().map(|(by, _)| *by).collect();
            let new = self.graph.all(&new).into_iter().map(Commit::key);
            let same: Vec<_> = new.filter(|(by, _)| mine.contains(by)).collect();
            self.own.extend(same);
        }
        let old = self.graph.get(was);
        match how {
            How::Copied => self.ask("it is a copy of another branch".into()),
            How::Revert => self.ask("it reverts a commit".into()),
            // What a merge made on it brought was asked about there.
            How::Amend if old.is_some_and(Commit::merge) && worked(&before.why) => {}
            How::Amend if old.is_some_and(|c| c.merge() || !self.own.contains(&c.key())) => {
                self.ask("a commit made elsewhere was amended on it".into());
            }
            _ if made => self.make(&now.at),
            _ => {}
        }
        if !came.is_empty() {
            self.ask(came_by(&now.why, self.facts.target));
        }
        if self.theirs.is_empty() {
            return;
        }
        let has = self.graph.held([now.at.as_str()]);
        let gone = |sha: &&&str| {
            let theirs = self.theirs.contains(**sha) && !self.apart.contains(**sha);
            theirs && !has.contains(**sha)
        };
        let moved_along = matches!(how, How::Rebased(onto) if self.theirs.contains(onto));
        let had = self.graph.held([was]);
        let gone = self.graph.all(had.iter().filter(gone));
        // A rebase may have taken it along under other ids.
        let still = self.facts.has.iter().chain(self.graph.all(&has));
        if !moved_along && !lost(gone, still).is_empty() {
            self.ask("work it was built on was taken off it".into());
        }
    }
}

/// The commits, without merges, that both `tips` and `other` hold.
pub fn held_by(commits: &[Commit], tips: &[Sha], other: &str) -> Vec<Sha> {
    let graph = Graph(commits.iter().map(|c| (c.sha.as_str(), c)).collect());
    let held = graph.held([other]);
    let theirs = graph.held(tips.iter().map(String::as_str));
    let both = commits.iter().filter(|c| {
        let sha = c.sha.as_str();
        !c.merge() && held.contains(sha) && theirs.contains(sha)
    });
    both.map(|c| c.sha.clone()).collect()
}

/// The commits that `tips` hold and `not` doesn't, but for ones a target has.
pub fn between(commits: &[Commit], tips: &[Sha], not: &[Sha]) -> Vec<Sha> {
    let graph = Graph(commits.iter().map(|c| (c.sha.as_str(), c)).collect());
    let held = |of: &[Sha]| graph.held(of.iter().map(String::as_str));
    let left = held(not);
    let all = held(tips).into_iter().filter(|sha| !left.contains(sha));
    all.map(Into::into).collect()
}

/// The step in a branch's log that took the commit `was` out of it for good.
pub fn taken_off<'a>(log: &'a [Step], commits: &[Commit], was: &str) -> Option<How<'a>> {
    let graph = Graph(commits.iter().map(|c| (c.sha.as_str(), c)).collect());
    let had = |s: &Step| graph.held([s.at.as_str()]).contains(was);
    let last = log.iter().rposition(had)?;
    log.get(last + 1).map(|s| how(&s.why))
}

/// What a branch would land, and why that may not all have been made on it.
pub fn judge(facts: Facts<'_>) -> Own {
    let by_id = facts.commits.iter().map(|c| (c.sha.as_str(), c));
    let graph = Graph(by_id.collect());
    let ids = |list: &'_ [Sha]| graph.held(list.iter().map(String::as_str));
    let apart: Ids<'_> = facts.apart.iter().map(String::as_str).collect();
    let known = facts.known;
    let under = graph.held(known.and_then(|k| k.base.as_deref()));
    let mut theirs: Ids<'_> = under.union(&apart).copied().collect();
    theirs.extend(ids(facts.parent));
    let before = graph.held(known.map(|k| k.tip.as_str()));
    let own = before.difference(&under).filter_map(|sha| graph.get(sha));
    let mut w = Walk {
        own: own.map(Commit::key).collect(),
        seen: before,
        asks: Vec::new(),
        facts,
        graph,
        theirs,
        apart,
    };
    let since = known.and_then(|k| k.line(facts.log));
    let steps = &facts.log[since.unwrap_or(0)..];
    match steps.first() {
        Some(first) if since.is_none() => w.begin(first, known.is_some()),
        None if known.is_none_or(|k| k.tip != facts.tip) => w.ask("git has no log of it".into()),
        _ => {}
    }
    for two in steps.windows(2) {
        w.step(&two[0], &two[1]);
    }
    if steps.last().is_some_and(|s| s.at != facts.tip) {
        w.ask("git's log of it ends somewhere else than the branch".into());
    }
    let mut all = w.graph.held([facts.tip]);
    // What was made on it is its own, also when the other branch took it in,
    // until that landed.
    let own: Ids<'_> = all
        .iter()
        .copied()
        .filter(|sha| w.graph.among(sha, &w.own))
        .collect();
    w.theirs
        .retain(|sha| !own.contains(sha) || w.apart.contains(sha));
    let (base, held) = w.graph.start(&w.theirs, &all);
    all.retain(|sha| w.graph.work(sha));
    let out: Ids<'_> = all.intersection(&w.theirs).copied().collect();
    let mut base = base.filter(|_| !out.is_empty());
    let strange = all.difference(&out).filter(|sha| !own.contains(*sha));
    let strange: Vec<_> = strange.collect();
    if !strange.is_empty() && w.asks.is_empty() {
        let on: Keys<'_> = w.graph.all(&w.theirs).iter().map(|c| c.key()).collect();
        w.ask(if strange.iter().all(|sha| w.graph.among(sha, &on)) {
            "a rebase gave it its own copies of work it was built on".into()
        } else {
            let n = strange.len();
            format!("git's log of it doesn't show where {n} of its commits were made")
        });
    }
    if let Some(from) = known.and_then(|k| k.from.as_deref()) {
        // What nobody has any more may be what this one needs.
        let now = w.graph.held(facts.still.iter().map(String::as_str));
        let mut now = w.graph.all(now.union(&w.apart));
        now.extend(facts.has);
        let on = w.graph.held(facts.parent.iter().map(String::as_str));
        let on = w
            .graph
            .all(out.iter().filter(|x| under.contains(*x) || on.contains(*x)));
        if !lost(on, now).is_empty() {
            base = None;
            w.ask(format!(
                "it was made on commits that {from} doesn't have any more"
            ));
        }
    }
    if out
        .iter()
        .any(|sha| !held.contains(sha) && !w.apart.contains(sha))
    {
        w.ask(MIXED.into());
    }
    let list = |of: &Ids<'_>| {
        let has = facts.commits.iter().filter(|c| of.contains(c.sha.as_str()));
        has.map(|c| c.sha.clone()).collect()
    };
    Own {
        lands: list(&all.difference(&out).copied().collect()),
        out: list(&out.difference(&w.apart).copied().collect()),
        all: list(&all),
        base: base.map(Into::into),
        asks: w.asks,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Commits as `id parent parent`, each made by whoever its first letter
    /// says, unless `=x` gives another commit it is a rewrite of.
    fn commits(list: &[&str]) -> Vec<Commit> {
        let one = |c: &&str| {
            let mut parts = c.split(' ');
            let id = parts.next().unwrap();
            let (sha, of) = id.split_once('=').unwrap_or((id, id));
            Commit {
                sha: sha.into(),
                under: parts.map(Into::into).collect(),
                by: of.into(),
                ..Commit::default()
            }
        };
        list.iter().map(one).collect()
    }

    fn log(list: &[(&str, &str)]) -> Vec<Step> {
        let one = |(at, why): &(&str, &str)| Step {
            at: (*at).into(),
            why: (*why).into(),
        };
        list.iter().map(one).collect()
    }

    fn known(base: &str, from: &str, tip: &str) -> Known {
        Known {
            base: Some(base.into()).filter(|b: &String| !b.is_empty()),
            from: Some(from.into()).filter(|b: &String| !b.is_empty()),
            tip: tip.into(),
            ..Known::default()
        }
    }

    /// Judges a branch at the end of its log.
    fn of(
        all: &[&str],
        steps: &[(&str, &str)],
        known: Option<&Known>,
        more: (&[&str], &[&str], &[&str]),
    ) -> Own {
        let ids = |l: &[&str]| l.iter().map(ToString::to_string).collect::<Vec<_>>();
        let (parent, apart, has) = (ids(more.0), ids(more.1), ids(more.2));
        let apart = between(&commits(all), &apart, &[]);
        judge(Facts {
            log: &log(steps),
            commits: &commits(all),
            tip: steps.last().map_or("", |s| s.0),
            target: "main",
            has: &commits(&has.iter().map(String::as_str).collect::<Vec<_>>()),
            brought: &[],
            there: &[],
            known,
            parent: &parent,
            still: &parent[..parent.len().min(1)],
            apart: &apart,
        })
    }

    const NONE: (&[&str], &[&str], &[&str]) = (&[], &[], &[]);
    const MADE: (&str, &str) = ("m1", "branch: Created from main");

    #[test]
    fn work_made_on_a_branch_from_the_target_needs_no_question() {
        // Commits, `main` merged in, an amend, a rebase onto a newer `main`, and
        // two of them made one.
        let all = [
            "b1 m1", "b2 b1", "M b2 m2", "b3 M", "b4=b3 M", "c1=b1 m3", "c2=b2 c1", "c4=b3 c2",
            "d1=b1 m3",
        ];
        let steps = [
            MADE,
            ("b1", "commit: one"),
            ("b2", "commit: two onto the other (finish): "),
            ("M", "merge main: Merge made by the 'ort' strategy."),
            ("b3", "commit: three"),
            ("b4", "commit (amend): three"),
            ("c4", "rebase (finish): refs/heads/feat/b onto m3"),
        ];
        let o = of(&all, &steps, None, NONE);
        assert_eq!((o.asks.len(), o.base, o.out.len()), (0, None, 0));
        assert_eq!(o.all, ["c1", "c2", "c4"]);
        let mut more = steps.to_vec();
        more.push(("d1", "rebase (finish): refs/heads/feat/b onto m3"));
        assert!(of(&all, &more, None, NONE).asks.is_empty());
        more.extend([("b1", "reset: moving to b1"), ("d1", "reset: moving to d1")]);
        assert!(
            of(&all, &more, None, NONE).asks.is_empty(),
            "back and forth"
        );
    }

    #[test]
    fn whatever_else_came_in_is_asked_about() {
        let all = [
            "s1 m1", "b1 m1", "M b1 s1", "p1=s1 b1", "b2 s1", "b3 m1", "r1=b1 s1", "s2=s1 m1",
        ];
        let after = |more: &[(&str, &str)]| {
            let steps: Vec<_> = [MADE, ("b1", "commit: one")]
                .iter()
                .chain(more)
                .copied()
                .collect();
            of(&all, &steps, None, NONE).asks.join("; ")
        };
        for (more, why) in [
            (
                vec![("M", "merge staging: Merge made by the 'ort' strategy.")],
                "it merged staging",
            ),
            (
                vec![("M", "commit (merge): Merge staging")],
                "it merged other work",
            ),
            (
                vec![("M", "pull: Merge made by the 'ort' strategy.")],
                "it pulled commits in",
            ),
            (
                vec![("p1", "cherry-pick: s")],
                "it copied commits in with `git cherry-pick`",
            ),
            (
                vec![("r1", "rebase (finish): refs/heads/b onto s1")],
                "it was rebased onto s1, which has work main lacks",
            ),
            (
                vec![("s1", "reset: moving to staging")],
                "it was moved onto commits made elsewhere",
            ),
            (vec![("p1", "revert: Revert \"x\"")], "it reverts a commit"),
            (
                vec![("p1", "some tool")],
                "commits came in that weren't made on it (`some tool`)",
            ),
            // Gone again, but it may be in what was committed since.
            (
                vec![
                    ("M", "merge staging: Fast-forward"),
                    ("m1", "reset: moving to m1"),
                    ("b3", "commit: all"),
                ],
                "it merged staging",
            ),
        ] {
            assert!(after(&more).starts_with(why), "{more:?}: {}", after(&more));
        }
        let amended = after(&[("s1", "reset: moving to s1"), ("s2", "commit (amend): s")]);
        assert!(
            amended.contains("a commit made elsewhere was amended on it"),
            "{amended}"
        );
    }

    #[test]
    fn a_log_that_doesnt_tell_is_asked_about() {
        let all = ["a1 m1", "b1 a1", "b2 b1", "c1 m1"];
        let asks = |steps: &[(&str, &str)]| of(&all, steps, None, NONE).asks.join("; ");
        let end = ("b2", "commit: two");
        assert_eq!(
            asks(&[
                ("a1", "branch: Created from feat/a"),
                ("b1", "commit: one"),
                end
            ]),
            "it was made from feat/a, which has work main lacks"
        );
        assert_eq!(
            asks(&[("a1", "branch: Created from HEAD")]),
            "it starts at a1, which has work main lacks"
        );
        // Git threw the older lines away.
        assert_eq!(
            asks(&[("b1", "commit: one"), end]),
            "it starts at b1, which has work main lacks"
        );
        let copied = ("c1", "Branch: copied refs/heads/x to refs/heads/y");
        assert_eq!(
            asks(&[MADE, ("c1", "commit: one"), copied]),
            "it is a copy of another branch"
        );
        assert_eq!(of(&all, &[], None, NONE).asks, ["git has no log of it"]);
        // A branch moved by something that writes no log.
        let mut f = log(&[MADE, ("m2", "merge main: Fast-forward")]);
        f.pop();
        let facts = Facts {
            log: &f,
            commits: &commits(&all),
            tip: "b2",
            target: "main",
            has: &[],
            brought: &[],
            there: &[],
            known: None,
            parent: &[],
            still: &[],
            apart: &[],
        };
        assert_eq!(
            judge(facts).asks,
            ["git's log of it ends somewhere else than the branch"]
        );
    }

    #[test]
    fn a_child_git_paw_made_lands_only_its_own_commits() {
        let all = [
            "a1 m1", "b1 a1", "b2 b1", "a2 a1", "c1=b1 a2", "c2=b2 c1", "z1=a1 m1", "d1=b1 m1",
            "s1 m1",
        ];
        let from_a = known("a1", "feat/a", "a1");
        let start = [
            ("a1", "branch: Created from a1"),
            ("b1", "commit: one"),
            ("b2", "commit: two"),
        ];
        let on = |steps: &[(&str, &str)], parent: &[&str], apart: &[&str], has: &[&str]| {
            of(&all, steps, Some(&from_a), (parent, apart, has))
        };
        let o = on(&start, &["a1"], &[], &[]);
        assert_eq!(
            (o.out, o.base.as_deref(), o.asks.len()),
            (vec!["a1".into()], Some("a1"), 0)
        );
        // Moved along with a parent that went on.
        let along = [
            &start[..],
            &[("c2", "rebase (finish): refs/heads/b onto a2")],
        ]
        .concat();
        let o = on(&along, &["a2"], &[], &[]);
        assert_eq!(
            (o.out, o.base.as_deref(), o.asks.len()),
            (vec!["a1".into(), "a2".into()], Some("a2"), 0)
        );
        // The parent amended its commit, or `main` has it under another id.
        assert!(on(&start, &["z1", "a1"], &[], &[]).asks.is_empty());
        assert!(on(&start, &[], &[], &["a1"]).asks.is_empty());
        assert!(on(&start, &["m1"], &["a1"], &[]).asks.is_empty());
        let gone = "it was made on commits that feat/a doesn't have any more";
        assert_eq!(on(&start, &["m1", "a1"], &[], &[]).asks, [gone]);
        // Taken off it by hand: it may hold that work in a commit of its own.
        let off = [
            &start[..],
            &[("d1", "rebase (finish): refs/heads/b onto m1")],
        ]
        .concat();
        assert_eq!(
            on(&off, &["a1"], &[], &[]).asks,
            ["work it was built on was taken off it"]
        );
        assert!(
            on(&off, &["a1"], &[], &["a1"]).asks.is_empty(),
            "main has it"
        );
        // A name used again tells nothing of the new branch.
        let again = on(&[("s1", "branch: Created from staging")], &["a1"], &[], &[]);
        assert_eq!(again.asks, ["it starts at s1, which has work main lacks"]);
    }

    #[test]
    fn a_reset_to_where_it_started_hides_nothing_that_came_in() {
        // `git reset --soft main` keeps the files of the merge.
        let all = ["s1 m1", "b1 m1", "M b1 s1", "c1 m1"];
        let steps = [
            MADE,
            ("b1", "commit: one"),
            ("M", "merge staging: Merge made"),
            ("m1", "reset: moving to main"),
            ("c1", "commit: all"),
        ];
        let start = Known {
            nth: 1,
            ..known("m1", "main", "m1")
        };
        let o = of(&all, &steps, Some(&start), NONE);
        assert_eq!(o.asks, ["it merged staging"]);
        let without = [&steps[..2], &steps[3..]].concat();
        assert!(of(&all, &without, Some(&start), NONE).asks.is_empty());
        // Said after the reset, the answer is about all that came before.
        let said = known("", "", "m1").now(&log(&steps[..4]));
        assert_eq!(said.nth, 2);
        assert!(of(&all, &steps, Some(&said), NONE).asks.is_empty());
    }

    #[test]
    fn a_child_put_on_the_targets_copy_of_its_parent_needs_no_question() {
        // The parent was rebased and landed as z1, and the child put on that.
        let all = ["a1 m1", "b1 a1", "c1=b1 z1"];
        let steps = [
            ("a1", "branch: Created from feat/a"),
            ("b1", "commit: one"),
            ("c1", "rebase (finish): refs/heads/b onto z1"),
        ];
        let from_a = known("a1", "feat/a", "a1");
        let o = of(
            &all,
            &steps,
            Some(&from_a),
            (&["z1", "a1"], &[], &["z1=a1 m2"]),
        );
        assert_eq!((o.asks.len(), o.lands), (0, vec!["c1".to_string()]));
        // Made by hand, and moved together with the one that lands before it.
        let all = ["a1 m1", "b1 a1", "z1=a1 m2", "c1=b1 z1"];
        let along = [steps[0], steps[1], ("c1", "rewritten during rebase")];
        let o = of(&all, &along, None, (&[], &["z1"], &[]));
        assert_eq!((o.asks.len(), o.lands), (0, vec!["c1".to_string()]));
        // Not when it still has the old copy.
        let o = of(&all, &along[..2], None, (&[], &["z1"], &[]));
        assert_eq!(
            o.asks,
            ["it was made from feat/a, which has work main lacks"]
        );
    }

    #[test]
    fn a_parent_that_took_its_child_in_leaves_the_childs_work_its_own() {
        let all = ["a1 m1", "b1 a1", "A a1 b1", "b2 b1"];
        let steps = [
            ("a1", "branch: Created from a1"),
            ("b1", "commit: one"),
            ("b2", "commit: two"),
        ];
        let o = of(
            &all,
            &steps,
            Some(&known("a1", "feat/a", "a1")),
            (&["A", "a1"], &[], &[]),
        );
        assert_eq!((o.out, o.asks.len()), (vec!["a1".to_string()], 0));
    }

    #[test]
    fn an_answer_holds_until_something_else_comes_in() {
        let all = [
            "s1 m1", "b1 m1", "M b1 s1", "b2 M", "t1 m1", "N b2 t1", "x1=s1 m2", "x2=b1 x1",
            "x3=b2 x2",
        ];
        let steps = [
            MADE,
            ("b1", "commit: one"),
            ("M", "merge staging: Merge made"),
            ("b2", "commit: two"),
        ];
        assert_eq!(of(&all, &steps, None, NONE).asks.len(), 1);
        let yes = known("", "", "M");
        let o = of(&all, &steps, Some(&yes), NONE);
        assert_eq!((o.asks.len(), o.base, o.all.len()), (0, None, 3));
        let rebased = [
            &steps[..],
            &[("x3", "rebase (finish): refs/heads/b onto m2")],
        ]
        .concat();
        assert!(of(&all, &rebased, Some(&yes), NONE).asks.is_empty());
        let more = [&steps[..], &[("N", "merge t: Merge made")]].concat();
        assert_eq!(of(&all, &more, Some(&yes), NONE).asks, ["it merged t"]);
        // Only a part of it, the rest stays out.
        let part = known("s1", "", "M");
        let o = of(&all, &steps, Some(&part), NONE);
        assert_eq!(
            (o.asks.len(), o.out, o.base.as_deref()),
            (0, vec!["s1".into()], Some("s1"))
        );
        // Not what a rebase copied of it since.
        assert_eq!(of(&all, &rebased, Some(&part), NONE).asks.len(), 1);
    }

    #[test]
    fn what_git_paw_put_a_branch_on_stays_out_elsewhere() {
        let all = ["b1 m1", "s1 m1", "c1=b1 s1", "c2 c1"];
        let steps = [
            MADE,
            ("b1", "commit: one"),
            ("c1", "git-paw rebase (finish): refs/heads/b onto s1"),
            ("c2", "commit: more"),
        ];
        let o = of(&all, &steps, None, NONE);
        assert_eq!(
            (o.asks.len(), o.out, o.base.as_deref()),
            (0, vec!["s1".into()], Some("s1"))
        );
        let back = [&steps[..3], &[("b1", "git-paw: moved")]].concat();
        let o = of(&all, &back, None, NONE);
        assert_eq!((o.asks.len(), o.all), (0, vec!["b1".into()]));
        // Moved to the remote's newer copy, it has what others made.
        let moved = [&steps[..2], &[("s1", "git-paw: moved")]].concat();
        assert_eq!(of(&all, &moved, None, NONE).asks.len(), 1);
    }

    #[test]
    fn work_that_lands_on_its_own_first_needs_no_question() {
        // Built on `feat/a` and `feat/c`, merged in, which land before it.
        let all = [
            "a1 m1", "c1 m1", "b1 a1", "M b1 c1", "b2 M", "K a1 c1", "b3 K",
        ];
        let steps = [
            ("a1", "branch: Created from feat/a"),
            ("b1", "commit: one"),
            ("M", "merge feat/c: Merge made"),
            ("b2", "commit: two"),
        ];
        assert_eq!(of(&all, &steps, None, NONE).asks.len(), 2);
        let o = of(&all, &steps, None, (&[], &["a1", "c1"], &[]));
        assert_eq!((o.asks.len(), o.out.len(), o.lands.len()), (0, 0, 2));
        // Both under one merge: that is where its own work starts.
        let steps = [("K", "branch: Created from both"), ("b3", "commit: three")];
        let o = of(&all, &steps, None, (&[], &["a1", "c1"], &[]));
        assert_eq!((o.asks.len(), o.base.as_deref()), (0, Some("K")));
        // Mixed with its own and not landing, no commit keeps it all out.
        let steps = [
            ("a1", "branch: Created from a1"),
            ("b1", "commit: one"),
            ("M", "merge feat/a: Merge made"),
            ("b2", "commit: two"),
        ];
        let o = of(
            &all,
            &steps,
            Some(&known("a1", "feat/a", "a1")),
            (&["c1", "a1"], &[], &["a1"]),
        );
        assert_eq!(o.asks, ["the work it was built on is mixed with its own"]);
    }

    #[test]
    fn two_commits_of_one_second_are_two() {
        let one = |sha: &str, subject: &str| Commit {
            sha: sha.into(),
            by: "ada 1700000000".into(),
            subject: subject.into(),
            ..Commit::default()
        };
        let (first, second) = (one("a1", "first"), one("a2", "second"));
        assert_eq!(lost([&first, &second], [&first]), [&second]);
        let reworded = one("a3", "second, better");
        assert!(lost([&second], [&reworded]).is_empty());
    }
}
