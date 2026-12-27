//! `git paw doctor`: git, the config, its commands, the host login, the
//! worktree folder, a moved clone, git-paw's own records, a killed `land`,
//! usage, and what v0.23.0 left behind; `--fix` repairs git-paw's own.

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;

use crate::app::leftovers::{self, Kind};
use crate::app::records::{RepoRec, Worktrees};
use crate::app::{Env, MIN_GIT};
use crate::args::DoctorArgs;
use crate::config::Mode;
use crate::config::check::Level;
use crate::error::{Exit, PawError, Result};
use crate::output::Output;
use crate::ports::RunOpts;
use crate::util::arg;

/// One finding.
#[derive(Debug, Clone, Serialize)]
pub struct Check {
    /// `ok`, `warning`, `error` or `fixed`.
    pub level: &'static str,
    /// What it is about.
    pub what: String,
    /// What was found, and the fix.
    pub detail: String,
}

/// The checks so far.
#[derive(Default)]
struct Checks(Vec<Check>);

impl Checks {
    fn add(&mut self, level: &'static str, what: &str, detail: impl Into<String>) {
        self.0.push(Check {
            level,
            what: what.to_string(),
            detail: detail.into(),
        });
    }
    fn ok(&mut self, what: &str, detail: impl Into<String>) {
        self.add("ok", what, detail);
    }
    fn warn(&mut self, what: &str, detail: impl Into<String>) {
        self.add("warning", what, detail);
    }
    fn fixed(&mut self, what: &str, detail: impl Into<String>) {
        self.add("fixed", what, detail);
    }
}

/// Runs `doctor`.
pub fn run(env: &Env, args: &DoctorArgs, out: &mut Output) -> Result<Exit> {
    let mut checks = Checks::default();
    let v = env.git.version()?;
    checks.ok(
        "git",
        format!(
            "{}.{}.{} (needs {}.{} or newer)",
            v.0, v.1, v.2, MIN_GIT.0, MIN_GIT.1
        ),
    );
    config_checks(env, &mut checks);
    commands(env, &mut checks);
    worktree_folder(env, args.fix, &mut checks)?;
    moved_clone(env, &mut checks);
    records(env, args.fix, &mut checks, out)?;
    v023(env, args.fix, &mut checks)?;
    usage(env, &mut checks);
    for c in &checks.0 {
        out.line(&format!("{:<8} {}: {}", c.level, c.what, c.detail));
    }
    let errors = checks.0.iter().filter(|c| c.level == "error").count();
    out.doc(&serde_json::json!({ "checks": checks.0, "errors": errors }));
    if errors > 0 {
        return Err(PawError::failed(format!("{errors} error(s)")));
    }
    Ok(Exit::Done)
}

fn config_checks(env: &Env, checks: &mut Checks) {
    for s in &env.loaded.sources {
        let state = match (&s.skipped, s.exists) {
            (Some(why), _) => format!("skipped: {why}"),
            (None, true) => format!(
                "version {}",
                s.version
                    .map_or_else(|| "none".to_string(), |v| v.to_string())
            ),
            (None, false) => "not found".into(),
        };
        checks.ok(
            &format!("config ({})", s.layer),
            format!("{} — {state}", s.location),
        );
    }
    if let Some(e) = &env.loaded.blocking {
        checks.add("error", "config", e.to_string());
    }
    for (layer, f) in &env.loaded.findings {
        let level = if f.level == Level::Note {
            "ok"
        } else {
            "warning"
        };
        checks.add(level, &format!("config ({layer})"), f.message.clone());
    }
    for n in &env.loaded.notes {
        checks.warn("config", n.clone());
    }
}

/// How long the host CLI may take to say whether it is logged in.
const LOGIN_LIMIT: Duration = Duration::from_secs(30);

/// What host mode loses when `[land] state` prints a request without a field.
const FIELDS: &[(&str, &str)] = &[
    (
        "id",
        "a merged request can't be told from an older one of the same branch",
    ),
    (
        "head",
        "commits you add after a merge can't be told from merged ones",
    ),
    ("review", "a push over an approved request isn't noted"),
    (
        "author",
        "a bare `land` can't tell a request someone else opened from yours",
    ),
    (
        "fork",
        "a request from a fork's branch of the same name can be taken for yours",
    ),
    (
        "target",
        "a stacked request isn't moved to the base after its parent merged",
    ),
];

/// Whether `[land] state` prints the fields host mode's protections need, as
/// far as its arguments show.
fn protections(state: &[String], checks: &mut Checks) {
    let all = state.join(" ");
    let named = |f: &str| {
        all.split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
            .any(|w| w == f)
    };
    if !FIELDS.iter().any(|(f, _)| named(f)) {
        checks.ok("[land] state",
            "its fields are not checked, since its arguments name none; host mode's protections need `id`, `head`, `review`, `author`, `fork` and `target`",
        );
        return;
    }
    for (f, lost) in FIELDS.iter().filter(|(f, _)| !named(f)) {
        checks.warn("[land] state", format!("prints no `{f}`: {lost}"));
    }
}

/// Each configured command's program is found, and the host login works.
fn commands(env: &Env, checks: &mut Checks) {
    if env.loaded.blocking.is_some() {
        checks.warn(
            "commands",
            "not checked: the config can't be used; fix it, then run `git paw doctor` again",
        );
        return;
    }
    let cfg = &env.loaded.config;
    let mut cmds: Vec<(String, Vec<String>)> = cfg
        .verify
        .checks
        .iter()
        .map(|(n, a)| (format!("check {n}"), a.clone()))
        .collect();
    for (name, c) in [
        ("[verify] setup", &cfg.verify.setup),
        ("on_create", &cfg.worktree.hooks.on_create),
        ("on_remove", &cfg.worktree.hooks.on_remove),
    ] {
        if let Some(c) = c {
            cmds.push((name.to_string(), c.clone()));
        }
    }
    if cfg.land.mode == Mode::Host {
        for (name, c) in [
            ("request", &cfg.land.request),
            ("state", &cfg.land.state),
            ("retarget", &cfg.land.retarget),
            ("login", &cfg.land.login),
        ] {
            match c {
                Some(c) => cmds.push((format!("[land] {name}"), c.clone())),
                None if name != "login" => checks.warn(
                    &format!("[land] {name}"),
                    "not set: set `host` or the command",
                ),
                None => {}
            }
        }
    }
    for (name, argv) in cmds {
        let Some(prog) = argv.first() else { continue };
        let found = if prog.contains('/') {
            let p = if Path::new(prog).is_absolute() {
                PathBuf::from(prog)
            } else {
                env.main.join(prog)
            };
            env.files.exists(&p)
        } else {
            env.procs.which(prog).is_some()
        };
        if found {
            checks.ok(&name, format!("`{prog}` found"));
        } else {
            checks.add(
                "error",
                &name,
                format!("`{prog}` not found on PATH; install it or fix the command"),
            );
        }
    }
    if cfg.land.mode != Mode::Host {
        return;
    }
    if let Some(state) = &cfg.land.state {
        protections(state, checks);
    }
    if let Some(login) = &cfg.land.login {
        let opts = RunOpts {
            cwd: Some(env.main.clone()),
            timeout: Some(LOGIN_LIMIT),
            ..RunOpts::default()
        };
        let ok = env.procs.run(login, &opts).is_ok_and(|r| r.ok());
        let cmd = login.join(" ");
        if ok {
            checks.ok("host login", format!("`{cmd}` passed"));
        } else {
            checks.warn(
                "host login",
                format!("`{cmd}` failed: log in to the host CLI"),
            );
        }
    }
}

/// The worktree folder, when inside the repository, is ignored by git.
fn worktree_folder(env: &Env, fix: bool, checks: &mut Checks) -> Result<()> {
    let loc = env
        .loaded
        .config
        .worktree
        .location
        .clone()
        .unwrap_or_else(|| crate::core::provision::DEFAULT_LOCATION.to_string());
    let folder = loc
        .split("{id}")
        .next()
        .unwrap_or("")
        .replace("{repo}", &crate::app::worktree::repo_name(env));
    let path = crate::app::worktree::place_for(env, &folder);
    let inside = path.starts_with(&env.main);
    if !inside {
        checks.ok(
            "worktree folder",
            format!("{} (outside the repository)", path.display()),
        );
        return Ok(());
    }
    let rel = path
        .strip_prefix(&env.main)
        .unwrap_or(&path)
        .display()
        .to_string();
    let probe = format!("{}/x", rel.trim_end_matches('/'));
    let ignored = env.git.is_ignored(&probe)?;
    if ignored {
        checks.ok("worktree folder", format!("{rel} is ignored by git"));
    } else if fix {
        crate::app::worktree::exclude(env, &format!("/{}/", rel.trim_end_matches('/')))?;
        checks.fixed(
            "worktree folder",
            format!("added /{rel}/ to .git/info/exclude"),
        );
    } else {
        checks.warn(
            "worktree folder",
            format!(
                "{rel} is not ignored: add `/{rel}/` to .gitignore, or run `git paw doctor --fix`"
            ),
        );
    }
    Ok(())
}

/// A local file or state folder left behind by a moved or re-cloned repository.
fn moved_clone(env: &Env, checks: &mut Checks) {
    let here = env.home.canonicalize().unwrap_or_else(|_| env.home.clone());
    let name = here.file_name().unwrap_or_default().to_string_lossy();
    let mine = env.places.local_file(&env.home);
    let dir = env.places.config.join("repos");
    for f in env.files.list_dir(&dir) {
        let fname = f
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        if f == mine || !fname.starts_with(&format!("{}-", crate::util::slug(&name))) {
            continue;
        }
        let text = env
            .files
            .read_file(&dir, &fname)
            .ok()
            .flatten()
            .unwrap_or_default();
        let clone = toml::from_str::<toml::Value>(&text)
            .ok()
            .and_then(|v| v.get("clone").and_then(|c| c.as_str()).map(PathBuf::from));
        if let Some(c) = clone.filter(|c| *c != here && !env.files.exists(c)) {
            checks.warn(
                "local config",
                format!(
                    "{} is for {}, which no longer exists; adopt it for this clone: mv '{}' '{}'",
                    f.display(),
                    c.display(),
                    f.display(),
                    mine.display()
                ),
            );
        }
    }
    let own = env.store.root();
    for d in env.files.list_dir(&env.places.state) {
        let Some(old) = repo_of(env, &d).map(PathBuf::from) else {
            continue;
        };
        if d == own
            || env.files.exists(&old)
            || old.file_name() != here.file_name()
            || !["worktrees.json", "branches"]
                .iter()
                .any(|f| env.files.exists(&d.join(f)))
        {
            continue;
        }
        checks.warn("state",
            format!(
                "{} holds git-paw's records for {}, which no longer exists. If that clone is this one now, before you land or clean anything here: run `git worktree repair`, copy that folder's `branches`, `landed.json`, `starts.json` and `given-up.json`, those it has, into {}, and run `git paw provision <branch>` for each worktree, which adopts it; if it isn't, delete that folder",
                d.display(),
                old.display(),
                own.display()
            ),
        );
    }
}

/// The repository a state folder is for.
fn repo_of(env: &Env, dir: &Path) -> Option<String> {
    let text = env.files.read_file(dir, "repo.json").ok().flatten()?;
    let rec: RepoRec = serde_json::from_str(&text).ok()?;
    Some(rec.path)
}

/// What v0.23.0 left behind: listed, or with `--fix` cleared.
fn v023(env: &Env, fix: bool, checks: &mut Checks) -> Result<()> {
    let mut left = leftovers::find(env)?;
    let deferred = env.loaded.old_version || env.loaded.skipped_v2_base;
    if fix && !left.is_empty() {
        for said in leftovers::clear(env, &left, deferred)? {
            checks.fixed("v0.23.0", said);
        }
        // What `--fix` leaves to the person is named once more: with the
        // records gone, nothing else will.
        left.retain(|l| matches!(l.kind, Kind::TmuxSession | Kind::SetupRule));
        left.extend(leftovers::find(env)?);
    }
    if left.is_empty() {
        checks.ok("v0.23.0 leftovers", "none");
    }
    for l in &left {
        checks.warn(
            "v0.23.0 leftover",
            format!("{}: {} — {}", l.kind.label(), l.what, l.way(deferred)),
        );
    }
    Ok(())
}

/// git-paw's records against git and the disk, and what a killed `land`
/// left; `--fix` repairs only these, and leaves a worktree that is gone to
/// `clean`, which runs its `on_remove` hook.
fn records(env: &Env, fix: bool, checks: &mut Checks, out: &mut Output) -> Result<()> {
    let journals = env.store.list("land")?.len();
    let scratch = super::land::dead_scratch(env)?;
    if journals + scratch.len() > 0 {
        if fix {
            for said in super::land::restore_killed(env, out)? {
                checks.fixed("killed land", said);
            }
        } else {
            checks.warn("killed land",
                format!(
                    "{journals} landing(s) that never finished (or still run) and {} scratch worktree(s) left — `git paw doctor --fix` (or the next `git paw land`) puts the branches back and removes the worktrees",
                    scratch.len()
                ),
            );
        }
    }
    let all = Worktrees::load(&*env.store)?;
    let git_wts = env.git.worktrees()?;
    let gone: Vec<_> = all
        .list
        .iter()
        .filter(|w| w.purpose != "scratch" && !env.files.exists(Path::new(&w.path)))
        .collect();
    for w in &gone {
        checks.warn("worktree record",
            format!(
                "{} ({}) is gone — `git paw clean {}` runs its on_remove hook, frees its port slot and drops the record",
                w.path,
                w.branch,
                arg(&w.branch)
            ),
        );
    }
    if gone.is_empty() {
        checks.ok(
            "worktree records",
            format!("{} recorded, all present", all.list.len()),
        );
    }
    let others = git_wts
        .iter()
        .filter(|g| g.prunable && !all.list.iter().any(|w| Path::new(&w.path) == g.path))
        .count();
    if others > 0 {
        checks.warn("git worktrees",
            format!(
                "{others} worktree(s) git-paw didn't make are gone, but git still lists them — `git worktree prune` drops them"
            ),
        );
    }
    Ok(())
}

/// How many times `land` landed a branch, or opened or updated a request, in
/// each of the last four weeks, per project.
fn usage(env: &Env, checks: &mut Checks) {
    let now = env.clock.now();
    let here = env.store.root().to_path_buf();
    let mut dirs = env.files.list_dir(&env.places.state);
    if !dirs.contains(&here) {
        dirs.push(here.clone());
    }
    for d in dirs {
        let text = |name: &str| {
            env.files
                .read_file(&d, name)
                .ok()
                .flatten()
                .unwrap_or_default()
        };
        let mut weeks = [0usize; 4];
        for line in text("usage.jsonl").lines() {
            let at = serde_json::from_str::<serde_json::Value>(line)
                .ok()
                .and_then(|v| v.get("at").and_then(serde_json::Value::as_u64));
            let week =
                at.and_then(|at| usize::try_from(now.saturating_sub(at) / (7 * 86_400)).ok());
            if let Some(n) = week.and_then(|w| weeks.get_mut(w)) {
                *n += 1;
            }
        }
        if d != here && weeks.iter().all(|n| *n == 0) {
            continue;
        }
        let project = if d == here {
            env.main.display().to_string()
        } else {
            repo_of(env, &d).unwrap_or_else(|| d.display().to_string())
        };
        checks.ok(
            "usage",
            format!(
                "{project}: {} landing(s) this week; {}, {} and {} in the three weeks before",
                weeks[0], weeks[1], weeks[2], weeks[3]
            ),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::run;
    use crate::app::Env;
    use crate::args::DoctorArgs;
    use crate::testing::{Fakes, GATED, Repo, exits, json};

    /// What `doctor` says, a line per check, with its error if it had one.
    fn doctor(env: &Env, fix: bool) -> String {
        let (mut out, cap) = json();
        let args = DoctorArgs {
            fix,
            ..DoctorArgs::default()
        };
        let _ = run(env, &args, &mut out);
        cap.json()["checks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| format!("{} {}: {}\n", c["level"], c["what"], c["detail"]).replace('"', ""))
            .collect()
    }

    #[test]
    fn a_config_that_cannot_be_read_stops_every_command_and_checks_nothing() {
        let r = Repo::new();
        r.config(GATED);
        let f = Fakes::default();
        // A folder where the file goes reads as neither there nor missing.
        std::fs::create_dir_all(r.env(&f).places.user_file()).unwrap();
        let env = r.env(&f);
        let err = env.loaded.require().unwrap_err().to_string();
        assert!(err.contains("can't be read"), "{err}");
        let said = doctor(&env, false);
        assert!(said.contains("warning commands: not checked"), "{said}");
        assert!(!said.contains("check test"), "{said}");
    }

    #[test]
    fn host_commands_are_checked_for_what_they_give_and_the_login() {
        let r = Repo::new();
        let host = |state: &str| {
            format!(
                "version = 3\n[land]\nmode = \"host\"\nrequest = [\"host\"]\nretarget = [\"host\"]\nlogin = [\"host\", \"auth\"]\nstate = {state}\n"
            )
        };
        r.config(&host(
            "[\"host\", \"--json\", \"state,id,head\", \"{branch}\"]",
        ));
        let f = Fakes::default();
        f.procs.on(&["host", "auth"], |_, _| exits(1, ""));
        let said = doctor(&r.env(&f), false);
        for lost in ["review", "author", "fork", "target"] {
            assert!(said.contains(&format!("prints no `{lost}`")), "{said}");
        }
        assert!(!said.contains("prints no `id`"), "{said}");
        assert!(said.contains("warning host login"), "{said}");
        r.config(&host("[\"./my-state\", \"{branch}\"]"));
        let said = doctor(&r.env(&Fakes::default()), false);
        assert!(said.contains("its fields are not checked"), "{said}");
        assert!(said.contains("ok host login"), "{said}");
    }

    #[test]
    fn a_moved_clones_records_are_named_with_the_way_to_keep_them() {
        let r = Repo::new();
        r.config(GATED);
        let f = Fakes::default();
        let old = r.env(&f).places.state.join("repo-0ld");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("worktrees.json"), "{}").unwrap();
        let was = |path: &std::path::Path| {
            let rec = serde_json::json!({ "version": 1, "path": path, "created_at": 1 });
            std::fs::write(old.join("repo.json"), rec.to_string()).unwrap();
        };
        was(&r.tmp.path().join("before/repo"));
        let said = doctor(&r.env(&f), false);
        assert!(said.contains("git worktree repair"), "{said}");
        assert!(
            ["landed.json", "starts.json", "given-up.json"]
                .iter()
                .all(|f| said.contains(f)),
            "{said}"
        );
        // One whose worktrees another tool made has only branches to its name.
        std::fs::remove_file(old.join("worktrees.json")).unwrap();
        assert!(!doctor(&r.env(&f), false).contains("git worktree repair"));
        std::fs::create_dir_all(old.join("branches")).unwrap();
        let said = doctor(&r.env(&f), false);
        assert!(said.contains("git worktree repair"), "{said}");
        // Another clone with the same folder name, still there, is no concern.
        let other = r.tmp.path().join("other/repo");
        std::fs::create_dir_all(&other).unwrap();
        was(&other);
        let said = doctor(&r.env(&f), false);
        assert!(!said.contains("git worktree repair"), "{said}");
    }

    #[test]
    fn usage_counts_each_landing_in_its_week() {
        let r = Repo::new();
        r.config(GATED);
        r.branch("feat/a", "a.txt", "a\n");
        let f = Fakes::default();
        let (mut out, _cap) = crate::testing::text();
        let args = crate::args::LandArgs {
            branches: vec!["feat/a".into()],
            ..crate::args::LandArgs::default()
        };
        crate::app::land::run(&r.env(&f), &args, &mut out).unwrap();
        let said = doctor(&r.env(&f), false);
        assert!(
            said.contains("1 landing(s) this week; 0, 0 and 0"),
            "{said}"
        );
        f.clock.0.set(f.clock.0.get() + 8 * 86_400);
        let said = doctor(&r.env(&f), false);
        assert!(
            said.contains("0 landing(s) this week; 1, 0 and 0"),
            "{said}"
        );
    }

    #[test]
    fn the_local_file_of_a_clone_that_moved_is_named() {
        let r = Repo::new();
        r.config(GATED);
        let f = Fakes::default();
        let env = r.env(&f);
        let mine = env.places.local_file(&env.main);
        let dir = mine.parent().unwrap();
        std::fs::create_dir_all(dir).unwrap();
        let old = dir.join("repo-0ld.toml");
        let clone = r.tmp.path().join("before/repo");
        let text = format!("version = 3\nclone = \"{}\"\n", clone.display());
        std::fs::write(&old, text).unwrap();
        let said = doctor(&env, false);
        let how = format!("mv '{}' '{}'", old.display(), mine.display());
        assert!(said.contains(&how), "{said}");
        std::fs::create_dir_all(&clone).unwrap();
        assert!(!doctor(&env, false).contains(&how), "it is still there");
    }
}
