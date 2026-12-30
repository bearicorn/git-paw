//! The landing planner: stacks, the order, each branch's target, and what
//! host mode does with a branch given its request and remote copy.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use super::forecast::Standing;
use super::requests::{Pick, Request, State};
use crate::error::Exit;
use crate::ports::Sha;

/// A branch `land` may take.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cand {
    /// Its name.
    pub name: String,
    /// Commits it has that the base lacks.
    pub ahead: usize,
    /// Its place in the names given, when named.
    pub named: Option<usize>,
}

/// Each branch's parent: the nearest other branch that it is built on and that
/// is ahead of the base, so never one under another of them, however far that
/// one went on since. `contains(x, y)` says whether y is built on x.
pub fn parents(cands: &[Cand], contains: &dyn Fn(&str, &str) -> bool) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for y in cands {
        let on = |x: &str, y: &str| contains(x, y) && !contains(y, x);
        let mut below: Vec<&Cand> = (cands.iter())
            .filter(|x| x.name != y.name && x.ahead > 0 && on(&x.name, &y.name))
            .collect();
        let all = below.clone();
        below.retain(|x| !all.iter().any(|z| on(&x.name, &z.name)));
        let best = below
            .into_iter()
            .max_by(|a, b| a.ahead.cmp(&b.ahead).then_with(|| b.name.cmp(&a.name)));
        if let Some(x) = best {
            out.insert(y.name.clone(), x.name.clone());
        }
    }
    out
}

/// The landing order. Named branches keep the order named; the rest go
/// without a conflict with their target first, then by fewer collisions,
/// fewer conflicting paths and name. Either way a branch follows every one it
/// is built on, `under`.
pub fn order(
    cands: &[Cand],
    under: &BTreeMap<String, Vec<String>>,
    standing: &BTreeMap<String, Standing>,
) -> Vec<String> {
    let mut list: Vec<&Cand> = cands.iter().collect();
    let none = Standing::default();
    list.sort_by(|a, b| match (a.named, b.named) {
        (Some(x), Some(y)) => x.cmp(&y),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => {
            let (sa, sb) = (
                standing.get(&a.name).unwrap_or(&none),
                standing.get(&b.name).unwrap_or(&none),
            );
            (
                !sa.target_conflicts.is_empty(),
                sa.collides_with.len(),
                sa.conflict_paths,
                &a.name,
            )
                .cmp(&(
                    !sb.target_conflicts.is_empty(),
                    sb.collides_with.len(),
                    sb.conflict_paths,
                    &b.name,
                ))
        }
    });
    let in_set: BTreeSet<&str> = cands.iter().map(|c| c.name.as_str()).collect();
    let mut done: Vec<String> = Vec::new();
    let mut waiting: Vec<&str> = Vec::new();
    for c in list {
        waiting.push(&c.name);
        // Emit everything whose parents are out or done, as often as that frees more.
        loop {
            let ready = waiting.iter().position(|w| {
                let mut below = under.get(*w).into_iter().flatten();
                below.all(|p| !in_set.contains(p.as_str()) || done.contains(p))
            });
            let Some(i) = ready else { break };
            done.push(waiting.remove(i).to_string());
        }
    }
    done.extend(waiting.into_iter().map(str::to_string));
    done
}

/// For each branch, the earlier branch in `order` it collides with first:
/// it needs a restack once that one merges.
pub fn restack_marks(
    order: &[String],
    standing: &BTreeMap<String, Standing>,
) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for (i, b) in order.iter().enumerate() {
        let Some(s) = standing.get(b) else { continue };
        if let Some(earlier) = order[..i].iter().find(|e| s.collides_with.contains(e)) {
            out.insert(b.clone(), earlier.clone());
        }
    }
    out
}

/// Where a branch lands and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Target {
    /// The branch it lands on.
    pub branch: String,
    /// Why, for the plan.
    pub why: String,
}

/// Whether `--into` moves a branch whose own target is `kind_target`: the one
/// branch a landing is about always, and with several only those that would
/// land on the base.
pub fn into_moves(kind_target: &str, base: &str, alone: bool) -> bool {
    alone || kind_target == base
}

/// A branch's target: in host mode a stacked branch's request targets its
/// parent; `--into`, where it applies, replaces the target of a branch that
/// isn't stacked.
pub fn target(
    kind: Option<&str>,
    kind_target: &str,
    parent: Option<&str>,
    into: Option<&str>,
    host: bool,
) -> Target {
    if let (Some(p), true) = (parent, host) {
        return Target {
            branch: p.to_string(),
            why: format!("stacked on {p}"),
        };
    }
    if let Some(i) = into {
        return Target {
            branch: i.to_string(),
            why: "--into".to_string(),
        };
    }
    let why = match (kind, parent) {
        (_, Some(p)) => format!("stacked on {p}, which lands first"),
        (Some(k), None) => format!("type {k}"),
        (None, None) => "matches no branch type: the default branch".to_string(),
    };
    Target {
        branch: kind_target.to_string(),
        why,
    }
}

/// What tells whether a branch has landed.
#[derive(Debug, Clone, Copy, Default)]
pub struct LandedFacts {
    /// git-paw recorded this very tip as landed.
    pub recorded: bool,
    /// Whether its request merged with nothing committed since; `None` when
    /// it has no request.
    pub request: Option<bool>,
    /// Its tip is in its target's history. A squash merge leaves it out.
    pub in_target: bool,
    /// Commits were made on it: without any, being in the target only says
    /// that it starts there.
    pub worked_on: bool,
}

/// Whether all of a branch has landed. Everything that takes a branch or its
/// worktree away goes by this.
pub fn has_landed(f: &LandedFacts) -> bool {
    f.recorded || f.request.unwrap_or(f.in_target && f.worked_on)
}

/// What tells whose branch it is.
#[derive(Debug, Clone, Copy, Default)]
pub struct OwnFacts<'a> {
    /// Who opened its request, when git-paw didn't and the host says.
    pub opener: Option<&'a str>,
    /// The person's logins on the host, as far as known.
    pub me: &'a [String],
    /// git-paw made the branch, was the first to push it, or opened its
    /// request.
    pub ours: bool,
    /// It follows a copy of the same name on the remote.
    pub follows_copy: bool,
}

/// Why a branch is someone else's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Theirs<'a> {
    /// They opened its request.
    Opened(&'a str),
    /// It was on the remote before git-paw had anything to do with it.
    Pushed,
}

/// Whether a branch is someone else's as far as git-paw knows, so only naming
/// it lands it. Without a login to compare, who opened a request says nothing.
pub fn not_ours<'a>(f: &OwnFacts<'a>) -> Option<Theirs<'a>> {
    match f.opener {
        Some(who) if f.me.iter().any(|m| m == who) => None,
        Some(who) if !f.me.is_empty() => Some(Theirs::Opened(who)),
        _ => (f.follows_copy && !f.ours).then_some(Theirs::Pushed),
    }
}

/// What host mode knows about one branch before it acts.
#[derive(Debug, Clone, Default)]
pub struct HostFacts {
    /// The request picked from `state`.
    pub pick: Option<Pick>,
    /// The tips git-paw pushed for this branch, oldest first.
    pub pushed: Vec<Sha>,
    /// It has not been pushed since it last landed, or ever.
    pub fresh: bool,
    /// The local tip.
    pub local: Sha,
    /// The remote copy's tip, if there is one.
    pub remote: Option<Sha>,
    /// The commit under the merges of the target its host put on top of the
    /// remote copy ("update branch"); the remote tip itself without any.
    pub remote_under: Option<Sha>,
    /// The remote copy is in the local branch's history.
    pub remote_behind_local: bool,
    /// The local branch has nothing of its own: `remote_under` holds it all
    /// and more.
    pub local_behind_remote: bool,
    /// Commits git-paw pushed that someone took out of the remote copy since,
    /// and that the local branch still has.
    pub taken_out: usize,
    /// Commits in the remote copy that the local branch lacks.
    pub lacking: usize,
    /// The local branch already holds its target's remote tip.
    pub has_target: bool,
    /// Its parent's request merged since it was stacked.
    pub parent_merged: bool,
    /// Its parent's tip moved since it was stacked.
    pub parent_moved: bool,
    /// Commits it gained since what its request merged.
    pub since_merge: usize,
    /// Named on the command line.
    pub named: bool,
    /// `--rewrite-remote` was given.
    pub rewrite_remote: bool,
}

/// What host mode does with one branch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum HostAction {
    /// Its request merged: record it as landed.
    Landed {
        /// The merged request.
        request: Option<String>,
        /// Commits since, which need a request of their own.
        since: usize,
    },
    /// Hold it, saying why and what to do.
    Hold {
        /// Why, and the way on.
        reason: String,
    },
    /// Someone pushed commits to the remote copy, and the local branch has
    /// none of its own: take them first, then decide again.
    FastForward {
        /// The commit to move to.
        to: Sha,
    },
    /// Both the remote copy and the local branch have commits the other
    /// lacks: only the person can put those together.
    Diverged {
        /// Commits the local branch lacks.
        commits: usize,
    },
    /// Nothing to do: its request is open and up to date.
    Nothing {
        /// What the request is waiting on.
        reason: String,
    },
    /// Push it; rebase first when `rebase`; force when it rewrites a pushed
    /// copy.
    Push {
        /// Rebase onto the target first.
        rebase: bool,
        /// The lease: the remote tip the push may replace.
        lease: Option<Sha>,
        /// It rewrites a copy the person pushed and needs their yes.
        rewrites_theirs: bool,
        /// Open a request after pushing.
        open: bool,
        /// It drops the merge of the target the host added.
        drops_merge: bool,
    },
}

/// What an open request waits on.
fn waits_on(r: &Request) -> String {
    match (&r.checks, &r.review) {
        (Some(c), _) if c == "failing" => format!("checks failing: {}", r.failing.join(", ")),
        (_, Some(rv)) if rv == "changes" => "changes requested".to_string(),
        (Some(c), _) => format!("open, checks {c}"),
        _ => "open".to_string(),
    }
}

/// Decides host mode's step for one branch.
pub fn host_action(f: &HostFacts) -> HostAction {
    let hold = |reason: String| HostAction::Hold { reason };
    let request = match &f.pick {
        Some(Pick::Gone(id)) => {
            return hold(format!(
                "request {id}, which git-paw recorded, is gone from the host: check it there, or `git paw clean <branch>` to stop following the branch"
            ));
        }
        Some(Pick::Several(list)) => {
            let ids: Vec<String> = list.iter().map(Request::label).collect();
            return hold(format!(
                "open requests on the host that git-paw can't match to this branch: {}; close the extra ones, or take in the remote copy's commits first if one is this branch's, then land again",
                ids.join(", ")
            ));
        }
        Some(Pick::One(r, _)) => Some(r),
        Some(Pick::None) | None => None,
    };
    match request.map(|r| (r, r.state)) {
        Some((r, State::Merged)) => {
            return HostAction::Landed {
                request: r.id.clone(),
                since: f.since_merge,
            };
        }
        Some((r, State::Closed)) => {
            return hold(format!(
                "request {} was closed: reopen it on the host, or give it up with `git paw clean <branch>`",
                r.label()
            ));
        }
        _ => {}
    }
    let under = f.remote_under.as_ref().or(f.remote.as_ref());
    let host_merged = f.remote.is_some() && under != f.remote.as_ref();
    let remote_is_ours = [f.remote.as_ref(), under]
        .iter()
        .flatten()
        .any(|sha| f.pushed.contains(sha));
    // Commits someone else put on the remote copy are never overwritten,
    // whoever pushed it first and whatever was allowed.
    if !remote_is_ours && let Some(to) = under.filter(|u| **u != f.local) {
        if f.local_behind_remote {
            return HostAction::FastForward { to: to.clone() };
        }
        if f.lacking > 0 {
            return HostAction::Diverged { commits: f.lacking };
        }
    }
    if f.taken_out > 0 && !f.rewrite_remote {
        return hold(format!(
            "its remote copy no longer has {} commit(s) git-paw pushed, which landing would put back: take them out of the local branch too, or land it with --rewrite-remote",
            f.taken_out
        ));
    }
    let conflicting = request.is_some_and(|r| r.conflicting == Some(true));
    let same = f.remote.as_ref() == Some(&f.local);
    let in_sync = same || under == Some(&f.local);
    let rebase = f.parent_merged
        || f.parent_moved
        || conflicting
        || ((f.fresh || f.named) && !f.has_target)
        // New commits can't be pushed over a host's merge the branch lacks,
        // only without it.
        || (host_merged && !in_sync && !f.remote_behind_local);
    if let Some(r) = request.filter(|_| !rebase && in_sync) {
        return HostAction::Nothing {
            reason: waits_on(r),
        };
    }
    // A rebase replaces the remote copy's commits; so does a push of a tip
    // that doesn't contain it.
    let rewrites = f.remote.is_some() && (rebase || !(f.remote_behind_local || same));
    HostAction::Push {
        rebase,
        lease: if rewrites { f.remote.clone() } else { None },
        rewrites_theirs: rewrites && !remote_is_ours && !f.rewrite_remote,
        open: request.is_none(),
        drops_merge: rewrites && host_merged,
    }
}

/// The exit code of a landing from how each branch ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ending {
    /// Landed, pushed, or up to date.
    Done,
    /// Waiting for its parent's request to merge.
    WaitingOnParent,
    /// Held, or refused for this branch.
    Held,
    /// Skipped because its worktree looks in use.
    InUse,
    /// Skipped at a no to its `--rewrite-remote` prompt.
    Declined,
}

/// The exit code of a whole landing. A bare one attempted nothing when every
/// branch was in use. Any hold or skip stops it short, and so does a `stuck`
/// branch: one the person named that this landing couldn't take.
pub fn exit_for(endings: &[Ending], bare: bool, stuck: bool) -> Exit {
    if bare && !endings.is_empty() && endings.iter().all(|e| *e == Ending::InUse) {
        return Exit::NotAttempted;
    }
    let short = |e: &Ending| matches!(e, Ending::Held | Ending::InUse | Ending::Declined);
    if stuck || endings.iter().any(short) {
        return Exit::StoppedShort;
    }
    Exit::Done
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::requests::Request;

    fn c(name: &str, ahead: usize, named: Option<usize>) -> Cand {
        Cand {
            name: name.into(),
            ahead,
            named,
        }
    }

    #[test]
    fn the_parent_is_the_nearest_branch_in_history() {
        // a <- b <- c: c's history holds a and b; b is nearer.
        let hist: &[(&str, &str)] = &[("a", "b"), ("a", "c"), ("b", "c")];
        let contains = |x: &str, y: &str| hist.contains(&(x, y));
        let p = parents(
            &[c("a", 1, None), c("b", 2, None), c("c", 3, None)],
            &contains,
        );
        assert_eq!(p.get("c").map(String::as_str), Some("b"));
        assert_eq!(p.get("b").map(String::as_str), Some("a"));
        assert!(!p.contains_key("a"));
    }

    #[test]
    fn landed_means_all_of_it_and_never_a_branch_that_only_starts_there() {
        let none = LandedFacts::default();
        let there = LandedFacts {
            in_target: true,
            ..none
        };
        let worked = LandedFacts {
            worked_on: true,
            ..there
        };
        assert!(!has_landed(&none));
        assert!(!has_landed(&there), "a new branch at the target's tip");
        assert!(has_landed(&worked));
        assert!(has_landed(&LandedFacts {
            recorded: true,
            ..none
        }));
        // With a request, the request decides: open, or merged without the
        // commits made since.
        let asked = |merged| LandedFacts {
            request: Some(merged),
            ..worked
        };
        assert!(has_landed(&asked(true)) && !has_landed(&asked(false)));
    }

    #[test]
    fn a_parent_is_never_one_under_another_however_far_that_went_on() {
        let contains = |x: &str, y: &str| x < y;
        let cands = [c("a", 9, None), c("b", 2, None), c("c", 3, None)];
        assert_eq!(parents(&cands, &contains)["c"], "b");
    }

    #[test]
    fn same_tips_are_not_stacked() {
        let contains = |_: &str, _: &str| true;
        assert!(parents(&[c("a", 1, None), c("b", 1, None)], &contains).is_empty());
    }

    fn st(target: bool, collides: &[&str], paths: usize) -> Standing {
        Standing {
            target_conflicts: if target { vec!["x".into()] } else { vec![] },
            collides_with: collides.iter().map(|s| (*s).to_string()).collect(),
            conflict_paths: paths,
            ..Standing::default()
        }
    }

    #[test]
    fn bare_order_puts_the_least_colliding_first() {
        let mut s = BTreeMap::new();
        s.insert("a".to_string(), st(true, &[], 1));
        s.insert("b".to_string(), st(false, &["c", "d"], 3));
        s.insert("c".to_string(), st(false, &["b"], 2));
        s.insert("d".to_string(), st(false, &["b"], 1));
        s.insert("e".to_string(), st(false, &[], 0));
        let cands = ["a", "b", "c", "d", "e"].map(|n| c(n, 1, None));
        let o = order(&cands, &BTreeMap::new(), &s);
        assert_eq!(o, vec!["e", "d", "c", "b", "a"]);
        let marks = restack_marks(&o, &s);
        assert_eq!(marks.get("b").map(String::as_str), Some("d"));
        assert!(!marks.contains_key("d"));
    }

    #[test]
    fn named_order_moves_only_to_keep_a_child_after_its_parent() {
        let cands = [
            c("child", 2, Some(0)),
            c("x", 1, Some(1)),
            c("parent", 1, Some(2)),
        ];
        let mut p = BTreeMap::new();
        p.insert("child".to_string(), vec!["parent".to_string()]);
        assert_eq!(
            order(&cands, &p, &BTreeMap::new()),
            vec!["x", "parent", "child"]
        );
    }

    #[test]
    fn targets_follow_stack_into_and_type() {
        assert_eq!(
            target(Some("f"), "main", Some("a"), Some("rel"), true).branch,
            "a"
        );
        assert_eq!(
            target(Some("f"), "main", None, Some("rel"), false).branch,
            "rel"
        );
        let t = target(None, "main", None, None, false);
        assert_eq!(t.branch, "main");
        assert!(t.why.contains("no branch type"));
        assert_eq!(
            target(Some("f"), "main", Some("a"), None, false).branch,
            "main"
        );
    }

    fn open(id: &str, head: &str) -> Request {
        Request {
            state: State::Open,
            id: Some(id.into()),
            head: Some(head.into()),
            ..Request::default()
        }
    }

    /// A branch git-paw pushed at `L` with an open request, nothing new.
    fn followed() -> HostFacts {
        HostFacts {
            pick: Some(Pick::One(open("7", "L"), "recorded")),
            pushed: vec!["L".into()],
            local: "L".into(),
            remote: Some("L".into()),
            remote_under: Some("L".into()),
            remote_behind_local: true,
            has_target: true,
            ..HostFacts::default()
        }
    }

    #[test]
    fn a_hosts_merge_the_branch_has_too_is_kept() {
        let merged = HostFacts {
            remote_under: Some("under".into()),
            named: true,
            ..followed()
        };
        assert!(matches!(host_action(&merged), HostAction::Nothing { .. }));
        let more = HostFacts {
            local: "new".into(),
            ..merged.clone()
        };
        assert_eq!(host_action(&more), push(false, None, false, false));
        let lacks = HostFacts {
            local: "new".into(),
            remote_behind_local: false,
            ..merged
        };
        assert!(matches!(
            host_action(&lacks),
            HostAction::Push {
                rebase: true,
                drops_merge: true,
                ..
            }
        ));
    }

    #[test]
    fn commits_taken_out_of_the_remote_copy_go_back_only_when_asked() {
        let taken = HostFacts {
            local: "new".into(),
            taken_out: 1,
            ..followed()
        };
        assert!(matches!(host_action(&taken), HostAction::Hold { .. }));
        let asked = HostFacts {
            rewrite_remote: true,
            ..taken
        };
        assert_eq!(host_action(&asked), push(false, None, false, false));
    }

    /// A branch never landed, whose remote copy at `R` the person pushed.
    fn theirs() -> HostFacts {
        HostFacts {
            fresh: true,
            local: "L".into(),
            remote: Some("R".into()),
            remote_under: Some("R".into()),
            remote_behind_local: true,
            ..HostFacts::default()
        }
    }

    fn push(rebase: bool, lease: Option<&str>, asks: bool, open: bool) -> HostAction {
        HostAction::Push {
            rebase,
            lease: lease.map(Into::into),
            rewrites_theirs: asks,
            open,
            drops_merge: false,
        }
    }

    #[test]
    fn a_first_landing_rebases_only_when_the_target_moved() {
        let f = HostFacts {
            fresh: true,
            local: "L".into(),
            ..HostFacts::default()
        };
        assert_eq!(host_action(&f), push(true, None, false, true));
        let f = HostFacts {
            has_target: true,
            ..f
        };
        assert_eq!(host_action(&f), push(false, None, false, true));
    }

    #[test]
    fn a_followed_branch_is_pushed_only_for_a_reason() {
        assert!(matches!(
            host_action(&followed()),
            HostAction::Nothing { .. }
        ));
        // New commits: a plain fast-forward, even when the target moved.
        let new = HostFacts {
            pushed: vec!["P".into()],
            remote: Some("P".into()),
            remote_under: Some("P".into()),
            has_target: false,
            ..followed()
        };
        assert_eq!(host_action(&new), push(false, None, false, false));
        // A parent that merged or moved, a conflict on the host, or its name
        // on the command line: a rebase, with a lease on what git-paw pushed.
        let conflicting = Request {
            conflicting: Some(true),
            ..open("7", "L")
        };
        for f in [
            HostFacts {
                parent_merged: true,
                ..followed()
            },
            HostFacts {
                parent_moved: true,
                ..followed()
            },
            HostFacts {
                pick: Some(Pick::One(conflicting, "recorded")),
                ..followed()
            },
            HostFacts {
                named: true,
                has_target: false,
                ..followed()
            },
        ] {
            assert_eq!(host_action(&f), push(true, Some("L"), false, false));
        }
    }

    #[test]
    fn a_copy_the_person_pushed_is_rewritten_only_with_a_yes() {
        assert_eq!(host_action(&theirs()), push(true, Some("R"), true, true));
        let allowed = HostFacts {
            rewrite_remote: true,
            ..theirs()
        };
        assert_eq!(host_action(&allowed), push(true, Some("R"), false, true));
        // No rebase needed: a plain push rewrites nothing.
        let ahead = HostFacts {
            has_target: true,
            ..theirs()
        };
        assert_eq!(host_action(&ahead), push(false, None, false, true));
    }

    #[test]
    fn commits_only_the_remote_copy_has_are_never_overwritten() {
        // Also when git-paw pushed the branch first and all was allowed.
        for pushed in [vec![], vec!["P".to_string()]] {
            let behind = HostFacts {
                pushed,
                remote_behind_local: false,
                local_behind_remote: true,
                lacking: 1,
                rewrite_remote: true,
                named: true,
                ..theirs()
            };
            assert_eq!(
                host_action(&behind),
                HostAction::FastForward { to: "R".into() }
            );
            let both = HostFacts {
                local_behind_remote: false,
                lacking: 2,
                ..behind
            };
            assert_eq!(host_action(&both), HostAction::Diverged { commits: 2 });
        }
    }

    #[test]
    fn a_merge_the_host_added_is_dropped_only_when_there_is_something_to_push() {
        let updated = HostFacts {
            remote: Some("M".into()),
            remote_behind_local: false,
            ..followed()
        };
        assert!(matches!(host_action(&updated), HostAction::Nothing { .. }));
        let new_commits = HostFacts {
            local: "N".into(),
            ..updated
        };
        assert_eq!(
            host_action(&new_commits),
            HostAction::Push {
                rebase: true,
                lease: Some("M".into()),
                rewrites_theirs: false,
                open: false,
                drops_merge: true
            }
        );
    }

    #[test]
    fn a_request_that_ended_or_cannot_be_told_decides_first() {
        let with = |pick| HostFacts {
            pick: Some(pick),
            since_merge: 2,
            ..followed()
        };
        let ended = |state| Request {
            state,
            ..open("7", "L")
        };
        assert_eq!(
            host_action(&with(Pick::One(ended(State::Merged), "recorded"))),
            HostAction::Landed {
                request: Some("7".into()),
                since: 2
            }
        );
        for (pick, says) in [
            (Pick::One(ended(State::Closed), "recorded"), "reopen"),
            (Pick::Gone("9".into()), "9"),
            (Pick::Several(vec![open("3", "a"), open("4", "b")]), "#4"),
        ] {
            assert!(
                matches!(host_action(&with(pick)), HostAction::Hold { reason } if reason.contains(says))
            );
        }
    }

    #[test]
    fn exit_codes_from_endings() {
        use Ending::{Declined, Done, Held, InUse, WaitingOnParent};
        assert_eq!(exit_for(&[Done, WaitingOnParent], false, false), Exit::Done);
        assert_eq!(exit_for(&[Done, Held], false, false), Exit::StoppedShort);
        assert_eq!(exit_for(&[Done, InUse], true, false), Exit::StoppedShort);
        assert_eq!(exit_for(&[InUse, InUse], true, false), Exit::NotAttempted);
        assert_eq!(exit_for(&[InUse], false, false), Exit::StoppedShort);
        assert_eq!(exit_for(&[Declined], true, false), Exit::StoppedShort);
        assert_eq!(exit_for(&[Done], false, true), Exit::StoppedShort);
        assert_eq!(exit_for(&[], true, false), Exit::Done);
    }
}
