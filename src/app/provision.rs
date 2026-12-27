//! `git paw provision`: sets up a worktree for a branch, or one another tool
//! made, and prints its path last; `--remove` undoes it.

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::app::Env;
use crate::app::land::own::fresh;
use crate::app::land::plan::lasting;
use crate::app::records::{BranchRec, Starts, WorktreeRec, Worktrees};
use crate::app::worktree::{SetUp, at_risk, new_location, set_up, stopped, tear_down};
use crate::args::ProvisionArgs;
use crate::config::TypeMatch;
use crate::core::own::Known;
use crate::error::{Exit, PawError, Result};
use crate::output::Output;

#[derive(Serialize)]
struct Doc<'a> {
    path: String,
    branch: String,
    id: String,
    branch_type: Option<String>,
    made_worktree: bool,
    made_branch: bool,
    set_up: &'a SetUp,
    removed: bool,
    #[serde(flatten)]
    gone: &'a Gone,
}

/// What a `--delete` did with the branch.
#[derive(Default, Serialize)]
struct Gone {
    deleted_branch: bool,
    /// How to bring it back.
    bring_back: Option<String>,
}

/// Runs `provision`.
pub fn run(env: &Env, args: &ProvisionArgs, out: &mut Output) -> Result<Exit> {
    env.print_notes(out);
    env.loaded.require()?;
    super::records::touch_repo(env)?;
    if let Some(path) = &args.remove {
        return remove(env, path, args.delete, out);
    }
    let (branch, kind) = match (&args.name, &args.kind) {
        (Some(name), Some(kind)) => {
            let cfg = &env.loaded.config;
            let tmpl = cfg
                .branches
                .get(kind)
                .and_then(|b| b.name.clone())
                .ok_or_else(|| {
                    PawError::refused(format!(
                        "no branch type `{kind}` with a `name` template under [branches.{kind}]"
                    ))
                })?;
            (
                tmpl.replace("{name}", &crate::util::slug(&name.to_lowercase())),
                Some(kind.clone()),
            )
        }
        _ => resolve_target(env, args.target.as_deref())?,
    };
    if let Some(copy) = remote_copy(env, &branch)? {
        let from = copy.trim_start_matches("refs/remotes/");
        if args.name.is_some() || args.from.is_some() {
            return Err(PawError::refused(format!(
                "{from} is there already, so {branch} isn't new: take another name, or set up that one with `git paw provision {}` (`git fetch --prune` first if the remote no longer has it)",
                crate::util::arg(&branch)
            )));
        }
        out.note(&format!("{branch} starts from {from}, the remote's copy"));
    }
    let (rec, done) = provision_branch(env, &branch, kind, args.from.as_deref())?;
    report(&rec, &done, None, out);
    Ok(Exit::Done)
}

/// Turns the argument into a branch: a worktree path gives its branch, the
/// current worktree when none is given.
fn resolve_target(env: &Env, target: Option<&str>) -> Result<(String, Option<String>)> {
    let path = match target {
        Some(t) if env.cwd.join(t).is_dir() => Some(env.cwd.join(t)),
        Some(t) => return Ok((t.to_string(), None)),
        None => Some(env.cwd.clone()),
    };
    let path = path.and_then(|p| p.canonicalize().ok()).unwrap_or_default();
    let wts = env.git.worktrees()?;
    let wt = wts
        .iter()
        .find(|w| w.path.canonicalize().ok().as_ref() == Some(&path));
    match wt {
        Some(w) if w.main => Err(PawError::refused(
            "this is the main checkout: name a branch or a linked worktree's path to set up",
        )),
        Some(w) => w.branch.clone().map(|b| (b, None)).ok_or_else(|| {
            PawError::refused(format!(
                "{} has no branch checked out (detached HEAD); check one out first",
                w.path.display()
            ))
        }),
        None => Err(PawError::refused(format!(
            "{} is not a worktree of this repository",
            path.display()
        ))),
    }
}

/// The remote's copy of a branch that is only there so far.
fn remote_copy(env: &Env, branch: &str) -> Result<Option<String>> {
    let copy = format!("refs/remotes/{}/{branch}", env.loaded.config.land.remote);
    let only = env.tip_of(branch)?.is_none() && env.git.tip(&copy)?.is_some();
    Ok(only.then_some(copy))
}

/// Where a new branch starts, and what to note of that.
fn new_start(env: &Env, kind: Option<&str>, from: Option<&str>) -> Result<(String, Option<Known>)> {
    // Given the name of a branch only the remote has, git would make that one
    // here and check it out instead.
    let base = env
        .loaded
        .config
        .start_point(kind, &env.loaded.base_name()?);
    let base = from.map_or(base, str::to_string);
    let at = match env.tip_of(&base)? {
        Some(at) => Some(at),
        None => remote_copy(env, &base)?.map_or(Ok(None), |c| env.git.tip(&c))?,
    };
    if from.is_some() && at.is_none() {
        let why = format!("no branch `{base}` to start from");
        return Err(PawError::refused(why));
    }
    let known = at.clone().map(|at| Known {
        base: Some(at.clone()),
        from: Some(base.clone()),
        tip: at,
        nth: 1,
        on: None,
    });
    Ok((at.unwrap_or(base), known))
}

/// The record of a worktree that somebody else made.
fn adopted(
    env: &Env,
    branch: &str,
    kind: Option<String>,
    path: String,
    all: &[WorktreeRec],
) -> WorktreeRec {
    let ids: Vec<_> = all.iter().map(|r| r.id.clone()).collect();
    WorktreeRec {
        id: crate::core::provision::unique_id(branch, &ids),
        path,
        branch: branch.to_string(),
        kind,
        purpose: "adopted".into(),
        made_worktree: false,
        made_branch: false,
        slot: None,
        setup: None,
        at: env.clock.now(),
        start: env.tip_of(branch).ok().flatten(),
        pid: None,
    }
}

/// Sets up the worktree for `branch`, making the worktree (and the branch)
/// when there is none.
pub fn provision_branch(
    env: &Env,
    branch: &str,
    kind: Option<String>,
    from: Option<&str>,
) -> Result<(WorktreeRec, SetUp)> {
    let cfg = &env.loaded.config;
    let old = env.tip_of(branch)?.is_some() || remote_copy(env, branch)?.is_some();
    if from.is_some() && old {
        return Err(PawError::refused(format!(
            "{branch} is there already: `--from` says where a new branch starts"
        )));
    }
    let kind = kind.or_else(|| match cfg.type_of(branch) {
        TypeMatch::One(t, _) => Some(t),
        _ => None,
    });
    let mut all = Worktrees::load(&*env.store)?;
    let mut existing = env
        .git
        .worktrees()?
        .into_iter()
        .find(|w| [&w.branch, &w.stopped].contains(&&Some(branch.to_string())));
    if let Some(w) = existing.as_ref().filter(|w| w.stopped.is_some()) {
        return Err(PawError::refused(format!("{branch}: {}", stopped(&w.path))));
    }
    // One whose folder was deleted by hand goes the way `clean` takes it, so
    // its hook runs, and is made again.
    let mut before = None;
    if let Some(w) = existing.take_if(|w| !env.files.exists(&w.path)) {
        if !w.prunable {
            return Err(PawError::refused(format!(
                "{branch} is checked out in {}, which is gone, and git keeps it (is it locked, or on a disk that isn't there?): `git worktree remove` it first",
                w.path.display()
            )));
        }
        let path = w.path.display().to_string();
        before = all.list.iter().find(|r| r.path == path).cloned();
        match &before {
            Some(r) => tear_down(env, r, false, None)?,
            None => env.git.worktree_remove(&w.path, true)?,
        }
        all = Worktrees::load(&*env.store)?;
    }
    // Where it starts, before any work is done on it.
    let mut noted = fresh(env, branch)?;
    let rec = if let Some(w) = existing {
        if w.main {
            return Err(PawError::refused(format!(
                "{branch} is checked out in the main checkout; switch it to another branch first, or provision a different branch"
            )));
        }
        let path = w.path.display().to_string();
        all.list
            .iter()
            .find(|r| r.path == path)
            .cloned()
            .unwrap_or_else(|| adopted(env, branch, kind.clone(), path, &all.list))
    } else {
        let (id, path) = new_location(env, branch, "")?;
        let exists = env.tip_of(branch)?.is_some();
        // Someone's branch that is only on the remote so far: go on from there.
        let copy = remote_copy(env, branch)?;
        let theirs = copy.is_some();
        let start = if exists || theirs {
            copy
        } else {
            let (at, known) = new_start(env, kind.as_deref(), from)?;
            noted = known;
            Some(at)
        };
        env.git
            .worktree_add(&path, Some(branch), start.as_deref())?;
        let start = match before.as_ref().and_then(|r| r.start.clone()) {
            Some(s) => Some(s),
            None => env.tip_of(branch)?,
        };
        WorktreeRec {
            id,
            path: path.display().to_string(),
            branch: branch.to_string(),
            kind: before.as_ref().and_then(|r| r.kind.clone()),
            purpose: "provision".into(),
            made_worktree: true,
            made_branch: !(exists || theirs) || before.as_ref().is_some_and(|r| r.made_branch),
            slot: before.and_then(|r| r.slot),
            setup: None,
            at: env.clock.now(),
            start,
            pid: None,
        }
    };
    let rec = WorktreeRec {
        kind: kind.or(rec.kind.clone()),
        ..rec
    };
    if let Some(known) = noted {
        Starts::note(env, branch, known)?;
    }
    set_up(env, rec)
}

fn remove(env: &Env, path: &str, delete: bool, out: &mut Output) -> Result<Exit> {
    let want = canon(&env.cwd.join(path));
    let all = Worktrees::load(&*env.store)?;
    let Some(rec) = all
        .list
        .iter()
        .find(|r| canon(Path::new(&r.path)) == want)
        .cloned()
    else {
        // A harness may call its remove hook twice, or after deleting the
        // folder itself.
        if !env.files.exists(&want) {
            out.line(&format!("nothing to remove: {path} is already gone"));
            report(
                &WorktreeRec {
                    path: want.display().to_string(),
                    ..WorktreeRec::default()
                },
                &SetUp::default(),
                Some(&Gone::default()),
                out,
            );
            return Ok(Exit::Done);
        }
        return Err(PawError::refused(format!(
            "git-paw has no record of a worktree at {path}; `git paw status` lists the ones it set up"
        )));
    };
    if delete && env.files.exists(Path::new(&rec.path)) {
        let dirty = env.git.all_changes(Path::new(&rec.path))?;
        if !dirty.is_empty() {
            return Err(PawError::refused(format!(
                "{} has uncommitted changes ({}); commit or discard them first",
                rec.path,
                crate::util::names(&dirty)
            )));
        }
        if let Some(why) = at_risk(env, &rec)? {
            return Err(PawError::refused(format!("{} stays: {why}", rec.path)));
        }
    }
    let seen = env.tip_of(&rec.branch)?;
    let landed = super::clean::is_landed(env, &rec.branch, Some(&rec), false)?;
    let landed = landed.ok().flatten();
    tear_down(env, &rec, delete, Some(&[]))?;
    let mut gone = Gone::default();
    if delete {
        let tip = env.tip_of(&rec.branch)?;
        let followed = BranchRec::load(&*env.store, &rec.branch)?;
        let done = || {
            let at = tip.as_deref().unwrap_or_default();
            Ok::<_, PawError>(super::land::kept_for(env, &followed, at)?.is_none())
        };
        if let (Some(on), Some(at)) = (landed, &tip)
            && rec.made_branch
            && tip == seen
            && !lasting(env, &rec.branch)?
            && done()?
        {
            super::land::note_landed(env, &followed, at, on)?;
            gone.bring_back = super::deleted::delete(env, &rec.branch, at)?;
            gone.deleted_branch = true;
            super::clean::drop_record(env, followed, true, tip, false)?;
        }
    }
    out.line(&format!(
        "removed the setup of {} ({})",
        rec.path, rec.branch
    ));
    if delete {
        out.line(&if gone.deleted_branch {
            let back = gone.bring_back.as_ref();
            let back = back.map(|b| format!("; {b}")).unwrap_or_default();
            format!("deleted the worktree and its branch, which had landed{back}")
        } else {
            "deleted the worktree; kept the branch (not landed on its own target, not made by git-paw, or others land on it)".into()
        });
    }
    report(&rec, &SetUp::default(), Some(&gone), out);
    Ok(Exit::Done)
}

fn canon(p: &Path) -> PathBuf {
    p.canonicalize().unwrap_or_else(|_| p.to_path_buf())
}

fn report(rec: &WorktreeRec, done: &SetUp, gone: Option<&Gone>, out: &mut Output) {
    if gone.is_none() {
        let mut parts = Vec::new();
        if !done.copied.is_empty() {
            parts.push(format!("copied {}", done.copied.join(", ")));
        }
        if !done.linked.is_empty() {
            parts.push(format!("linked {}", done.linked.join(", ")));
        }
        if let Some(s) = done.slot {
            parts.push(format!("port slot {s}"));
        }
        if !done.env.is_empty() {
            let keys: Vec<String> = done.env.iter().map(|(k, v)| format!("{k}={v}")).collect();
            parts.push(format!(".env.local: {}", keys.join(" ")));
        }
        if done.hook_ran {
            parts.push("on_create ran".into());
        }
        let what = if parts.is_empty() {
            "nothing configured to set up".to_string()
        } else {
            parts.join("; ")
        };
        out.line(&format!(
            "{} on {}: {what}",
            if rec.made_worktree { "made" } else { "set up" },
            rec.branch
        ));
        if rec.made_branch {
            out.line(&format!("created branch {}", rec.branch));
        }
        out.line(&rec.path);
    }
    out.doc(&Doc {
        path: rec.path.clone(),
        branch: rec.branch.clone(),
        id: rec.id.clone(),
        branch_type: rec.kind.clone(),
        made_worktree: rec.made_worktree,
        made_branch: rec.made_branch,
        set_up: done,
        removed: gone.is_some(),
        gone: gone.unwrap_or(&Gone::default()),
    });
}

#[cfg(test)]
mod tests {
    use super::run;
    use crate::app::records::Worktrees;
    use crate::args::ProvisionArgs;
    use crate::testing::{Fakes, Repo, text};

    const CONFIG: &str = r#"version = 3
[branches.feature]
name = "feat/{name}"
[worktree]
env = { copy = [".env"] }
shared = ["cache"]
ports = { vars = ["PORT"], base = 3100, stride = 10 }
[worktree.hooks]
on_create = ["make-db", "{id}"]
on_remove = ["drop-db", "{id}"]
"#;

    fn repo() -> Repo {
        let r = Repo::new();
        r.write(".gitignore", ".env\ncache/\n.git-paw/worktrees/\n");
        r.config(CONFIG);
        r.write(".env", "KEY=main\n");
        r.write("cache/big", "x");
        r
    }

    fn provision(r: &Repo, f: &Fakes, branch: &str) -> crate::error::Result<std::path::PathBuf> {
        let (mut out, cap) = text();
        let args = ProvisionArgs {
            target: Some(branch.into()),
            ..ProvisionArgs::default()
        };
        run(&r.env(f), &args, &mut out)?;
        Ok(cap.stdout().lines().last().unwrap().into())
    }

    #[test]
    fn env_files_are_copies_that_a_second_run_leaves_alone_and_caches_are_links() {
        let (r, f) = (repo(), Fakes::default());
        let wt = provision(&r, &f, "feat/x").unwrap();
        assert!(!wt.join(".env").is_symlink());
        assert!(wt.join("cache").is_symlink());
        std::fs::write(wt.join(".env"), "KEY=mine\n").unwrap();
        assert_eq!(
            std::fs::read_to_string(r.dir.join(".env")).unwrap(),
            "KEY=main\n"
        );
        assert_eq!(provision(&r, &f, "feat/x").unwrap(), wt);
        assert_eq!(
            std::fs::read_to_string(wt.join(".env")).unwrap(),
            "KEY=mine\n",
            "what was edited there stays"
        );
    }

    #[test]
    fn a_worktree_whose_folder_was_deleted_is_made_again() {
        let (r, f) = (repo(), Fakes::default());
        let wt = provision(&r, &f, "feat/x").unwrap();
        r.git_in(&wt, &["commit", "-q", "--allow-empty", "-m", "work"]);
        let tip = r.tip("feat/x");
        std::fs::remove_dir_all(&wt).unwrap();
        let again = provision(&r, &f, "feat/x").unwrap();
        assert_eq!(r.git_in(&again, &["rev-parse", "HEAD"]), tip);
        assert_eq!(f.procs.ran(&["drop-db"]).len(), 1, "the old one is undone");
        assert_eq!(f.procs.ran(&["make-db"]).len(), 2);
        let env = r.env(&f);
        let all = Worktrees::load(&*env.store).unwrap();
        assert_eq!(all.list.len(), 1);
        assert!(all.list[0].made_branch, "`clean` still deletes the branch");
        assert_eq!(all.list[0].slot, Some(0));
    }

    #[test]
    fn a_deleted_worktree_git_keeps_is_not_replaced() {
        let (r, f) = (repo(), Fakes::default());
        let wt = provision(&r, &f, "feat/x").unwrap();
        r.git(&["worktree", "lock", wt.to_str().unwrap()]);
        std::fs::remove_dir_all(&wt).unwrap();
        let err = provision(&r, &f, "feat/x").unwrap_err();
        assert!(err.to_string().contains("which is gone"), "{err}");
    }

    #[test]
    fn remove_refuses_uncommitted_changes_and_a_folder_it_never_set_up() {
        let (r, f) = (repo(), Fakes::default());
        let wt = provision(&r, &f, "feat/x").unwrap();
        std::fs::write(wt.join("new.txt"), "x").unwrap();
        let remove = |path: &std::path::Path| {
            let (mut out, _cap) = text();
            let args = ProvisionArgs {
                remove: Some(path.display().to_string()),
                delete: true,
                ..ProvisionArgs::default()
            };
            run(&r.env(&f), &args, &mut out)
        };
        let err = remove(&wt).unwrap_err();
        assert!(err.to_string().contains("new.txt"), "{err}");
        assert!(wt.exists());
        let err = remove(r.tmp.path()).unwrap_err();
        assert!(err.to_string().contains("no record"), "{err}");
        std::fs::remove_file(wt.join("new.txt")).unwrap();
        remove(&wt).unwrap();
        assert!(!wt.exists());
        remove(&wt).unwrap();
    }

    #[test]
    fn a_worktree_made_again_keeps_its_ports_though_lower_ones_are_free() {
        let (r, f) = (repo(), Fakes::default());
        let first = provision(&r, &f, "feat/a").unwrap();
        let wt = provision(&r, &f, "feat/x").unwrap();
        let slot = || {
            let all = Worktrees::load(&*r.env(&f).store).unwrap();
            all.for_branch("feat/x").unwrap().slot
        };
        assert_eq!(slot(), Some(1));
        let (mut out, _cap) = text();
        let args = ProvisionArgs {
            remove: Some(first.display().to_string()),
            delete: true,
            ..ProvisionArgs::default()
        };
        run(&r.env(&f), &args, &mut out).unwrap();
        std::fs::remove_dir_all(&wt).unwrap();
        provision(&r, &f, "feat/x").unwrap();
        assert_eq!(slot(), Some(1));
    }

    #[test]
    fn a_worktree_beside_the_repository_is_one_record_under_every_command() {
        let r = Repo::new();
        let gated = crate::testing::GATED;
        r.config(&format!(
            "{gated}[worktree]\nlocation = \"../{{repo}}-{{id}}\"\n[worktree.hooks]\non_create = [\"setup\", \"{{purpose}}\"]\n"
        ));
        let f = Fakes::default();
        let wt = provision(&r, &f, "feat/x").unwrap();
        assert!(!wt.display().to_string().contains(".."), "{}", wt.display());
        r.git_in(&wt, &["commit", "-q", "--allow-empty", "-m", "work"]);
        let (mut out, _cap) = text();
        let args = crate::args::VerifyArgs {
            branches: vec!["feat/x".into()],
            ..crate::args::VerifyArgs::default()
        };
        crate::app::verify::run(&r.env(&f), &args, &mut out).unwrap();
        std::fs::remove_dir_all(&wt).unwrap();
        provision(&r, &f, "feat/x").unwrap();
        let all = Worktrees::load(&*r.env(&f).store).unwrap();
        assert_eq!(all.list.len(), 1, "{all:?}");
        let ran = f.procs.ran(&["setup"]);
        assert!(ran.iter().all(|argv| argv[1] == "task"), "{ran:?}");
    }
}
