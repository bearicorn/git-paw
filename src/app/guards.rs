//! `[guards] provisioned`: a worktree `provision` sets up gets a hooks
//! folder of git-paw's, through per-worktree config, that refuses a push
//! (`[guards] push`) and a commit on any branch but the worktree's own
//! (`[guards] branch`), then runs the project's own hook. Nothing in the
//! repository's shared config changes but `extensions.worktreeConfig`.

use std::path::Path;

use crate::app::Env;
use crate::error::Result;

const PRE_PUSH: &str = r#"#!/bin/sh
echo "git-paw: this worktree doesn't push; \`git paw land\` pushes its branch for you" >&2
exit 1
"#;

const PRE_COMMIT: &str = r#"#!/bin/sh
want=$(git config --worktree --get paw.branch)
have=$(git symbolic-ref --short -q HEAD)
if [ -n "$want" ] && [ "$have" != "$want" ]; then
  echo "git-paw: this worktree commits only on $want (HEAD is ${have:-detached}); switch back with: git switch $want" >&2
  exit 1
fi
"#;

/// Runs the project's own hook of the same name, wherever its config keeps them.
const CHAIN: &str = r#"
hooks=$(git config --local --get core.hooksPath)
case "$hooks" in
  "") hooks="$(git rev-parse --git-common-dir)/hooks" ;;
  /*) ;;
  *) hooks="$(git rev-parse --show-toplevel)/$hooks" ;;
esac
name=$(basename "$0")
if [ -x "$hooks/$name" ]; then exec "$hooks/$name" "$@"; fi
exit 0
"#;

/// Hooks that only chain to the project's.
const PASS_THROUGH: &[&str] = &[
    "commit-msg",
    "prepare-commit-msg",
    "post-commit",
    "post-checkout",
    "post-merge",
    "pre-rebase",
    "post-rewrite",
    "pre-merge-commit",
    "pre-auto-gc",
];

/// Writes git-paw's hooks folder in the state folder and points the worktree
/// at it.
pub fn install(env: &Env, wt: &Path, branch: &str) -> Result<()> {
    let dir = env.store.root().join("hooks");
    let g = &env.loaded.config.guards;
    // `push = false` or `branch = false` leaves that hook only chaining to
    // the project's own.
    let pre_push = if g.push {
        PRE_PUSH.to_string()
    } else {
        format!("#!/bin/sh{CHAIN}")
    };
    let pre_commit = if g.branch {
        format!("{PRE_COMMIT}{CHAIN}")
    } else {
        format!("#!/bin/sh{CHAIN}")
    };
    let mut hooks: Vec<(&str, String)> = vec![("pre-push", pre_push), ("pre-commit", pre_commit)];
    for h in PASS_THROUGH {
        hooks.push((h, format!("#!/bin/sh{CHAIN}")));
    }
    for (name, text) in hooks {
        env.files.write_file(&dir, name, &text)?;
        env.files.make_executable(&dir.join(name))?;
    }
    env.git
        .config_set("extensions.worktreeConfig", "true", None)?;
    env.git
        .config_set("core.hooksPath", &dir.display().to_string(), Some(wt))?;
    env.git.config_set("paw.branch", branch, Some(wt))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::args::ProvisionArgs;
    use crate::testing::{Fakes, Repo, text};

    fn provisioned(config: &str) -> (Repo, std::path::PathBuf) {
        let r = Repo::new();
        r.config(config);
        let f = Fakes::default();
        let (mut out, cap) = text();
        let args = ProvisionArgs {
            target: Some("feat/x".into()),
            ..ProvisionArgs::default()
        };
        crate::app::provision::run(&r.env(&f), &args, &mut out).unwrap();
        let wt = std::path::PathBuf::from(cap.stdout().lines().last().unwrap());
        (r, wt)
    }

    fn commits_on_another_branch(r: &Repo, wt: &std::path::Path) -> bool {
        r.git_in(wt, &["switch", "-q", "-c", "other"]);
        std::process::Command::new("git")
            .args(["commit", "-q", "--allow-empty", "-m", "x"])
            .current_dir(wt)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .status()
            .unwrap()
            .success()
    }

    #[test]
    fn the_branch_guard_refuses_a_commit_elsewhere_unless_turned_off() {
        let (r, wt) = provisioned("version = 3\n[guards]\nprovisioned = true\n");
        assert!(!commits_on_another_branch(&r, &wt));
        let (r, wt) = provisioned("version = 3\n[guards]\nprovisioned = true\nbranch = false\n");
        assert!(commits_on_another_branch(&r, &wt));
    }

    #[test]
    fn a_guarded_worktree_still_runs_the_projects_own_hooks() {
        use std::os::unix::fs::PermissionsExt;
        let (r, wt) = provisioned("version = 3\n[guards]\nprovisioned = true\n");
        let ran = r.tmp.path().join("ran");
        for hook in ["pre-commit", "commit-msg"] {
            let rel = format!(".git/hooks/{hook}");
            r.write(
                &rel,
                &format!("#!/bin/sh\necho {hook} >> '{}'\n", ran.display()),
            );
            let mode = std::fs::Permissions::from_mode(0o755);
            std::fs::set_permissions(r.dir.join(rel), mode).unwrap();
        }
        r.git_in(&wt, &["commit", "-q", "--allow-empty", "-m", "x"]);
        let ran = std::fs::read_to_string(ran).unwrap();
        assert_eq!(ran, "pre-commit\ncommit-msg\n");
    }
}
