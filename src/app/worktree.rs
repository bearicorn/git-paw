//! Where a branch is checked out, scratch worktrees, setting a worktree up,
//! and telling whether one is in use.

use std::path::{Path, PathBuf};

use crate::app::Env;
use crate::app::records::{BranchRec, WorktreeRec, Worktrees};
use crate::config::template::{Vars, expand};
use crate::core::provision::{
    env_block, free_slot, hook_pairs, port_values, unique_id, worktree_path,
};
use crate::error::{PawError, Result};
use crate::ports::{Activity, RunOpts, SHORT_TURN};

/// Where a branch is checked out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    /// In this worktree, with no uncommitted changes.
    Clean(PathBuf),
    /// In this worktree, with these uncommitted changes to tracked files.
    Dirty(PathBuf, Vec<String>),
    /// In this worktree, with these files git neither tracks nor ignores:
    /// a check there would see them, and no commit has them.
    Untracked(PathBuf, Vec<String>),
    /// In a worktree whose folder is gone: git still lists it, and won't
    /// check the branch out anywhere else.
    Gone(PathBuf),
    /// In this worktree, where a rebase or bisect was started and stopped.
    Stopped(PathBuf),
    /// Nowhere.
    Nowhere,
}

/// Where `branch` is checked out.
pub fn place(env: &Env, branch: &str) -> Result<Place> {
    let wt = env
        .git
        .worktrees()?
        .into_iter()
        .find(|w| [&w.branch, &w.stopped].contains(&&Some(branch.to_string())));
    let Some(wt) = wt else {
        return Ok(Place::Nowhere);
    };
    if wt.prunable {
        return Ok(Place::Gone(wt.path));
    }
    if wt.stopped.is_some() {
        return Ok(Place::Stopped(wt.path));
    }
    let dirty = env.git.dirty_paths(&wt.path, false)?;
    if !dirty.is_empty() {
        return Ok(Place::Dirty(wt.path, dirty));
    }
    let untracked = env.git.dirty_paths(&wt.path, true)?;
    Ok(if untracked.is_empty() {
        Place::Clean(wt.path)
    } else {
        Place::Untracked(wt.path, untracked)
    })
}

/// What to do about a branch whose worktree's folder is gone.
pub fn gone(wt: &Path) -> String {
    format!(
        "its worktree {} is gone, but git still lists it: `git paw clean` drops it when git-paw set it up, `git worktree prune` otherwise",
        wt.display()
    )
}

/// What to do about a branch in the middle of someone's rebase or bisect.
pub fn stopped(wt: &Path) -> String {
    format!(
        "a rebase or bisect is under way in {}: finish it there, or end it with `git rebase --abort` (`git bisect reset`)",
        wt.display()
    )
}

/// The repository's name for `{repo}`: the main checkout's folder name.
pub fn repo_name(env: &Env) -> String {
    env.main
        .file_name()
        .map_or_else(|| "repo".to_string(), |n| n.to_string_lossy().into_owned())
}

/// What a set-up worktree got, for the output.
#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct SetUp {
    /// Files copied.
    pub copied: Vec<String>,
    /// Paths linked to the main checkout.
    pub linked: Vec<String>,
    /// Variables written to `.env.local`.
    pub env: Vec<(String, String)>,
    /// The port slot.
    pub slot: Option<u32>,
    /// Whether `on_create` ran.
    pub hook_ran: bool,
}

/// Records a worktree before anything else is done in it, with a free port
/// slot when ports are configured, so two set up at once never share one.
fn record(env: &Env, rec: &mut WorktreeRec) -> Result<()> {
    let ports = env.loaded.config.worktree.ports.is_some();
    Worktrees::update(&*env.store, |all| {
        all.list.retain(|w| w.path != rec.path);
        let ids: Vec<String> = all.list.iter().map(|w| w.id.clone()).collect();
        rec.id = unique_id(&rec.id, &ids);
        let used: Vec<u32> = all.list.iter().filter_map(|w| w.slot).collect();
        // One made again asks for the slot it had.
        if ports && rec.slot.is_none_or(|s| used.contains(&s)) {
            rec.slot = Some(free_slot(&used));
        }
        all.list.push(rec.clone());
        Ok(())
    })
}

/// Sets a worktree up: env files, shared links, a port slot, `on_create`
/// and its `KEY=value` lines, and the guards when configured. Records it.
pub fn set_up(env: &Env, mut rec: WorktreeRec) -> Result<(WorktreeRec, SetUp)> {
    let cfg = env.loaded.require()?;
    let wt = PathBuf::from(&rec.path);
    let mut done = SetUp::default();
    record(env, &mut rec)?;
    for f in &cfg.worktree.env.copy {
        if env.files.copy_file(&env.main, &wt, f)? {
            keep_out_of_status(env, &wt, f)?;
            done.copied.push(f.clone());
        }
    }
    for s in &cfg.worktree.shared {
        if env.files.link_shared(&env.main, &wt, s)? {
            keep_out_of_status(env, &wt, s)?;
            done.linked.push(s.clone());
        }
    }
    let mut pairs: Vec<(String, String)> = Vec::new();
    if let (Some(ports), Some(slot)) = (&cfg.worktree.ports, rec.slot) {
        done.slot = Some(slot);
        pairs.extend(port_values(ports, slot));
    }
    if let Some(hook) = &cfg.worktree.hooks.on_create {
        let out = run_hook(env, hook, &rec, false)?;
        done.hook_ran = true;
        pairs.extend(hook_pairs(&out));
    }
    if !pairs.is_empty() {
        let existing = env.files.read_file(&wt, ".env.local")?;
        env.files
            .write_file(&wt, ".env.local", &env_block(existing.as_deref(), &pairs))?;
        exclude(env, ".env.local")?;
        done.env = pairs;
    }
    if cfg.guards.provisioned && rec.purpose != "scratch" {
        super::guards::install(env, &wt, &rec.branch)?;
    }
    Ok((rec, done))
}

/// Keeps a file git-paw put in a worktree out of `git status`, unless git
/// tracks or ignores it: `node_modules/` in `.gitignore`, for one, doesn't
/// match a link of that name.
fn keep_out_of_status(env: &Env, wt: &Path, rel: &str) -> Result<()> {
    let rel = rel.trim_matches('/');
    let seen = env.git.dirty_paths(wt, true)?;
    let shows = seen
        .iter()
        .any(|p| p.trim_end_matches('/') == rel || (p.ends_with('/') && rel.starts_with(p)));
    if shows && !env.git.dirty_paths(wt, false)?.iter().any(|p| p == rel) {
        exclude(env, &format!("/{rel}"))?;
    }
    Ok(())
}

/// Runs a worktree hook with its placeholders, in the worktree, or from the
/// main checkout when the worktree is already gone; its output is returned
/// and a failure names the hook. One that undoes the setup (`cleanup`) runs
/// even after a signal.
fn run_hook(env: &Env, argv: &[String], rec: &WorktreeRec, cleanup: bool) -> Result<String> {
    let mut vars = Vars::new();
    vars.insert("worktree", rec.path.clone());
    vars.insert("branch", rec.branch.clone());
    vars.insert("id", rec.id.clone());
    let scratch = rec.purpose == "scratch";
    vars.insert("purpose", if scratch { "scratch" } else { "task" }.into());
    let (argv, _) = expand(argv, &vars, &env.main);
    let wt = PathBuf::from(&rec.path);
    let cwd = if env.files.exists(&wt) {
        wt
    } else {
        env.main.clone()
    };
    let out = env.procs.run(
        &argv,
        &RunOpts {
            cwd: Some(cwd),
            timeout: Some(env.loaded.config.verify.timeout()),
            cleanup,
            ..RunOpts::default()
        },
    )?;
    if !out.ok() {
        return Err(PawError::failed(format!(
            "hook `{}` {} for {}: {}",
            argv.join(" "),
            if out.timed_out {
                "ran out of time"
            } else {
                "failed"
            },
            rec.path,
            crate::util::strip_controls(out.stderr.trim())
        )));
    }
    Ok(out.stdout)
}

/// Adds a pattern to the repository's `.git/info/exclude` once.
pub fn exclude(env: &Env, pattern: &str) -> Result<()> {
    let common = env.git.common_dir()?;
    let read = || env.files.read_file(&common, "info/exclude");
    let has = |text: &str| text.lines().any(|l| l.trim() == pattern);
    // Many worktrees may be set up at the same time. Most find the pattern
    // there already and return without waiting for the lock.
    if read()?.is_some_and(|t| has(&t)) {
        return Ok(());
    }
    let _lock = env.store.lock("exclude", SHORT_TURN)?;
    let current = read()?.unwrap_or_default();
    if has(&current) {
        return Ok(());
    }
    let mut text = current;
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(pattern);
    text.push('\n');
    env.files.write_file(&common, "info/exclude", &text)
}

/// The full path of a worktree at `rel`. Without a `location`, a bare
/// repository's go with the repository: git would remove those inside another
/// worktree along with it.
pub fn place_for(env: &Env, rel: &str) -> PathBuf {
    let set = env.loaded.config.worktree.location.is_some();
    if set {
        env.abs(rel)
    } else {
        Env::real(&env.home.join(rel))
    }
}

/// The path a new worktree for `branch` gets, and its id.
pub fn new_location(env: &Env, branch: &str, prefix: &str) -> Result<(String, PathBuf)> {
    let all = Worktrees::load(&*env.store)?;
    let taken: Vec<String> = all.list.iter().map(|w| w.id.clone()).collect();
    let id = unique_id(&format!("{prefix}{branch}"), &taken);
    let location = env.loaded.config.worktree.location.as_deref();
    let rel = worktree_path(location, &repo_name(env), &id);
    let path = place_for(env, &rel);
    if location.is_none() {
        exclude(env, "/.git-paw/worktrees/")?;
    }
    Ok((id, path))
}

/// A scratch worktree on `branch`, for a branch checked out nowhere: set up
/// like any other and recorded, so `clean` and `doctor` know it.
pub fn scratch(env: &Env, branch: &str) -> Result<WorktreeRec> {
    let (id, path) = new_location(env, branch, "scratch-")?;
    env.git.worktree_add(&path, Some(branch), None)?;
    let rec = WorktreeRec {
        id,
        path: path.display().to_string(),
        branch: branch.to_string(),
        kind: None,
        purpose: "scratch".into(),
        made_worktree: true,
        made_branch: false,
        slot: None,
        setup: None,
        at: env.clock.now(),
        start: None,
        pid: Some(env.procs.own_pid()),
    };
    match set_up(env, rec.clone()) {
        Ok((rec, _)) => Ok(rec),
        Err(e) => {
            let _ = tear_down(env, &rec, true, None);
            Err(e)
        }
    }
}

/// Work that would go with a worktree and is nowhere else: another branch
/// checked out in it, a commit on none, or commits only its submodules have.
pub fn at_risk(env: &Env, rec: &WorktreeRec) -> Result<Option<String>> {
    let wt = Path::new(&rec.path);
    let list = env.git.worktrees()?;
    let Some(w) = list.iter().find(|w| w.path == wt && !w.prunable) else {
        return Ok(None);
    };
    let on = [&w.branch, &w.stopped].into_iter().flatten().next();
    if let Some(other) = on.filter(|b| **b != rec.branch) {
        return Ok(Some(format!("its worktree has {other} checked out now")));
    }
    if let (None, Some(at)) = (on, &w.head)
        && !env.git.on_a_ref(at)?
    {
        return Ok(Some(format!(
            "its worktree is at commit {at}, which is on no branch: keep it with `git branch <name> {at}`"
        )));
    }
    if !has_submodules(env, wt)? {
        return Ok(None);
    }
    let subs = env.git.unpushed_submodules(wt)?;
    Ok((!subs.is_empty()).then(|| {
        let subs = crate::util::names(&subs);
        format!(
            "commits in submodules its worktree has or had ({subs}) that are on no remote: push them first"
        )
    }))
}

/// Whether a worktree has submodules of its own, which git only removes with
/// it when told to.
fn has_submodules(env: &Env, wt: &Path) -> Result<bool> {
    let modules = env.git.git_dir(wt)?.join("modules");
    Ok(!env.files.list_dir(&modules).is_empty())
}

/// Removes a worktree git-paw set up: `on_remove`, shared links unlinked,
/// the worktree removed, the record dropped. For one already gone, the hook
/// still runs, so what `on_create` made elsewhere goes too.
///
/// `lose` has the uncommitted changes that may go with it, or is none when all
/// of them may.
pub fn tear_down(
    env: &Env,
    rec: &WorktreeRec,
    remove_worktree: bool,
    lose: Option<&[String]>,
) -> Result<()> {
    let cfg = &env.loaded.config;
    let wt = Path::new(&rec.path);
    if let Some(hook) = &cfg.worktree.hooks.on_remove {
        run_hook(env, hook, rec, true)?;
    }
    if env.files.exists(wt) {
        for s in &cfg.worktree.shared {
            env.files.unlink_shared(wt, s)?;
        }
        if remove_worktree {
            // The hook ran for a while, and git doesn't look into submodules.
            if let Some(lose) = lose {
                let mut now = env.git.all_changes(wt)?;
                now.retain(|f| !lose.contains(f));
                if !now.is_empty() {
                    return Err(PawError::refused(format!(
                        "{} got uncommitted changes meanwhile ({}); commit or discard them, then try again",
                        rec.path,
                        crate::util::names(&now)
                    )));
                }
            }
            let force = lose.is_none_or(|l| !l.is_empty()) || has_submodules(env, wt)?;
            env.git.worktree_remove(wt, force)?;
        }
    } else if env.git.worktrees()?.iter().any(|w| w.path == wt) {
        env.git.worktree_remove(wt, true)?;
    }
    Worktrees::update(&*env.store, |all| {
        all.list.retain(|w| w.path != rec.path);
        Ok(())
    })
}

/// Whether a worktree looks in use.
#[derive(Debug, Clone, Default)]
pub struct Busy {
    /// Why it does: a process working in it, or a change in the last two
    /// minutes that git-paw didn't make.
    pub why: Option<String>,
    /// Git's index lock is there: git itself would refuse to touch it.
    pub locked: bool,
    /// What couldn't be looked up.
    pub note: Option<String>,
}

/// Tells whether a worktree is in use.
pub fn in_use(env: &Env, wt: &Path, branch: &str) -> Result<Busy> {
    let mut busy = Busy {
        locked: env.git.index_locked(wt)?,
        ..Busy::default()
    };
    match env.procs.working_under(wt) {
        Activity::Found(procs) => {
            let names: Vec<String> = procs
                .iter()
                .map(|p| format!("{} (pid {})", p.name, p.pid))
                .collect();
            busy.why = Some(format!("{} working in it", names.join(", ")));
            return Ok(busy);
        }
        Activity::Unknown(why) => {
            busy.note = Some(format!(
                "couldn't list processes ({why}); went by recent changes only"
            ));
        }
        Activity::NoneFound => {}
    }
    let now = env.clock.now();
    let ours = BranchRec::load(&*env.store, branch)?
        .touched_at
        .unwrap_or(0);
    if let Some(t) = env.git.newest_change(wt)?
        && now.saturating_sub(t) < 120
        && t > ours + 1
    {
        busy.why = Some(format!("changed {}s ago", now.saturating_sub(t)));
    }
    Ok(busy)
}

/// Notes that git-paw itself just changed a branch's worktree, so the
/// activity check doesn't count it.
pub fn touched(env: &Env, branch: &str) -> Result<()> {
    let mut rec = BranchRec::load(&*env.store, branch)?;
    rec.touched_at = Some(env.clock.now());
    rec.save(&*env.store)
}

#[cfg(test)]
mod tests {
    use super::in_use;
    use crate::app::records::BranchRec;
    use crate::testing::{Fakes, Repo};

    #[test]
    fn checking_a_worktree_does_not_make_it_look_in_use() {
        let r = Repo::new();
        r.branch("feat/x", "x.txt", "x\n");
        let wt = r.tmp.path().join("wt-x");
        r.git(&["worktree", "add", "-q", wt.to_str().unwrap(), "feat/x"]);
        // Everything last changed an hour ago, with the file's time no longer
        // matching what the index recorded, so a plain `git status` would
        // refresh and rewrite the index.
        let git_dir = r.git_in(&wt, &["rev-parse", "--absolute-git-dir"]);
        for p in [
            wt.join("x.txt"),
            format!("{git_dir}/index").into(),
            format!("{git_dir}/logs/HEAD").into(),
        ] {
            let ok = std::process::Command::new("touch")
                .args(["-t", "202001010000"])
                .arg(&p)
                .status()
                .unwrap()
                .success();
            assert!(ok, "touch {}", p.display());
        }
        let f = Fakes::default();
        let env = r.env(&f);
        let mut rec = BranchRec::load(&*env.store, "feat/x").unwrap();
        rec.touched_at = Some(0);
        rec.save(&*env.store).unwrap();
        f.clock.0.set(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs(),
        );
        assert_eq!(in_use(&env, &wt, "feat/x").unwrap().why, None);
        assert_eq!(
            in_use(&env, &wt, "feat/x").unwrap().why,
            None,
            "the first check left no trace"
        );
    }
}
