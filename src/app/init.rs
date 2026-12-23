//! `git paw init`: writes a version 3 config, the repository's file or with
//! `--local` this clone's, keeping version 2 files, the user-level one
//! included, as `config.v2.toml`.

use std::path::Path;

use crate::app::Env;
use crate::args::InitArgs;
use crate::config::{REPO_FILE, VERSION, v2};
use crate::error::{Exit, PawError, Result};
use crate::output::Output;

/// The line for a project's `AGENTS.md`, or the file its harness reads.
pub const AGENTS_LINE: &str = "Branches in this repository are landed by git-paw: commit your work, run the quick checks, and leave rebasing and pushing to git-paw (`git paw help agents`).";

const TEMPLATE: &str = r#"version = 3

# Branch types: which branches git-paw lands, from where and onto what.
[branches.feature]
name = "feat/{name}"
# base = "main"                      # where it starts; the default branch when unset
# land = "main"                      # where it lands; `base` when unset

[branches.fix]
name = "fix/{name}"

[worktree]
# location = ".git-paw/worktrees"    # or "../{repo}-{id}", beside the repository
# env      = { copy = [".env"] }     # copied into each worktree, never linked
# shared   = [".yarn/cache"]         # linked to the main checkout's copy
# ports    = { vars = ["PORT"], base = 3100, stride = 10 }
# hooks    = { on_create = ["./scripts/wt-db", "create", "{id}"], on_remove = ["./scripts/wt-db", "drop", "{id}"] }

# Named checks. `gate` runs once, on the commit that lands; `quick` is what an
# agent runs before it stops. Every command is an argument list: no shell.
[verify]
quick = []
gate  = []                           # name the checks that must pass, such as ["lint", "test"]
# timeout  = "30m"
# setup    = ["npm", "ci"]           # before the first check in a worktree
# setup_on = ["package-lock.json"]   # and again after a rebase changes one of these

[verify.checks]
# lint = ["just", "lint"]
# test = ["just", "test"]

[land]
mode = "local"                       # or "host": push, open one request per branch, follow it
# ticks  = ["openspec/changes/*/tasks.md"]   # checkbox files; by default every tasks.md
# remote = "origin"
# host   = "github"                  # or "gitlab": fills request, state, retarget and login
# checks = "gate"                    # host mode: or "quick", or "none" when the request's CI is the gate

[guards]
# provisioned = false                # refuse pushes and foreign-branch commits in provisioned worktrees
"#;

/// Runs `init`.
pub fn run(env: &Env, args: &InitArgs, out: &mut Output) -> Result<Exit> {
    let local = if args.local {
        true
    } else if env.ask.can_ask() {
        let choice = env.ask.choice(
            "Where should the config go?",
            &[
                "the repository's .git-paw/config.toml: the whole team gets it once you commit it on the base branch",
                "this clone's local file: serves only you, at once, with nothing to commit",
            ],
        );
        match choice {
            Some(1) => true,
            Some(_) => false,
            None => return Err(PawError::refused("nothing written")),
        }
    } else {
        out.note("writing the repository's file; `git paw init --local` writes this clone's local file instead");
        false
    };
    let (dir, name) = if local {
        let file = env.places.local_file(&env.main);
        (
            file.parent().map(Path::to_path_buf).unwrap_or_default(),
            name_of(&file),
        )
    } else {
        (env.main.join(".git-paw"), "config.toml".to_string())
    };
    // Only links above the path asked about count, so ask about one below the file.
    if !local && !env.files.within(&env.main, &format!("{REPO_FILE}/x")) {
        return Err(PawError::refused(format!(
            "{} leads out of this repository through a symlink; git-paw does not read or write its config there: remove the link, or use `git paw init --local`",
            dir.join(&name).display()
        )));
    }
    let old = old_text(env, &dir, &name)?;
    let users = move_user_files(env, out)?;
    let old = match old {
        Found::Current if users => {
            out.line(&format!(
                "{} is version 3 already",
                dir.join(&name).display()
            ));
            return Ok(Exit::Done);
        }
        Found::Current => {
            return Err(PawError::refused(format!(
                "{} is already version 3: edit it, then `git paw config check`",
                dir.join(&name).display()
            )));
        }
        Found::Old(t) => Some(t),
        Found::None => None,
    };
    if let Some(text) = old {
        keep_v2(env, &dir, &name, &text, out)?;
    }
    if local {
        write_local(env, &dir, &name, out)
    } else {
        write_repo(env, out)
    }
}

fn name_of(file: &Path) -> String {
    file.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .to_string()
}

fn version_of(v: &toml::Value) -> Option<i64> {
    v.get("version")?.as_integer()
}

/// What `init` finds where a config goes.
enum Found {
    /// No file.
    None,
    /// A file from v0.23.0 or earlier.
    Old(String),
    /// A version 3 file.
    Current,
}

/// The file there now. One that isn't valid TOML is refused: it is no
/// version 2 config to move aside, and moving it would hide the person's own
/// edits.
fn old_text(env: &Env, dir: &Path, name: &str) -> Result<Found> {
    let Some(text) = env.files.read_file(dir, name)? else {
        return Ok(Found::None);
    };
    let file = dir.join(name);
    let v: toml::Value = toml::from_str(&text).map_err(|e| {
        PawError::refused(format!(
            "{} isn't valid TOML ({}); fix it, or move it away, then run `git paw init` again",
            file.display(),
            e.message()
        ))
    })?;
    match version_of(&v) {
        Some(VERSION) => Ok(Found::Current),
        Some(n) if n > VERSION => Err(PawError::refused(format!(
            "{} is config version {n}; this git-paw reads version {VERSION}: upgrade git-paw",
            file.display()
        ))),
        _ => Ok(Found::Old(text)),
    }
}

/// Moves the user-level files of v0.23.0 aside, and says whether there were
/// any. This release needs none in their place.
fn move_user_files(env: &Env, out: &mut Output) -> Result<bool> {
    let mut files = vec![env.places.user_file(), env.places.v023_config.clone()];
    files.dedup();
    let mut moved = false;
    for file in files {
        let dir = file.parent().unwrap_or(Path::new("/"));
        if let Found::Old(text) = old_text(env, dir, &name_of(&file))? {
            keep_v2(env, dir, &name_of(&file), &text, out)?;
            env.files.remove_path(&file)?;
            moved = true;
        }
    }
    Ok(moved)
}

/// Keeps a version 2 file under another name and lists what to carry over.
fn keep_v2(env: &Env, dir: &Path, name: &str, text: &str, out: &mut Output) -> Result<()> {
    let old = dir.join(name.replace(".toml", ".v2.toml"));
    if env.files.exists(&old) {
        return Err(PawError::refused(format!(
            "{} already exists; move it away first",
            old.display()
        )));
    }
    env.files.write_file(dir, &name_of(&old), text)?;
    out.line(&format!(
        "kept {} as {}",
        dir.join(name).display(),
        old.display()
    ));
    let lines = toml::from_str(text).map_or_else(|_| Vec::new(), |v| v2::carry_over(&v));
    if !lines.is_empty() {
        out.line("carry over by hand what you still need, then delete it:");
        for l in lines {
            out.line(&format!("  {l}"));
        }
    }
    Ok(())
}

fn write_repo(env: &Env, out: &mut Output) -> Result<Exit> {
    env.files.write_file(&env.main, REPO_FILE, TEMPLATE)?;
    let ignore = env
        .files
        .read_file(&env.main, ".gitignore")?
        .unwrap_or_default();
    let mut changed = vec![REPO_FILE.to_string()];
    if !ignore.lines().any(|l| l.trim() == "/.git-paw/worktrees/") {
        let mut text = ignore;
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str("/.git-paw/worktrees/\n");
        env.files.write_file(&env.main, ".gitignore", &text)?;
        changed.push(".gitignore".into());
    }
    out.line(&format!("wrote {}", changed.join(" and ")));
    out.line("fill in [verify.checks] and the gate, then commit it on the base branch:");
    out.line(&format!(
        "  git add {} && git commit -m \"chore: add the git-paw config\"",
        changed.join(" ")
    ));
    out.line("add this line to AGENTS.md, or the file your harness's agents read:");
    out.line(&format!("  {AGENTS_LINE}"));
    out.line("then: git paw land --dry-run");
    Ok(Exit::Done)
}

fn write_local(env: &Env, dir: &Path, name: &str, out: &mut Output) -> Result<Exit> {
    let file = dir.join(name);
    // An uncommitted repository file moves to the local file.
    let wt = env.files.read_file(&env.main, REPO_FILE)?;
    let moved = wt.filter(|t| {
        env.loaded.uncommitted && toml::from_str(t).is_ok_and(|v| version_of(&v) == Some(VERSION))
    });
    let body = moved.clone().unwrap_or_else(|| TEMPLATE.to_string());
    let clone = env.main.canonicalize().unwrap_or_else(|_| env.main.clone());
    let body = body.replacen(
        "version = 3\n",
        &format!("version = 3\nclone = {:?}\n", clone.display().to_string()),
        1,
    );
    env.files.write_file(dir, name, &body)?;
    if moved.is_some() && env.git.show_file("HEAD", REPO_FILE)?.is_none() {
        env.files.remove_path(&env.main.join(REPO_FILE))?;
        out.line(&format!(
            "moved the uncommitted {REPO_FILE} to the local file"
        ));
    }
    crate::app::worktree::exclude(env, "/.git-paw/worktrees/")?;
    out.line(&format!("wrote {}", file.display()));
    out.line("it serves only this clone, at once; fill in [verify.checks] and the gate");
    out.line("add this line to AGENTS.md, or the file your harness's agents read:");
    out.line(&format!("  {AGENTS_LINE}"));
    out.line("then: git paw land --dry-run");
    Ok(Exit::Done)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_template_is_a_clean_version_3_config() {
        let v: toml::Value = toml::from_str(TEMPLATE).unwrap();
        assert_eq!(v.get("version").and_then(toml::Value::as_integer), Some(3));
        assert!(crate::config::check::check_value_tree(&v).is_empty());
        let _: crate::config::Config = toml::from_str(TEMPLATE).unwrap();
    }

    #[test]
    fn only_a_config_nobody_committed_moves_to_the_local_file() {
        for committed in [true, false] {
            let r = crate::testing::Repo::new();
            if committed {
                r.config(crate::testing::GATED);
            }
            let edited = format!("{}# edited\n", crate::testing::GATED);
            r.write(REPO_FILE, &edited);
            let f = crate::testing::Fakes::default();
            let (mut out, _cap) = crate::testing::text();
            let local = crate::args::InitArgs { local: true };
            super::run(&r.env(&f), &local, &mut out).unwrap();
            assert_eq!(r.dir.join(REPO_FILE).exists(), committed);
            let file = r.env(&f).places.local_file(&r.dir);
            assert!(std::fs::read_to_string(file).unwrap().contains("# edited"));
        }
    }

    #[test]
    fn a_file_that_is_not_toml_is_left_where_it_is() {
        let r = crate::testing::Repo::new();
        r.write(".git-paw/config.toml", "version = 3\n[verify\n");
        let f = crate::testing::Fakes::default();
        let (mut out, _cap) = crate::testing::text();
        let err = super::run(&r.env(&f), &crate::args::InitArgs::default(), &mut out).unwrap_err();
        assert_eq!(err.code(), 2);
        assert!(err.to_string().contains("isn't valid TOML"), "{err}");
        assert!(!r.dir.join(".git-paw/config.v2.toml").exists());
    }

    #[test]
    fn a_user_level_version_2_file_moves_aside_and_commands_work_again() {
        let r = crate::testing::Repo::new();
        r.config(crate::testing::GATED);
        let f = crate::testing::Fakes::default();
        let places = r.env(&f).places;
        for file in [places.user_file(), places.v023_config.clone()] {
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, "default_cli = \"claude\"\n").unwrap();
        }
        let env = r.env(&f);
        let why = env.loaded.require().unwrap_err().to_string();
        assert!(why.contains("git paw init"), "{why}");
        // The repository's own file is version 3, and stays.
        let (mut out, cap) = crate::testing::text();
        super::run(&env, &crate::args::InitArgs::default(), &mut out).unwrap();
        let said = cap.stdout();
        assert!(said.contains("default_cli -> v0.25.0"), "{said}");
        for file in [places.user_file(), places.v023_config] {
            assert!(!file.exists() && file.with_file_name("config.v2.toml").exists());
        }
        let env = r.env(&f);
        env.loaded.require().unwrap();
        let err = super::run(&env, &crate::args::InitArgs::default(), &mut out).unwrap_err();
        assert!(err.to_string().contains("already version 3"), "{err}");
    }

    #[test]
    fn a_config_from_a_newer_release_is_not_moved_aside() {
        let r = crate::testing::Repo::new();
        r.write(".git-paw/config.toml", "version = 4\n");
        let f = crate::testing::Fakes::default();
        let (mut out, _cap) = crate::testing::text();
        let err = super::run(&r.env(&f), &crate::args::InitArgs::default(), &mut out).unwrap_err();
        assert!(err.to_string().contains("upgrade git-paw"), "{err}");
        assert!(!r.dir.join(".git-paw/config.v2.toml").exists());
    }

    #[test]
    fn a_git_paw_folder_that_links_out_of_the_repository_is_not_written_to() {
        let r = crate::testing::Repo::new();
        let theirs = r.tmp.path().join("theirs");
        std::fs::create_dir_all(&theirs).unwrap();
        std::fs::write(theirs.join("config.toml"), "version = 2\n").unwrap();
        std::os::unix::fs::symlink(&theirs, r.dir.join(".git-paw")).unwrap();
        let f = crate::testing::Fakes::default();
        let (mut out, _cap) = crate::testing::text();
        let err = super::run(&r.env(&f), &crate::args::InitArgs::default(), &mut out).unwrap_err();
        assert_eq!(err.code(), 2, "{err}");
        let left: Vec<_> = std::fs::read_dir(&theirs).unwrap().collect();
        assert_eq!(left.len(), 1, "{left:?}");
        let text = std::fs::read_to_string(theirs.join("config.toml")).unwrap();
        assert_eq!(text, "version = 2\n");
        // Nor is a file somewhere else copied in through a link to it.
        std::fs::remove_file(r.dir.join(".git-paw")).unwrap();
        std::fs::create_dir(r.dir.join(".git-paw")).unwrap();
        let link = r.dir.join(".git-paw/config.toml");
        std::os::unix::fs::symlink(theirs.join("config.toml"), link).unwrap();
        let (mut out, _cap) = crate::testing::text();
        let err = super::run(&r.env(&f), &crate::args::InitArgs::default(), &mut out).unwrap_err();
        assert_eq!(err.code(), 2, "{err}");
        assert!(!r.dir.join(".git-paw/config.v2.toml").exists());
    }
}
