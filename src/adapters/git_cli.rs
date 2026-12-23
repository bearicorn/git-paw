//! The [`Git`] port over the system's `git` command.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::error::{PawError, Result};
use crate::ports::{BranchInfo, Git, Lease, MergeTree, RebaseOutcome, Sha, WorktreeEntry};

/// Runs `git` in one repository.
pub struct SystemGit {
    /// The folder git runs in unless a call names a worktree.
    pub dir: PathBuf,
}

struct Out {
    code: i32,
    stdout: String,
    stderr: String,
}

impl SystemGit {
    /// A git for the repository containing `dir`.
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        SystemGit { dir: dir.into() }
    }

    #[allow(clippy::unused_self)]
    fn raw(&self, cwd: &Path, args: &[&str]) -> Result<Out> {
        let out = Command::new("git")
            .args(args)
            .current_dir(cwd)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_EDITOR", "true")
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .output()
            .map_err(|e| PawError::failed(format!("could not run git: {e}")))?;
        Ok(Out {
            code: out.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        })
    }

    fn run_in(&self, cwd: &Path, args: &[&str]) -> Result<String> {
        let out = self.raw(cwd, args)?;
        if out.code == 0 {
            Ok(out.stdout)
        } else {
            Err(PawError::failed(format!(
                "git {} failed: {}",
                args.join(" "),
                out.stderr.trim()
            )))
        }
    }

    fn run(&self, args: &[&str]) -> Result<String> {
        self.run_in(&self.dir, args)
    }

    fn conflicted(&self, wt: &Path) -> Result<Vec<String>> {
        let out = self.run_in(wt, &["diff", "--name-only", "--diff-filter=U"])?;
        Ok(out.lines().map(str::to_string).collect())
    }

    fn rebase_result(&self, wt: &Path, out: &Out) -> Result<RebaseOutcome> {
        if out.code == 0 {
            let head = self.run_in(wt, &["rev-parse", "HEAD"])?;
            return Ok(RebaseOutcome::Done(head.trim().to_string()));
        }
        if self.rebase_in_progress(wt)? {
            return Ok(RebaseOutcome::Conflict(self.conflicted(wt)?));
        }
        Err(PawError::failed(format!(
            "git rebase failed: {}",
            out.stderr.trim()
        )))
    }
}

fn parse_version(text: &str) -> Option<(u32, u32, u32)> {
    let word = text.split_whitespace().nth(2)?;
    let mut parts = word.split('.').map(|p| {
        p.chars()
            .take_while(char::is_ascii_digit)
            .collect::<String>()
            .parse::<u32>()
            .ok()
    });
    Some((
        parts.next()??,
        parts.next()??,
        parts.next().flatten().unwrap_or(0),
    ))
}

fn parse_worktrees(text: &str) -> Vec<WorktreeEntry> {
    let mut list = Vec::new();
    for (i, block) in text
        .split("\n\n")
        .filter(|b| !b.trim().is_empty())
        .enumerate()
    {
        let mut wt = WorktreeEntry {
            main: i == 0,
            ..WorktreeEntry::default()
        };
        for line in block.lines() {
            if let Some(p) = line.strip_prefix("worktree ") {
                wt.path = PathBuf::from(p);
            } else if let Some(h) = line.strip_prefix("HEAD ") {
                wt.head = Some(h.to_string());
            } else if let Some(b) = line.strip_prefix("branch ") {
                wt.branch = Some(b.trim_start_matches("refs/heads/").to_string());
            } else if line.starts_with("prunable") {
                wt.prunable = true;
            }
        }
        list.push(wt);
    }
    list
}

impl Git for SystemGit {
    fn version(&self) -> Result<(u32, u32, u32)> {
        let out = self.run(&["--version"])?;
        parse_version(&out).ok_or_else(|| PawError::failed(format!("unknown git version: {out}")))
    }

    fn main_checkout(&self, dir: &Path) -> Result<PathBuf> {
        let out = self.raw(
            dir,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )?;
        if out.code != 0 {
            return Err(PawError::refused(
                "not a git repository: run git-paw inside one".to_string(),
            ));
        }
        let common = PathBuf::from(out.stdout.trim());
        if common.file_name().is_some_and(|n| n == ".git") {
            return Ok(common.parent().map(Path::to_path_buf).unwrap_or(common));
        }
        // A bare repository or an unusual layout: fall back to the top level.
        let top = self.run_in(dir, &["rev-parse", "--show-toplevel"])?;
        Ok(PathBuf::from(top.trim()))
    }

    fn common_dir(&self) -> Result<PathBuf> {
        let out = self.run(&["rev-parse", "--path-format=absolute", "--git-common-dir"])?;
        Ok(PathBuf::from(out.trim()))
    }

    fn git_dir(&self, wt: &Path) -> Result<PathBuf> {
        let out = self.run_in(wt, &["rev-parse", "--path-format=absolute", "--git-dir"])?;
        Ok(PathBuf::from(out.trim()))
    }

    fn tip(&self, rev: &str) -> Result<Option<Sha>> {
        let spec = format!("{rev}^{{commit}}");
        let out = self.raw(&self.dir, &["rev-parse", "--verify", "--quiet", &spec])?;
        Ok((out.code == 0).then(|| out.stdout.trim().to_string()))
    }

    fn is_ancestor(&self, ancestor: &str, rev: &str) -> Result<bool> {
        let out = self.raw(&self.dir, &["merge-base", "--is-ancestor", ancestor, rev])?;
        match out.code {
            0 => Ok(true),
            1 => Ok(false),
            _ => Err(PawError::failed(format!(
                "git merge-base failed: {}",
                out.stderr.trim()
            ))),
        }
    }

    fn merge_base(&self, a: &str, b: &str) -> Result<Option<Sha>> {
        let out = self.raw(&self.dir, &["merge-base", a, b])?;
        Ok((out.code == 0).then(|| out.stdout.trim().to_string()))
    }

    fn ahead_behind(&self, a: &str, b: &str) -> Result<(usize, usize)> {
        let range = format!("{a}...{b}");
        let out = self.run(&["rev-list", "--left-right", "--count", &range])?;
        let mut nums = out
            .split_whitespace()
            .map(|n| n.parse::<usize>().unwrap_or(0));
        let behind = nums.next().unwrap_or(0);
        let ahead = nums.next().unwrap_or(0);
        Ok((ahead, behind))
    }

    fn merge_tree(&self, a: &str, b: &str) -> Result<MergeTree> {
        let out = self.raw(
            &self.dir,
            &[
                "merge-tree",
                "--write-tree",
                "--name-only",
                "--no-messages",
                a,
                b,
            ],
        )?;
        match out.code {
            0 => Ok(MergeTree {
                conflicts: Vec::new(),
            }),
            1 => Ok(MergeTree {
                conflicts: out
                    .stdout
                    .lines()
                    .skip(1)
                    .filter(|l| !l.is_empty())
                    .map(str::to_string)
                    .collect(),
            }),
            _ => Err(PawError::failed(format!(
                "git merge-tree failed: {}",
                out.stderr.trim()
            ))),
        }
    }

    fn show_file(&self, rev: &str, path: &str) -> Result<Option<String>> {
        let spec = format!("{rev}:{path}");
        let out = self.raw(&self.dir, &["show", &spec])?;
        Ok((out.code == 0).then_some(out.stdout))
    }

    fn changed_paths(&self, a: &str, b: &str) -> Result<Vec<String>> {
        let out = self.run(&["diff", "--name-only", a, b])?;
        Ok(out.lines().map(str::to_string).collect())
    }

    fn branches(&self) -> Result<Vec<BranchInfo>> {
        let out = self.run(&[
            "for-each-ref",
            "--format=%(refname:short)%00%(objectname)%00%(upstream:short)",
            "refs/heads",
        ])?;
        Ok(out
            .lines()
            .filter_map(|l| {
                let mut f = l.split('\0');
                let name = f.next()?.to_string();
                let tip = f.next()?.to_string();
                let up = f.next().filter(|u| !u.is_empty()).map(str::to_string);
                Some(BranchInfo {
                    name,
                    tip,
                    upstream: up,
                })
            })
            .collect())
    }

    fn remotes(&self) -> Result<Vec<String>> {
        Ok(self.run(&["remote"])?.lines().map(str::to_string).collect())
    }

    fn remote_default(&self, remote: &str) -> Result<Option<String>> {
        let head = format!("refs/remotes/{remote}/HEAD");
        let out = self.raw(&self.dir, &["symbolic-ref", "--quiet", "--short", &head])?;
        if out.code != 0 {
            return Ok(None);
        }
        let prefix = format!("{remote}/");
        Ok(out.stdout.trim().strip_prefix(&prefix).map(str::to_string))
    }

    fn fetch(&self, remote: &str, branches: &[String]) -> Result<()> {
        let mut args = vec![
            "fetch".to_string(),
            "--quiet".to_string(),
            remote.to_string(),
        ];
        for b in branches {
            args.push(format!("+refs/heads/{b}:refs/remotes/{remote}/{b}"));
        }
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let out = self.raw(&self.dir, &refs)?;
        if out.code == 0 {
            return Ok(());
        }
        // A branch the remote doesn't have makes the whole fetch fail: fetch
        // one by one and keep only real failures.
        for b in branches {
            let spec = format!("+refs/heads/{b}:refs/remotes/{remote}/{b}");
            let one = self.raw(&self.dir, &["fetch", "--quiet", remote, &spec])?;
            if one.code != 0 && !one.stderr.contains("couldn't find remote ref") {
                return Err(PawError::failed(format!(
                    "git fetch {remote} {b} failed: {}",
                    one.stderr.trim()
                )));
            }
        }
        Ok(())
    }

    fn worktrees(&self) -> Result<Vec<WorktreeEntry>> {
        Ok(parse_worktrees(&self.run(&[
            "worktree",
            "list",
            "--porcelain",
        ])?))
    }

    fn worktree_add(&self, path: &Path, branch: Option<&str>, start: Option<&str>) -> Result<()> {
        let p = path.to_string_lossy().to_string();
        let mut args = vec!["worktree", "add", "--quiet"];
        match (branch, start) {
            (Some(b), Some(s)) => args.extend(["-b", b, &p, s]),
            (Some(b), None) => args.extend([&p, b]),
            (None, Some(s)) => args.extend(["--detach", &p, s]),
            (None, None) => args.extend(["--detach", &p]),
        }
        self.run(&args).map(|_| ())
    }

    fn worktree_remove(&self, path: &Path, force: bool) -> Result<()> {
        let p = path.to_string_lossy().to_string();
        let mut args = vec!["worktree", "remove"];
        if force {
            args.push("--force");
        }
        args.push(&p);
        self.run(&args).map(|_| ())
    }

    fn worktree_prune(&self) -> Result<()> {
        self.run(&["worktree", "prune"]).map(|_| ())
    }

    fn dirty_paths(&self, wt: &Path) -> Result<Vec<String>> {
        let out = self.run_in(
            wt,
            &["status", "--porcelain=v1", "-z", "--untracked-files=normal"],
        )?;
        let mut paths = Vec::new();
        let mut fields = out.split('\0');
        while let Some(entry) = fields.next() {
            if entry.len() < 4 {
                continue;
            }
            let (code, path) = entry.split_at(3);
            paths.push(path.to_string());
            if code.starts_with('R') || code.starts_with('C') {
                fields.next();
            }
        }
        Ok(paths)
    }

    fn rebase(&self, wt: &Path, onto: &str, upstream: Option<&str>) -> Result<RebaseOutcome> {
        let out = match upstream {
            Some(up) => self.raw(wt, &["rebase", "--no-autostash", "--onto", onto, up])?,
            None => self.raw(wt, &["rebase", "--no-autostash", onto])?,
        };
        self.rebase_result(wt, &out)
    }

    fn rebase_continue(&self, wt: &Path, paths: &[String]) -> Result<RebaseOutcome> {
        let mut add = vec!["add", "--"];
        add.extend(paths.iter().map(String::as_str));
        self.run_in(wt, &add)?;
        let out = self.raw(wt, &["-c", "core.editor=true", "rebase", "--continue"])?;
        self.rebase_result(wt, &out)
    }

    fn rebase_abort(&self, wt: &Path) -> Result<()> {
        self.run_in(wt, &["rebase", "--abort"]).map(|_| ())
    }

    fn rebase_in_progress(&self, wt: &Path) -> Result<bool> {
        let dir = self.git_dir(wt)?;
        Ok(dir.join("rebase-merge").exists() || dir.join("rebase-apply").exists())
    }

    fn reset_hard(&self, wt: &Path, rev: &str) -> Result<()> {
        self.run_in(wt, &["reset", "--quiet", "--hard", rev])
            .map(|_| ())
    }

    fn checkout_detached(&self, wt: &Path, rev: &str) -> Result<()> {
        self.run_in(wt, &["checkout", "--quiet", "--detach", rev])
            .map(|_| ())
    }

    fn merge_ff(&self, wt: &Path, rev: &str) -> Result<()> {
        self.run_in(wt, &["merge", "--quiet", "--ff-only", rev])
            .map(|_| ())
    }

    fn update_ref(&self, name: &str, new: &str, expect: Option<&str>) -> Result<()> {
        match expect {
            Some(old) => self.run(&["update-ref", name, new, old]),
            None => self.run(&["update-ref", name, new]),
        }
        .map(|_| ())
    }

    fn delete_ref(&self, name: &str) -> Result<()> {
        self.run(&["update-ref", "-d", name]).map(|_| ())
    }

    fn create_branch(&self, name: &str, start: &str) -> Result<()> {
        self.run(&["branch", "--quiet", name, start]).map(|_| ())
    }

    fn delete_branch(&self, name: &str) -> Result<()> {
        self.run(&["branch", "--quiet", "-D", name]).map(|_| ())
    }

    fn push(
        &self,
        remote: &str,
        branch: &str,
        sha: &str,
        lease: &Lease,
        upstream: bool,
    ) -> Result<()> {
        let refspec = format!("{sha}:refs/heads/{branch}");
        let lease_arg = match lease {
            Lease::None => None,
            Lease::Expect(Some(old)) => Some(format!("--force-with-lease={branch}:{old}")),
            Lease::Expect(None) => Some(format!("--force-with-lease={branch}:")),
        };
        let mut args = vec!["push", "--quiet"];
        if let Some(l) = &lease_arg {
            args.push(l);
        }
        args.extend([remote, &refspec]);
        self.run(&args)?;
        if upstream {
            let up = format!("{remote}/{branch}");
            let fetch = format!("+refs/heads/{branch}:refs/remotes/{remote}/{branch}");
            self.run(&["fetch", "--quiet", remote, &fetch])?;
            self.run(&["branch", "--quiet", "--set-upstream-to", &up, branch])?;
        }
        Ok(())
    }

    fn delete_remote_branch(&self, remote: &str, branch: &str, expect: &str) -> Result<()> {
        let lease = format!("--force-with-lease={branch}:{expect}");
        let refspec = format!(":refs/heads/{branch}");
        self.run(&["push", "--quiet", &lease, remote, &refspec])
            .map(|_| ())
    }

    fn config_get(&self, key: &str) -> Result<Option<String>> {
        let out = self.raw(&self.dir, &["config", "--get", key])?;
        Ok((out.code == 0).then(|| out.stdout.trim().to_string()))
    }

    fn config_set(&self, key: &str, value: &str, worktree: Option<&Path>) -> Result<()> {
        match worktree {
            Some(wt) => self.run_in(wt, &["config", "--worktree", key, value]),
            None => self.run(&["config", key, value]),
        }
        .map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_version_with_vendor_suffixes() {
        assert_eq!(
            parse_version("git version 2.47.1 (Apple Git-154)\n"),
            Some((2, 47, 1))
        );
        assert_eq!(
            parse_version("git version 2.38.0.windows.1"),
            Some((2, 38, 0))
        );
        assert_eq!(parse_version("git version 2.40"), Some((2, 40, 0)));
        assert_eq!(parse_version("nonsense"), None);
    }

    #[test]
    fn reads_worktree_porcelain() {
        let text = "worktree /r\nHEAD aaa\nbranch refs/heads/main\n\nworktree /r/w\nHEAD bbb\ndetached\nprunable gitdir file points to non-existent location\n\n";
        let list = parse_worktrees(text);
        assert_eq!(list.len(), 2);
        assert!(list[0].main);
        assert_eq!(list[0].branch.as_deref(), Some("main"));
        assert_eq!(list[1].branch, None);
        assert!(list[1].prunable);
    }
}
