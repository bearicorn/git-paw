//! Typed records in the state folder. Every JSON file carries
//! `"version": 1`, and a file with a higher version is refused, naming it.

use std::collections::BTreeMap;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::app::Env;
use crate::core::own::Known;
use crate::core::requests::Request;
use crate::error::{PawError, Result};
use crate::ports::{SHORT_TURN, Sha, Store};
use crate::util::{fnv64, slug};

/// The version every state file is written with.
pub const VERSION: u64 = 1;

/// Reads a record; `None` when the file isn't there.
pub fn read<T: DeserializeOwned>(store: &dyn Store, rel: &str) -> Result<Option<T>> {
    let Some(text) = store.read(rel)? else {
        return Ok(None);
    };
    let value: serde_json::Value = serde_json::from_str(&text).map_err(|e| {
        PawError::failed(format!(
            "{}/{rel} is not valid JSON: {e}",
            store.root().display()
        ))
    })?;
    let v = value
        .get("version")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    if v > VERSION {
        return Err(PawError::failed(format!(
            "{}/{rel} is version {v}, written by a newer git-paw; upgrade git-paw to read it",
            store.root().display()
        )));
    }
    serde_json::from_value(value)
        .map(Some)
        .map_err(|e| PawError::failed(format!("{}/{rel}: {e}", store.root().display())))
}

/// Writes a record with `"version": 1` first.
pub fn write<T: Serialize>(store: &dyn Store, rel: &str, value: &T) -> Result<()> {
    let mut v = serde_json::to_value(value).map_err(|e| PawError::failed(e.to_string()))?;
    if let serde_json::Value::Object(map) = &mut v {
        let mut out = serde_json::Map::new();
        out.insert("version".into(), VERSION.into());
        map.remove("version");
        out.extend(std::mem::take(map));
        v = serde_json::Value::Object(out);
    }
    let text = serde_json::to_string_pretty(&v).map_err(|e| PawError::failed(e.to_string()))?;
    store.write(rel, &format!("{text}\n"))
}

/// The record file name for a branch: its slug and a short hash, so
/// `feat/x` and `feat-x` never share one.
pub fn branch_key(branch: &str) -> String {
    format!(
        "{}-{}",
        slug(branch),
        &format!("{:016x}", fnv64(branch.as_bytes()))[..8]
    )
}

/// `repo.json`: the clone's canonical path, so `doctor` can tell a moved one.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RepoRec {
    /// The canonical path of [`Env::home`].
    pub path: String,
    /// When git-paw first wrote state for it.
    pub created_at: u64,
    /// The logins the host showed on requests git-paw opened: the person's.
    pub logins: Vec<String>,
}

/// One worktree git-paw made or set up.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorktreeRec {
    /// Its id.
    pub id: String,
    /// Its path.
    pub path: String,
    /// Its branch.
    pub branch: String,
    /// Its branch type, as `provision` recorded it.
    pub kind: Option<String>,
    /// `provision`, `adopted` (another tool made it) or `scratch`.
    pub purpose: String,
    /// Whether git-paw created the worktree.
    pub made_worktree: bool,
    /// Whether git-paw created the branch.
    pub made_branch: bool,
    /// Its port slot.
    pub slot: Option<u32>,
    /// The `[verify] setup` it last ran with.
    pub setup: Option<Vec<String>>,
    /// When it was set up.
    pub at: u64,
    /// The branch's tip when it was set up: a branch still there has no work
    /// of its own, so its tip being in the target doesn't make it landed.
    pub start: Option<String>,
    /// For a scratch worktree, the pid of the command using it: once that
    /// ends, the worktree is a leftover.
    pub pid: Option<u32>,
}

/// `worktrees.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Worktrees {
    /// Every worktree, in the order made.
    pub list: Vec<WorktreeRec>,
}

impl Worktrees {
    /// Reads `worktrees.json`.
    pub fn load(store: &dyn Store) -> Result<Self> {
        Ok(read(store, "worktrees.json")?.unwrap_or_default())
    }

    /// Changes `worktrees.json` under its own lock, from what it holds now:
    /// harnesses provision several worktrees at once, and each must see the
    /// others' port slots and keep their records.
    pub fn update<T>(store: &dyn Store, change: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        let _lock = store.lock("worktrees", SHORT_TURN)?;
        let mut all = Self::load(store)?;
        let out = change(&mut all)?;
        write(store, "worktrees.json", &all)?;
        Ok(out)
    }

    /// The record for a branch: the last one made, since a worktree deleted by
    /// hand may have left one under the same name.
    pub fn for_branch(&self, branch: &str) -> Option<&WorktreeRec> {
        self.list.iter().rfind(|w| w.branch == branch)
    }
}

/// `starts.json`: where each branch's own work starts, as `provision` noted it or
/// the person said.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Starts {
    /// By branch.
    pub of: BTreeMap<String, Known>,
}

impl Starts {
    /// Reads `starts.json`.
    pub fn load(store: &dyn Store) -> Result<Self> {
        Ok(read(store, "starts.json")?.unwrap_or_default())
    }

    /// Forgets the one of a branch that git-paw deleted: the next one with its name
    /// is another.
    pub fn forget(env: &Env, b: &str) -> Result<()> {
        let store = &*env.store;
        let _lock = store.lock("starts", SHORT_TURN)?;
        let mut all = Self::load(store)?;
        if all.of.remove(b).is_some() {
            write(store, "starts.json", &all)?;
        }
        Ok(())
    }

    /// Notes one, and drops those of branches that are gone.
    pub fn note(env: &Env, b: &str, known: Known) -> Result<()> {
        let store = &*env.store;
        let _lock = store.lock("starts", SHORT_TURN)?;
        let here = env.git.branches()?;
        let mut all = Self::load(store)?;
        all.of.retain(|b, _| here.iter().any(|x| x.name == *b));
        all.of.insert(b.into(), known);
        write(store, "starts.json", &all)
    }
}

/// A request git-paw follows.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReqRec {
    /// The host's id.
    pub id: Option<String>,
    /// Its link.
    pub url: Option<String>,
    /// Its head when last seen.
    pub head: Option<Sha>,
    /// Its target when last seen.
    pub target: Option<String>,
    /// Who opened it, when the host says.
    pub author: Option<String>,
    /// git-paw opened it, so its author is the person git-paw works for.
    pub opened: bool,
}

impl ReqRec {
    /// The record of a request as the host shows it now.
    pub fn of(r: &Request, opened: bool) -> Self {
        ReqRec {
            id: r.id.clone(),
            url: r.url.clone(),
            head: r.head.clone(),
            target: r.target.clone(),
            author: r.author.clone(),
            opened,
        }
    }

    /// Whether `r` is this request.
    pub fn is(&self, r: &Request) -> bool {
        match (&self.id, &r.id) {
            (None, _) if self.url.is_some() => self.url == r.url,
            (mine, theirs) => mine == theirs,
        }
    }
}

/// The last gate run on a branch.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GateRec {
    /// The commit it ran on.
    pub commit: Sha,
    /// Whether every check passed.
    pub passed: bool,
    /// The checks that failed.
    pub failed: Vec<String>,
    /// Seconds it took.
    pub secs: u64,
}

/// What kind of hold it is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HoldKind {
    /// The gate failed on this tip.
    Gate,
    /// Rebasing this tip conflicts.
    Conflict,
    /// Anything that can pass without a new commit: uncommitted changes, a
    /// host command that failed, a closed request. The next `land` tries it
    /// again.
    #[default]
    Other,
}

/// A hold: why a branch didn't land, and what to do.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HoldRec {
    /// What kind.
    pub kind: HoldKind,
    /// The tip it was held at: the hold shows until the tip moves.
    pub tip: Sha,
    /// Why.
    pub reason: String,
    /// Conflicted files.
    pub files: Vec<String>,
    /// Failed checks, with their saved output.
    pub checks: Vec<(String, String)>,
    /// What to do, as `land` said it: the commands, and a prompt for its agent.
    pub next: Vec<String>,
    /// When.
    pub at: u64,
}

/// `branches/<id>.json`: what git-paw knows about one branch.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BranchRec {
    /// The branch.
    pub branch: String,
    /// Where it lands.
    pub target: Option<String>,
    /// That is only where its request was found to go: that branch may turn out
    /// to be a parent.
    pub found: bool,
    /// Where `--into` sent it, until it lands or is pushed there.
    pub into: Option<String>,
    /// The branch it was stacked on.
    pub parent: Option<String>,
    /// The parent's tip when it was stacked.
    pub parent_tip: Option<Sha>,
    /// Every branch it was stacked on. A request merged into one of them goes
    /// on only when that branch does.
    pub was_on: Vec<String>,
    /// Tips git-paw pushed, oldest first, the last 20.
    pub pushed: Vec<Sha>,
    /// The one of `pushed` whose push nobody saw arrive: git-paw was stopped,
    /// or the remote couldn't be asked. It may have been sent, so it says
    /// nothing about what a request holds.
    pub unsure: Option<Sha>,
    /// The remote copies git-paw pushed over: a merge of one that the host
    /// made on a branch stacked on this one brings in nothing new.
    pub replaced: Vec<Sha>,
    /// It didn't follow its remote copy before a push of git-paw's: one that
    /// did may be somebody else's.
    pub set_upstream: bool,
    /// The request it follows.
    pub request: Option<ReqRec>,
    /// The last gate.
    pub gate: Option<GateRec>,
    /// The current hold.
    pub hold: Option<HoldRec>,
    /// Landed: by fast-forward or by its request merging.
    pub landed: bool,
    /// The tip that landed: a branch with commits since has work left.
    pub landed_tip: Option<Sha>,
    /// Its request's head when that merged, with what others merged into it.
    pub landed_head: Option<Sha>,
    /// `clean` took away the rest of it: the record stays while branches
    /// stacked on it still need to know where it landed.
    pub cleaned: bool,
    /// Ids of its requests recorded as merged, so new work on the branch
    /// gets a new request instead of reading as landed again.
    pub merged_requests: Vec<String>,
    /// When git-paw last changed its worktree (rebase, restore, check), so
    /// the activity check leaves that out.
    pub touched_at: Option<u64>,
}

impl BranchRec {
    /// Reads a branch's record, or a fresh one.
    pub fn load(store: &dyn Store, branch: &str) -> Result<Self> {
        let rel = format!("branches/{}.json", branch_key(branch));
        Ok(read(store, &rel)?.unwrap_or_else(|| BranchRec {
            branch: branch.to_string(),
            ..BranchRec::default()
        }))
    }

    /// Whether a record exists for the branch.
    pub fn exists(store: &dyn Store, branch: &str) -> Result<bool> {
        Ok(store
            .read(&format!("branches/{}.json", branch_key(branch)))?
            .is_some())
    }

    /// Writes it.
    pub fn save(&self, store: &dyn Store) -> Result<()> {
        write(
            store,
            &format!("branches/{}.json", branch_key(&self.branch)),
            self,
        )
    }

    /// Removes it.
    pub fn remove(store: &dyn Store, branch: &str) -> Result<()> {
        store.remove(&format!("branches/{}.json", branch_key(branch)))
    }

    /// The branch it is still stacked on. One without a record was given up.
    pub fn stacked_on(&self, store: &dyn Store) -> Result<Option<String>> {
        Ok(match &self.parent {
            Some(p) if BranchRec::exists(store, p)? => Some(p.clone()),
            _ => None,
        })
    }

    /// Whether it is or was stacked on `b`.
    pub fn was_on(&self, b: &str) -> bool {
        self.parent.as_deref() == Some(b) || self.was_on.iter().any(|x| x == b)
    }

    /// Notes a branch it is stacked on.
    pub fn on(&mut self, b: &str) {
        if !self.was_on.iter().any(|x| x == b) {
            self.was_on.push(b.to_string());
        }
    }

    /// Whether the branch, now at `tip`, is what landed.
    pub fn landed_at(&self, tip: &str) -> bool {
        self.landed && self.landed_tip.as_deref() == Some(tip)
    }

    /// Notes a push, keeping the last 20.
    pub fn pushed_tip(&mut self, tip: &str) {
        self.pushed.retain(|t| t != tip);
        self.pushed.push(tip.to_string());
        let n = self.pushed.len();
        if n > 20 {
            self.pushed.drain(..n - 20);
        }
    }

    /// Notes that the remote took the push of `tip`: the branch's work is on
    /// its way, and its request, if it has one, is at that commit now.
    pub fn arrived(&mut self, tip: &str) {
        (self.hold, self.unsure) = (None, None);
        (self.landed, self.cleaned, self.landed_tip) = (false, false, None);
        if let Some(q) = &mut self.request {
            q.head = Some(tip.to_string());
        }
    }

    /// Every branch record.
    pub fn all(store: &dyn Store) -> Result<Vec<BranchRec>> {
        let mut out = Vec::new();
        for f in store.list("branches")? {
            if let Some(r) = read::<BranchRec>(store, &format!("branches/{f}"))? {
                out.push(r);
            }
        }
        Ok(out)
    }
}

/// One branch in a landing's journal.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct JournalEntry {
    /// The branch.
    pub branch: String,
    /// The worktree it is rebased in.
    pub worktree: String,
    /// That worktree is a scratch one, removed when the landing ends.
    pub scratch: bool,
    /// Its tip before the landing.
    pub old_tip: Sha,
    /// Its rebased tip.
    pub new_tip: Option<Sha>,
    /// `started`, `rebasing`, `rebased`, then `restored`, `left` (someone
    /// worked on it meanwhile) or `landed`.
    pub phase: String,
}

/// `land/<target>.journal.json`: written before the first rebase, so a
/// killed `land` can be put back.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Journal {
    /// The target.
    pub target: String,
    /// The pid of the `land` that wrote it.
    pub pid: u32,
    /// When it started.
    pub at: u64,
    /// The branches it touched.
    pub entries: Vec<JournalEntry>,
}

impl Journal {
    /// The journal's file for a target.
    pub fn rel(target: &str) -> String {
        format!("land/{}.journal.json", branch_key(target))
    }
}

/// One landing in `landed.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LandedRec {
    /// The branch.
    pub branch: String,
    /// Its tip when it landed.
    pub tip: Sha,
    /// Its tip before this landing rebased it: branches stacked on it still
    /// have those commits.
    pub from: Option<Sha>,
    /// The commit that rebase started after: what it holds stayed out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<Sha>,
    /// Where.
    pub target: String,
    /// That is the branch it was stacked on, not one others land on.
    pub stacked: bool,
    /// `fast-forward`, `request merged`, or, when `clean` was the first to see it,
    /// `merged` or, with other commits there, `squashed`.
    pub how: String,
    /// The request, when there was one.
    pub request: Option<String>,
    /// When.
    pub at: u64,
}

/// `landed.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Landed {
    /// Every landing, oldest first.
    pub list: Vec<LandedRec>,
}

impl Landed {
    /// Reads `landed.json`.
    pub fn load(store: &dyn Store) -> Result<Self> {
        Ok(read(store, "landed.json")?.unwrap_or_default())
    }

    /// Adds one and writes the file.
    pub fn add(store: &dyn Store, rec: LandedRec) -> Result<()> {
        let _lock = store.lock("landed", SHORT_TURN)?;
        let mut l = Self::load(store)?;
        l.list.push(rec);
        write(store, "landed.json", &l)
    }
}

/// `given-up.json`: the branches `clean` stopped following before they landed,
/// each with its tip then. One with commits since counts again.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct GivenUp {
    /// The tip of each.
    pub tips: BTreeMap<String, Sha>,
}

impl GivenUp {
    /// Reads `given-up.json`.
    pub fn load(store: &dyn Store) -> Result<Self> {
        Ok(read(store, "given-up.json")?.unwrap_or_default())
    }

    /// Adds one and writes the file.
    pub fn add(store: &dyn Store, branch: &str, tip: Sha) -> Result<()> {
        let _lock = store.lock("given-up", SHORT_TURN)?;
        let mut all = Self::load(store)?;
        all.tips.insert(branch.to_string(), tip);
        write(store, "given-up.json", &all)
    }
}

/// `notices.json`: when each once-a-day notice was last shown.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Notices {
    shown: BTreeMap<String, u64>,
}

/// Whether the once-a-day notice `key` may be shown now; records that it was.
pub fn once_a_day(env: &Env, key: &str) -> bool {
    let now = env.clock.now();
    let mut n: Notices = read(&*env.store, "notices.json")
        .ok()
        .flatten()
        .unwrap_or_default();
    if n.shown
        .get(key)
        .is_some_and(|t| now.saturating_sub(*t) < 86_400)
    {
        return false;
    }
    n.shown.insert(key.to_string(), now);
    let _ = write(&*env.store, "notices.json", &n);
    true
}

/// Writes `repo.json` once, so `doctor` can tell a moved clone.
pub fn touch_repo(env: &Env) -> Result<()> {
    if env.store.read("repo.json")?.is_none() {
        let path = env.home.canonicalize().unwrap_or_else(|_| env.home.clone());
        write(
            &*env.store,
            "repo.json",
            &RepoRec {
                path: path.display().to_string(),
                created_at: env.clock.now(),
                logins: Vec::new(),
            },
        )?;
    }
    Ok(())
}

/// The person's logins on the host, as far as git-paw has seen them.
pub fn logins(env: &Env) -> Result<Vec<String>> {
    Ok(read::<RepoRec>(&*env.store, "repo.json")?
        .unwrap_or_default()
        .logins)
}

/// Notes who a request that git-paw opened belongs to: once every such request
/// has merged, that still tells the person's branches from others'.
pub fn know_login(env: &Env, req: Option<&ReqRec>) -> Result<()> {
    let Some(who) = req.filter(|q| q.opened).and_then(|q| q.author.as_ref()) else {
        return Ok(());
    };
    touch_repo(env)?;
    let mut rec = read::<RepoRec>(&*env.store, "repo.json")?.unwrap_or_default();
    if !rec.logins.contains(who) {
        rec.logins.push(who.clone());
        write(&*env.store, "repo.json", &rec)?;
    }
    Ok(())
}

/// How many branches are under `b`, each stacked on the next.
pub fn depth(recs: &[BranchRec], b: &str) -> usize {
    let parent = |b: &str| {
        let rec = recs.iter().find(|r| r.branch == b);
        rec.and_then(|r| r.parent.as_deref())
    };
    std::iter::successors(parent(b), |p| parent(p))
        .take(50)
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapters::store_fs::FsStore;

    #[test]
    fn records_carry_a_version_and_newer_ones_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let store = FsStore::new(dir.path().join("s"));
        let mut b = BranchRec {
            branch: "feat/x".into(),
            ..BranchRec::default()
        };
        for i in 0..25 {
            b.pushed_tip(&format!("t{i}"));
        }
        assert_eq!(b.pushed.len(), 20);
        assert_eq!(b.pushed.last().map(String::as_str), Some("t24"));
        b.save(&store).unwrap();
        let rel = format!("branches/{}.json", branch_key("feat/x"));
        assert!(
            store
                .read(&rel)
                .unwrap()
                .unwrap()
                .starts_with("{\n  \"version\": 1,")
        );
        assert_eq!(BranchRec::load(&store, "feat/x").unwrap(), b);
        store
            .write(&rel, r#"{"version": 2, "branch": "feat/x"}"#)
            .unwrap();
        let err = BranchRec::load(&store, "feat/x").unwrap_err().to_string();
        assert!(
            err.contains("version 2") && err.contains("upgrade git-paw"),
            "{err}"
        );
        assert_ne!(branch_key("feat/x"), branch_key("feat-x"));
    }
}
