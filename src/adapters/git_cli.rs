//! The [`Git`] port over the system's `git` command.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;

use crate::adapters::REPO_VARS;
use crate::adapters::clock_sys::awake_now;
use crate::adapters::procs_unix::{Pump, Signals, drain};
use crate::error::{PawError, Result};
use crate::ports::{
    BranchInfo, Commit, Git, Lease, MergeTree, RebaseOutcome, Sha, Step, WorktreeEntry,
};

/// Runs `git` in one repository.
pub struct SystemGit {
    /// The folder git runs in unless a call names a worktree.
    pub dir: PathBuf,
    /// Variables set for every git it runs; tests seal git's global config
    /// and identity with them.
    pub env: Vec<(String, String)>,
    /// The signals that stop a git waiting on a remote.
    pub signals: Signals,
}

/// How long git may wait on a remote before git-paw gives up.
const REMOTE_LIMIT: Duration = Duration::from_mins(10);
/// The same for a git that runs the project's own programs: a pre-push or
/// post-checkout hook, or a commit signer that waits for a touch.
const HOOK_LIMIT: Duration = Duration::from_mins(60);

/// What git's log calls a rebase of git-paw's.
const REBASE: &str = "git-paw rebase";

struct Out {
    code: i32,
    stdout: String,
    stderr: String,
}

impl SystemGit {
    /// A git for the repository containing `dir`.
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        SystemGit {
            dir: dir.into(),
            env: Vec::new(),
            signals: Signals::default(),
        }
    }

    /// The commits `git log` gives for these tips and arguments.
    fn log_commits(&self, tips: &[Sha], more: &[&str]) -> Result<Vec<Commit>> {
        if tips.is_empty() {
            return Ok(Vec::new());
        }
        let format = "--format=%H%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%ct%x1f%s";
        let mut args = vec!["log", "--ignore-missing", format];
        let tips: std::collections::BTreeSet<&str> = tips.iter().map(String::as_str).collect();
        args.extend(tips);
        args.extend(more);
        args.push("--");
        let commit = |l: &str| {
            let mut parts = l.splitn(7, '\u{1f}').map(str::to_string);
            let mut next = || parts.next();
            let (sha, under, author) = (next()?, next()?, next()?);
            let (email, at, written, subject) = (next()?, next()?, next()?, next()?);
            Some(Commit {
                sha,
                under: under.split_whitespace().map(Into::into).collect(),
                by: format!("{author} <{email}> {at}"),
                author,
                email,
                at: at.parse().unwrap_or_default(),
                written: written.parse().unwrap_or_default(),
                subject,
            })
        };
        Ok(self.run(&args)?.lines().filter_map(commit).collect())
    }

    fn command(&self, cwd: &Path, args: &[&str]) -> Command {
        let mut cmd = Command::new("git");
        for v in REPO_VARS {
            cmd.env_remove(v);
        }
        // With `log.showSignature` on, signatures come between the lines read.
        let sub = args.iter().position(|a| !a.starts_with("--"));
        let (first, rest) = args.split_at(sub.map_or(0, |i| i + 1));
        let logs = matches!(first.last(), Some(&("log" | "show")));
        cmd.args(first)
            .args(logs.then_some("--no-show-signature"))
            .args(rest)
            .envs(self.env.iter().map(|(k, v)| (k, v)))
            .current_dir(cwd)
            .env("GIT_TERMINAL_PROMPT", "0")
            // Reading status must not rewrite a worktree's index: that bumps
            // its newest change and makes it look in use.
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_EDITOR", "true")
            .env("LC_ALL", "C")
            .stdin(Stdio::null());
        cmd
    }

    fn raw(&self, cwd: &Path, args: &[&str]) -> Result<Out> {
        let out = self
            .command(cwd, args)
            .output()
            .map_err(|e| PawError::failed(format!("could not run git: {e}")))?;
        Ok(Out {
            code: out.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        })
    }

    /// Runs a git that may wait on something else, a remote or a program of
    /// the project's: stopped once `limit` has passed, or a signal arrived. It
    /// stays in git-paw's process group, so ssh can ask for a passphrase at
    /// the terminal. One that moves the target's own checkout is left to end
    /// (`stoppable` is false): half of it would be worse than a wait.
    fn waiting(&self, cwd: &Path, args: &[&str], limit: Duration, stoppable: bool) -> Result<Out> {
        let mut child = self
            .command(cwd, args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| PawError::failed(format!("could not run git: {e}")))?;
        let out = child.stdout.take().map(|s| Pump::start(s, None));
        let err = child.stderr.take().map(|s| Pump::start(s, None));
        let started = awake_now();
        let stop = loop {
            if let Some(status) = child.try_wait()? {
                let pumps: Vec<&Pump> = out.iter().chain(&err).collect();
                drain(&pumps, None);
                return Ok(Out {
                    code: status.code().unwrap_or(-1),
                    stdout: out.map(|p| p.text()).unwrap_or_default(),
                    stderr: err.map(|p| p.text()).unwrap_or_default(),
                });
            }
            if let Some(sig) = self.signals.arrived().filter(|_| stoppable) {
                break PawError::Interrupted(sig);
            }
            if awake_now().saturating_sub(started) > limit {
                break PawError::failed(format!(
                    "git {} didn't finish in {}",
                    args.join(" "),
                    crate::util::format_duration(limit)
                ));
            }
            thread::sleep(Duration::from_millis(25));
        };
        if let Ok(pid) = i32::try_from(child.id()) {
            // SAFETY: kill(2) signals the child we started and haven't waited
            // for; it touches no memory of ours.
            unsafe {
                libc::kill(pid, libc::SIGTERM);
            }
        }
        for _ in 0..80 {
            if child.try_wait()?.is_some() {
                return Err(stop);
            }
            thread::sleep(Duration::from_millis(25));
        }
        let _ = child.kill();
        let _ = child.wait();
        Err(stop)
    }

    /// Runs a git that waits on a remote and must succeed.
    fn run_remote(&self, args: &[&str], limit: Duration) -> Result<String> {
        finished(args, self.waiting(&self.dir, args, limit, true)?)
    }

    /// This git, with `name` in the log entries it writes: they tell what git-paw
    /// did to a branch from what a person did.
    fn signing(&self, name: &str) -> SystemGit {
        let mut git = SystemGit::new(&self.dir);
        (git.env, git.signals) = (self.env.clone(), self.signals.clone());
        git.env.push(("GIT_REFLOG_ACTION".into(), name.into()));
        git
    }

    /// Runs a rebase. One stopped for taking too long failed like one git
    /// itself gave up: only this branch is held for it.
    fn run_rebase(&self, wt: &Path, args: &[&str], limit: Duration) -> Result<RebaseOutcome> {
        match self.signing(REBASE).waiting(wt, args, limit, true) {
            Ok(out) => self.rebase_result(wt, &out),
            Err(PawError::Failed(why)) => Ok(RebaseOutcome::Failed(why)),
            Err(e) => Err(e),
        }
    }

    fn run_in(&self, cwd: &Path, args: &[&str]) -> Result<String> {
        finished(args, self.raw(cwd, args)?)
    }

    fn run(&self, args: &[&str]) -> Result<String> {
        self.run_in(&self.dir, args)
    }

    fn conflicted(&self, wt: &Path) -> Result<Vec<String>> {
        Ok(names(&self.run_in(
            wt,
            &["diff", "--name-only", "-z", "--diff-filter=U"],
        )?))
    }

    /// The paths `git status` lists in a worktree.
    fn status(&self, wt: &Path, how: &[&str]) -> Result<Vec<String>> {
        // The setting reaches submodules, where the person's own may hide files.
        let all = ["-c", "status.showUntrackedFiles=normal", "status"];
        let args = [&all[..], &["--porcelain=v1", "-z"], how].concat();
        let out = self.run_in(wt, &args)?;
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

    /// The change each commit in `to` and not in `from` or `not` makes.
    fn patches(&self, from: &str, to: &str, not: Option<&str>) -> Result<Vec<Patch>> {
        let mut revs = vec![to, "--not", from];
        revs.extend(not);
        let all = self.patch_log(&revs)?;
        Ok(all.into_iter().map(|(_, patch)| patch).collect())
    }

    /// The change each of these commits makes, without the lines that say
    /// where; none for a merge. Compared byte for byte: git's own patch ids
    /// leave out spacing, which can be all a commit is for.
    fn patch_log(&self, revs: &[&str]) -> Result<Vec<(Sha, Patch)>> {
        let mut args = vec!["log", "--format=commit %H %P"];
        args.extend([
            "-p",
            "--binary",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
        ]);
        args.extend(revs);
        let out = self.command(&self.dir, &args).output()?;
        if !out.status.success() {
            let why = String::from_utf8_lossy(&out.stderr);
            return Err(PawError::failed(format!("git log failed: {}", why.trim())));
        }
        // No line of a patch starts like this: those of a file have a sign.
        let mut all: Vec<(Sha, Patch)> = Vec::new();
        for l in out.stdout.split_inclusive(|b| *b == b'\n') {
            if let Some(ids) = l.strip_prefix(b"commit ") {
                let ids = String::from_utf8_lossy(ids);
                let mut ids = ids.split_whitespace();
                let sha = ids.next().unwrap_or_default().to_string();
                all.push((sha, (ids.count() < 2).then(Vec::new)));
            } else if !(l.starts_with(b"@@") || l.starts_with(b"index "))
                && let Some((_, Some(patch))) = all.last_mut()
            {
                patch.extend_from_slice(l);
            }
        }
        Ok(all)
    }

    fn rebase_result(&self, wt: &Path, out: &Out) -> Result<RebaseOutcome> {
        if out.code == 0 {
            let head = self.run_in(wt, &["rev-parse", "HEAD"])?;
            return Ok(RebaseOutcome::Done(head.trim().to_string()));
        }
        let conflicted = self.conflicted(wt)?;
        Ok(if conflicted.is_empty() {
            RebaseOutcome::Failed(out.stderr.trim().to_string())
        } else {
            RebaseOutcome::Conflict(conflicted)
        })
    }
}

/// The change a commit makes, or none for a merge.
type Patch = Option<Vec<u8>>;

/// What a git printed, or its failure.
fn finished(args: &[&str], out: Out) -> Result<String> {
    if out.code == 0 {
        return Ok(out.stdout);
    }
    Err(PawError::failed(format!(
        "git {} failed: {}",
        args.join(" "),
        out.stderr.trim()
    )))
}

/// The names in a `-z` list, which git leaves unquoted.
fn names(out: &str) -> Vec<String> {
    out.split('\0')
        .filter(|n| !n.is_empty())
        .map(str::to_string)
        .collect()
}

/// The branch that a rebase or bisect stopped in this worktree belongs to.
fn stopped_branch(wt: &Path) -> Option<String> {
    let dot = wt.join(".git");
    let dir = match std::fs::read_to_string(&dot) {
        Ok(t) => wt.join(t.trim().strip_prefix("gitdir: ")?),
        Err(_) => dot,
    };
    [
        "rebase-merge/head-name",
        "rebase-apply/head-name",
        "BISECT_START",
    ]
    .iter()
    .find_map(|f| std::fs::read_to_string(dir.join(f)).ok())
    .map(|t| t.trim().trim_start_matches("refs/heads/").to_string())
}

/// The repositories in a `modules` folder, with those of their own submodules.
fn git_dirs(modules: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(modules).into_iter().flatten().flatten() {
        let dir = entry.path();
        if dir.join("HEAD").exists() {
            found.extend(git_dirs(&dir.join("modules")));
            found.push(dir);
        } else if dir.is_dir() {
            found.extend(git_dirs(&dir));
        }
    }
    found.sort();
    found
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
        if block.lines().any(|l| l == "bare") {
            continue;
        }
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

/// What `land` writes when it moves a branch.
const BY_LAND: &str = "git-paw: moved";

impl Git for SystemGit {
    fn version(&self) -> Result<(u32, u32, u32)> {
        let out = self.run(&["--version"])?;
        parse_version(&out).ok_or_else(|| PawError::failed(format!("unknown git version: {out}")))
    }

    fn main_checkout(&self, dir: &Path) -> Result<(PathBuf, PathBuf)> {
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
        let around = common.parent().unwrap_or(&common).to_path_buf();
        // Asked inside it, git takes any folder without the setting for bare.
        let at = format!("--git-dir={}", common.display());
        let bare = self.raw(dir, &[&at, "config", "--type=bool", "core.bare"])?;
        if bare.stdout.trim() == "true" {
            let head = self.run_in(&common, &["symbolic-ref", "--short", "HEAD"])?;
            let head = head.trim();
            let at = SystemGit::new(&common).worktrees()?.into_iter();
            let mut at = at.filter(|w| !w.prunable);
            return match at.find(|w| [&w.branch, &w.stopped].contains(&&Some(head.to_string()))) {
                // `proj/.bare` is the project `proj`.
                Some(w) => Ok((
                    w.path,
                    if common.ends_with(".bare") || common.ends_with(".git") {
                        around
                    } else {
                        common
                    },
                )),
                None => Err(PawError::refused(format!(
                    "{} is a bare repository, and git-paw works from the worktree that has its default branch, {}, checked out: there is none, so add one with `git worktree add`",
                    common.display(),
                    head
                ))),
            };
        }
        if common.ends_with(".git") {
            return Ok((around.clone(), around));
        }
        // An unusual layout, such as a submodule: fall back to the top level.
        let top = PathBuf::from(self.run_in(dir, &["rev-parse", "--show-toplevel"])?.trim());
        Ok((top.clone(), top))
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
        self.tip_in(&self.dir, rev)
    }

    fn tip_in(&self, dir: &Path, rev: &str) -> Result<Option<Sha>> {
        let spec = format!("{rev}^{{commit}}");
        let out = self.raw(dir, &["rev-parse", "--verify", "--quiet", &spec])?;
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
        // `a...b --left-right`: the left count is what `a` has that `b` lacks.
        let ahead = nums.next().unwrap_or(0);
        let behind = nums.next().unwrap_or(0);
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
                "-z",
                a,
                b,
            ],
        )?;
        match out.code {
            0 => Ok(MergeTree {
                conflicts: Vec::new(),
                tree: names(&out.stdout).into_iter().next(),
            }),
            // The merged tree's id comes first.
            1 if !out.stdout.is_empty() => Ok(MergeTree {
                conflicts: names(&out.stdout).split_off(1),
                tree: None,
            }),
            // Without that, one of the two isn't there.
            1 => Err(PawError::failed(format!(
                "git has no {a} or no {b} to merge any more: {}",
                out.stderr.trim()
            ))),
            _ if self.merge_base(a, b)?.is_none() => Ok(MergeTree {
                conflicts: vec!["every file, since they share no history".into()],
                tree: None,
            }),
            _ => Err(PawError::failed(format!(
                "git merge-tree failed: {}",
                out.stderr.trim()
            ))),
        }
    }

    fn show_file(&self, rev: &str, path: &str) -> Result<Option<String>> {
        let spec = format!("{rev}:{path}");
        let show = ["show", &spec];
        let out = self.raw(&self.dir, &show)?;
        if out.code != 0 {
            // Git can fail to read a file that is there. A submodule has no text here:
            // its commit is in another repository.
            let there = self.raw(&self.dir, &["rev-parse", "--verify", "--quiet", &spec])?;
            let entry = [
                "--literal-pathspecs",
                "ls-tree",
                "--full-tree",
                rev,
                "--",
                path,
            ];
            if there.code == 1 || self.raw(&self.dir, &entry)?.stdout.starts_with("160000 ") {
                return Ok(None);
            }
        }
        finished(&show, out).map(Some)
    }

    fn changed_paths(&self, a: &str, b: &str) -> Result<Vec<String>> {
        // A renamed file counts under both names.
        let args = ["diff", "--name-only", "--no-renames", "-z", a, b];
        Ok(names(&self.run(&args)?))
    }

    fn deleted_paths(&self, a: &str, b: &str) -> Result<Vec<String>> {
        let only = "--diff-filter=D";
        let args = ["diff", "--name-only", "--no-renames", only, "-z", a, b];
        Ok(names(&self.run(&args)?))
    }

    fn branches(&self) -> Result<Vec<BranchInfo>> {
        let out = self.run(&[
            "for-each-ref",
            "--format=%(refname:lstrip=2)%00%(objectname)%00%(upstream:lstrip=2)",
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
        if self.waiting(&self.dir, &refs, REMOTE_LIMIT, true)?.code == 0 {
            return Ok(());
        }
        // A branch the remote doesn't have makes the whole fetch fail: ask
        // which ones it has, and fetch those.
        let names: Vec<String> = branches.iter().map(|b| format!("refs/heads/{b}")).collect();
        let mut ask = vec!["ls-remote", remote];
        ask.extend(names.iter().map(String::as_str));
        let listed = self.run_remote(&ask, REMOTE_LIMIT)?;
        let has = |name: &str| listed.lines().any(|l| l.split('\t').nth(1) == Some(name));
        let mut again = vec!["fetch".to_string(), "--quiet".into(), remote.to_string()];
        for (b, name) in branches.iter().zip(&names) {
            let tracking = format!("refs/remotes/{remote}/{b}");
            if has(name) {
                again.push(format!("+{name}:{tracking}"));
            } else if self.tip(&tracking)?.is_some() {
                self.delete_ref(&tracking)?;
            }
        }
        if again.len() == 3 {
            return Ok(());
        }
        let refs: Vec<&str> = again.iter().map(String::as_str).collect();
        self.run_remote(&refs, REMOTE_LIMIT).map(|_| ())
    }

    fn worktrees(&self) -> Result<Vec<WorktreeEntry>> {
        let mut list = parse_worktrees(&self.run(&["worktree", "list", "--porcelain"])?);
        if !list.iter().any(|w| w.main) {
            // A bare repository: git-paw works from the one it runs git in.
            for w in &mut list {
                w.main = w.path == self.dir;
            }
        }
        for w in list
            .iter_mut()
            .filter(|w| w.branch.is_none() && !w.prunable)
        {
            w.stopped = stopped_branch(&w.path);
        }
        Ok(list)
    }

    fn worktree_add(&self, path: &Path, branch: Option<&str>, start: Option<&str>) -> Result<()> {
        let p = path.to_string_lossy().to_string();
        // A bare repository keeps no log of a branch made in it by itself, and
        // the log tells what was made on it.
        let mut args = vec!["-c", "core.logAllRefUpdates=true"];
        args.extend(["worktree", "add", "--quiet"]);
        match (branch, start) {
            (Some(b), Some(s)) => args.extend(["-b", b, &p, s]),
            (Some(b), None) => args.extend([&p, b]),
            (None, Some(s)) => args.extend(["--detach", &p, s]),
            (None, None) => args.extend(["--detach", &p]),
        }
        self.run_remote(&args, HOOK_LIMIT).map(|_| ())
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

    fn dirty_paths(&self, wt: &Path, untracked: bool) -> Result<Vec<String>> {
        self.status(wt, &[if untracked { "-unormal" } else { "-uno" }])
    }

    fn all_changes(&self, wt: &Path) -> Result<Vec<String>> {
        self.status(wt, &["-unormal", "--ignore-submodules=none"])
    }

    fn rebase(&self, wt: &Path, onto: &str, upstream: Option<&str>) -> Result<RebaseOutcome> {
        // Git would leave out a commit the target has under another id, also
        // when only the spacing is the same, or the target undid it since.
        let mut args = vec!["-c", "rebase.rebaseMerges=false", "rebase", "--merge"];
        args.extend([
            "--no-autostash",
            "--no-update-refs",
            "--reapply-cherry-picks",
        ]);
        match upstream {
            Some(up) => args.extend(["--onto", onto, up]),
            None => args.push(onto),
        }
        self.run_rebase(wt, &args, HOOK_LIMIT)
    }

    fn joined(&self, onto: &str, up: &str) -> Result<Sha> {
        let tree = format!("{onto}^{{tree}}");
        let both = ["commit-tree", &tree, "-p", up, "-p", onto, "-m", "known"];
        Ok(self.run(&both)?.trim().to_string())
    }

    fn rebase_continue(&self, wt: &Path, paths: &[String]) -> Result<RebaseOutcome> {
        let mut add = vec!["add", "--"];
        add.extend(paths.iter().map(String::as_str));
        self.run_in(wt, &add)?;
        self.run_rebase(
            wt,
            &["-c", "core.editor=true", "rebase", "--continue"],
            HOOK_LIMIT,
        )
    }

    fn rebase_abort(&self, wt: &Path) -> Result<()> {
        self.run_in(wt, &["rebase", "--abort"]).map(|_| ())
    }

    fn own_rebase(&self, wt: &Path) -> Result<Option<bool>> {
        let state = self.git_dir(wt)?.join("rebase-merge");
        if !state.exists() {
            return Ok(None);
        }
        // Whoever went on with it by hand is in the log after git-paw.
        let last = self.run_in(wt, &["log", "-g", "-1", "--format=%gs", "HEAD"])?;
        if !last.starts_with(REBASE) {
            return Ok(None);
        }
        // Without this file git never stopped: it was killed on its way.
        let stopped = state.join("stopped-sha").exists();
        Ok(Some(stopped && self.conflicted(wt)?.is_empty()))
    }

    fn rebased_from(&self, branch: &str) -> Result<Option<Sha>> {
        let name = format!("refs/heads/{branch}");
        let out = self.raw(
            &self.dir,
            &["log", "-g", "-2", "--format=%H %gs", &name, "--"],
        )?;
        let mut lines = out.stdout.lines();
        let by_rebase = lines
            .next()
            .and_then(|l| l.split_once(' '))
            .is_some_and(|(_, why)| why.starts_with(&format!("{REBASE} (finish)")));
        Ok(lines
            .next()
            .filter(|_| by_rebase)
            .and_then(|l| l.split_once(' '))
            .map(|(sha, _)| sha.to_string()))
    }

    fn reset_keep(&self, wt: &Path, rev: &str) -> Result<()> {
        let git = self.signing("git-paw");
        git.run_in(wt, &["reset", "--quiet", "--keep", rev])
            .map(|_| ())
    }

    fn lacking(&self, have: &str, other: &str, not: Option<&str>) -> Result<usize> {
        let mut ours = self.patches(other, have, not)?;
        let mut theirs = self.patches(have, other, not)?;
        // Each stands for one: the same change made twice is two commits.
        theirs.retain(|p| {
            let same = ours.iter().position(|o| p.is_some() && o == p);
            same.map(|i| ours.swap_remove(i)).is_none()
        });
        Ok(theirs.len())
    }

    fn reverts(&self, rev: &str, not: &str) -> Result<Vec<Sha>> {
        let says = "This reverts commit ";
        let grep = format!("--grep=^{says}");
        let args = ["log", "-z", "--format=%H%n%B", "--basic-regexp", &grep, rev];
        let out = self.run(&[&args[..], &["--not", not, "--"]].concat())?;
        let mut undone: Vec<Sha> = Vec::new();
        // Newest first, so one that was reverted itself is known by then.
        for one in out.split('\0') {
            let by = one.lines().next().unwrap_or_default();
            if undone.iter().any(|sha| sha == by) {
                continue;
            }
            let shas = one.lines().filter_map(|l| l.strip_prefix(says));
            let sha = |l: &str| l.chars().take_while(char::is_ascii_hexdigit).collect();
            undone.extend(shas.map(sha));
        }
        Ok(undone)
    }

    fn under_merges_of(&self, rev: &str, known: &[Sha]) -> Result<Sha> {
        let has = |sha: &str| {
            let within = |k: &Sha| self.is_ancestor(sha, k).unwrap_or(false);
            known.iter().any(within)
        };
        let mut at = self.run(&["rev-parse", rev])?.trim().to_string();
        loop {
            let info = self.run(&["show", "-s", "--format=%T %P", &at])?;
            let f: Vec<&str> = info.split_whitespace().collect();
            let &[tree, first, second] = f.as_slice() else {
                return Ok(at);
            };
            if !has(second) {
                return Ok(at);
            }
            let again = self.raw(
                &self.dir,
                &["merge-tree", "--write-tree", "--no-messages", first, second],
            )?;
            if again.code != 0 || again.stdout.trim() != tree {
                return Ok(at);
            }
            at = first.to_string();
        }
    }

    fn took_in(&self, by: &str, rev: &str) -> Result<bool> {
        if self.is_ancestor(rev, by)? {
            return Ok(true);
        }
        let base = self.raw(&self.dir, &["merge-base", by, rev])?;
        if base.code != 0 {
            return Ok(false);
        }
        // Only a commit that touches one of its files can be the one. Very
        // many don't fit in one command.
        let mut files = self.changed_paths(base.stdout.trim(), rev)?;
        if files.iter().map(String::len).sum::<usize>() > 50_000 {
            files.clear();
        }
        let mut walk = vec!["--literal-pathspecs", "log", "--first-parent", "-200"];
        walk.extend(["--format=%H %T", by, "--not", rev, "--"]);
        walk.extend(files.iter().map(String::as_str));
        for line in self.run(&walk)?.lines() {
            let (at, tree) = line.split_once(' ').unwrap_or_default();
            let args = ["merge-tree", "--write-tree", "--no-messages", at, rev];
            let merged = self.raw(&self.dir, &args)?;
            if merged.code == 0 && merged.stdout.trim() == tree {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn own_merges(&self, rev: &str, not: &[String]) -> Result<Vec<(Sha, Vec<String>)>> {
        let mut which = vec![rev, "--not"];
        which.extend(not.iter().map(String::as_str));
        which.push("--");
        // One git for all of them: there can be hundreds.
        let two = ["log", "--min-parents=2", "--max-parents=2"];
        let redo = ["--remerge-diff", "--ignore-submodules=none"];
        let print = ["--raw", "--no-renames", "-z", "--format=%x01%H"];
        let again = self.raw(&self.dir, &[&two[..], &redo, &print, &which].concat())?;
        let redone = again.code == 0;
        let mut own: Vec<(Sha, Vec<String>)> = Vec::new();
        let mut parts = again.stdout.split('\0').filter(|_| redone);
        while let Some(part) = parts.next() {
            // Git prints what changed before each path. So a file whose name starts
            // like a merge line is never read as a merge.
            let part = part.trim_start_matches('\n');
            if let Some(merge) = part.strip_prefix('\u{1}') {
                own.push((merge.into(), Vec::new()));
            } else if part.starts_with(':') {
                let path = parts.next().map(Into::into);
                if let Some((_, paths)) = own.last_mut() {
                    paths.extend(path);
                }
            }
        }
        own.retain(|(_, paths)| !paths.is_empty());
        // Any that git didn't redo may hold something: it never does those of more than
        // two, and gives up without a file they need.
        let rest = ["--min-parents=2", "--min-parents=3"][usize::from(redone)];
        let rest = self.run(&[&["rev-list", rest], &which[..]].concat())?;
        own.extend(rest.lines().map(|merge| (merge.into(), Vec::new())));
        Ok(own)
    }

    fn branches_within(&self, rev: &str) -> Result<Vec<String>> {
        let merged = format!("--merged={rev}");
        let out = self.run(&[
            "for-each-ref",
            "--format=%(refname:lstrip=2)",
            &merged,
            "refs/heads",
        ])?;
        Ok(out.lines().map(str::to_string).collect())
    }

    fn log_of(&self, name: &str) -> Result<Vec<Step>> {
        let out = self.raw(&self.dir, &["log", "-g", "--format=%H %gs", name, "--"])?;
        let line = |l: &str| {
            let (at, why) = l.split_once(' ')?;
            let (at, why) = (at.into(), why.into());
            Some(Step { at, why })
        };
        let mut log: Vec<Step> = out.stdout.lines().filter_map(line).collect();
        log.reverse();
        Ok(log)
    }

    fn history(&self, tips: &[Sha], not: &[String]) -> Result<Vec<Commit>> {
        let mut more = vec!["--topo-order", "--reverse", "--not"];
        more.extend(not.iter().map(String::as_str));
        self.log_commits(tips, &more)
    }

    fn each(&self, commits: &[Sha]) -> Result<Vec<Commit>> {
        self.log_commits(commits, &["--no-walk"])
    }

    fn fork_point(&self, of: &str, rev: &str) -> Result<Option<Sha>> {
        let out = self.raw(&self.dir, &["merge-base", "--fork-point", of, rev])?;
        Ok(Some(out.stdout.trim().to_string()).filter(|sha| !sha.is_empty()))
    }

    fn commits(&self, rev: &str, not: &[String]) -> Result<Vec<Sha>> {
        let mut args = vec!["rev-list", rev, "--not"];
        args.extend(not.iter().map(String::as_str));
        args.push("--");
        Ok(self.run(&args)?.lines().map(Into::into).collect())
    }

    fn merge_ff(&self, wt: &Path, rev: &str) -> Result<()> {
        let args = [
            "merge",
            "--quiet",
            "--ff-only",
            "--no-overwrite-ignore",
            rev,
        ];
        finished(&args, self.waiting(wt, &args, HOOK_LIMIT, false)?).map(|_| ())
    }

    fn update_ref(&self, name: &str, new: &str, expect: Option<&str>) -> Result<()> {
        match expect {
            Some(old) => self.run(&["update-ref", "-m", BY_LAND, name, new, old]),
            None => self.run(&["update-ref", "-m", BY_LAND, name, new]),
        }
        .map(|_| ())
    }

    fn delete_ref(&self, name: &str) -> Result<()> {
        self.run(&["update-ref", "-d", name]).map(|_| ())
    }

    fn refs(&self, under: &str) -> Result<Vec<String>> {
        let out = self.run(&["for-each-ref", "--format=%(refname)", under])?;
        Ok(out.lines().map(str::to_string).collect())
    }

    fn delete_branch(&self, name: &str) -> Result<()> {
        self.run(&["branch", "--quiet", "-D", name]).map(|_| ())
    }

    fn push(&self, remote: &str, branch: &str, sha: &str, lease: &Lease) -> Result<()> {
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
        self.run_remote(&args, HOOK_LIMIT)?;
        // The push is done: a clone that tracks only some branches must not
        // turn it into a failure.
        let up = format!("{remote}/{branch}");
        let _ = self.update_ref(&format!("refs/remotes/{up}"), sha, None);
        let _ = self.run(&["branch", "--quiet", "--set-upstream-to", &up, branch]);
        Ok(())
    }

    fn delete_remote_branch(&self, remote: &str, branch: &str, expect: &str) -> Result<()> {
        let lease = format!("--force-with-lease={branch}:{expect}");
        let refspec = format!(":refs/heads/{branch}");
        self.run_remote(&["push", "--quiet", &lease, remote, &refspec], HOOK_LIMIT)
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

    fn conflict_versions(&self, wt: &Path, path: &str) -> Result<[Option<String>; 3]> {
        let stage = |n: u8| -> Result<Option<String>> {
            let out = self.raw(wt, &["show", &format!(":{n}:{path}")])?;
            // Bytes that aren't UTF-8 were lost on the way here.
            Ok((out.code == 0 && !out.stdout.contains('\u{fffd}')).then_some(out.stdout))
        };
        Ok([stage(1)?, stage(2)?, stage(3)?])
    }

    fn is_ignored(&self, rel: &str) -> Result<bool> {
        let dir = self.dir.clone();
        Ok(self.raw(&dir, &["check-ignore", "-q", rel])?.code == 0)
    }

    fn ignored_among(&self, wt: &Path, paths: &[String]) -> Result<Vec<String>> {
        let mut args = vec!["--literal-pathspecs", "ls-files", "-z", "--others"];
        args.extend(["--ignored", "--exclude-standard", "--"]);
        args.extend(paths.iter().map(String::as_str));
        Ok(names(&self.run_in(wt, &args)?))
    }

    fn on_a_ref(&self, sha: &str) -> Result<bool> {
        let has = format!("--contains={sha}");
        let args = [
            "for-each-ref",
            "--count=1",
            &has,
            "refs/heads",
            "refs/remotes",
            "refs/tags",
        ];
        Ok(!self.run(&args)?.is_empty())
    }

    fn unpushed_submodules(&self, wt: &Path) -> Result<Vec<String>> {
        let modules = self.git_dir(wt)?.join("modules");
        let mut found = Vec::new();
        for dir in git_dirs(&modules) {
            let at = dir.display().to_string();
            // Its own files may be gone: a branch can drop a submodule.
            let git = ["--git-dir", at.as_str(), "--work-tree", at.as_str()];
            // A shallow one got its commit by id, which no branch there has.
            let got = ["rev-parse", "-q", "--verify", "FETCH_HEAD"];
            let got = self.raw(&dir, &[&git[..], &got].concat())?;
            let mut ask = vec!["rev-list", "-n", "1", "HEAD", "--branches"];
            // Without brackets git would look for `refs/stash/*`.
            ask.extend(["--glob=refs/stas[h]", "--not", "--remotes"]);
            ask.extend((got.code == 0).then(|| got.stdout.trim()));
            let left = self.raw(&dir, &[&git[..], &ask].concat())?;
            if left.code != 0 || !left.stdout.is_empty() {
                let name = dir.strip_prefix(&modules).unwrap_or(&dir);
                found.push(name.display().to_string());
            }
        }
        Ok(found)
    }

    fn tracks(&self, wt: &Path, rel: &str) -> Result<bool> {
        Ok(!self.run_in(wt, &["ls-files", "-z", "--", rel])?.is_empty())
    }

    fn newest_change(&self, wt: &Path) -> Result<Option<u64>> {
        let git_dir = self.git_dir(wt)?;
        let mut paths = vec![git_dir.join("index"), git_dir.join("logs").join("HEAD")];
        let out = self.run_in(
            wt,
            &["status", "--porcelain", "-z", "--untracked-files=all"],
        )?;
        let mut entries = out.split('\0');
        while let Some(e) = entries.next() {
            if e.len() < 4 {
                continue;
            }
            paths.push(wt.join(&e[3..]));
            if e.starts_with('R') || e.starts_with('C') {
                entries.next();
            }
        }
        let newest = paths
            .iter()
            .filter_map(|p| p.symlink_metadata().ok()?.modified().ok())
            .filter_map(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .max();
        Ok(newest)
    }

    fn index_locked(&self, wt: &Path) -> Result<bool> {
        Ok(self.git_dir(wt)?.join("index.lock").exists())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signatures_shown_in_logs_change_nothing() {
        use std::os::unix::fs::PermissionsExt;
        let r = crate::testing::Repo::new();
        // Signs and checks the way gpg does, with its words on stderr.
        let gpg = r.tmp.path().join("gpg");
        let script = "#!/bin/sh\ncat >/dev/null\ncase \" $* \" in\n*' --verify '*) echo '[GNUPG:] GOODSIG 0 Me'; echo 'gpg: Good signature' >&2 ;;\n*) printf -- '-----BEGIN PGP SIGNATURE-----\\n\\nabc\\n-----END PGP SIGNATURE-----\\n'; echo '[GNUPG:] SIG_CREATED D' >&2 ;;\nesac\n";
        std::fs::write(&gpg, script).unwrap();
        std::fs::set_permissions(&gpg, std::fs::Permissions::from_mode(0o755)).unwrap();
        r.git(&["config", "gpg.program", gpg.to_str().unwrap()]);
        r.git(&["config", "log.showSignature", "true"]);
        r.git(&["checkout", "-q", "-b", "feat/a"]);
        r.write("one.txt", "one\n");
        r.git(&["add", "one.txt"]);
        r.git(&["commit", "-q", "-S", "-m", "one"]);
        let one = r.tip("feat/a");
        r.git(&["revert", "--no-edit", "-S", "HEAD"]);
        assert!(r.git(&["log", "-1"]).contains("gpg: Good signature"));
        let git = SystemGit::new(&r.dir);
        let log = git.log_of("refs/heads/feat/a").unwrap();
        let at: Vec<&str> = log[1..].iter().map(|s| s.at.as_str()).collect();
        assert_eq!(at, [&one, &r.tip("feat/a")]);
        let made = git.history(&["feat/a".into()], &["main".into()]).unwrap();
        let subjects: Vec<&str> = made.iter().map(|c| c.subject.as_str()).collect();
        assert_eq!(subjects, ["one", "Revert \"one\""]);
        assert_eq!(git.reverts("feat/a", "main").unwrap(), [one]);
        assert_eq!(git.lacking("main", "feat/a", None).unwrap(), 2);
        // A signed merge of the target is seen through.
        let at = r.tip("feat/a");
        r.git(&["checkout", "-q", "main"]);
        r.write("m.txt", "m\n");
        r.commit_all("main moves");
        r.git(&["checkout", "-q", "feat/a"]);
        r.git(&["merge", "-q", "--no-edit", "-S", "main"]);
        let known = [r.tip("main")];
        assert_eq!(git.under_merges_of("feat/a", &known).unwrap(), at);
    }

    #[test]
    fn merges_that_hold_more_than_their_parents_come_with_the_paths() {
        let r = crate::testing::Repo::new();
        for b in ["x", "y", "z", "w"] {
            r.branch(b, &format!("{b}.txt"), "1\n");
        }
        r.branch("other", "README.md", "other\n");
        r.write("README.md", "ours\n");
        r.commit_all("ours");
        let start = r.tip("main");
        r.git(&["merge", "-q", "--no-edit", "x"]);
        r.git(&["merge", "-q", "--no-commit", "y"]);
        // Names that could pass for something else in what git prints.
        let odd = format!("\u{1}{0} {0}", r.tip("main"));
        for file in ["\nhidden.txt", &odd] {
            r.write(file, "in the merge\n");
        }
        r.commit_all("take y in");
        let hides = r.tip("main");
        r.git(&["merge", "-q", "--no-commit", "-s", "ours", "other"]);
        r.write("README.md", "both\n");
        r.commit_all("solved");
        let solved = r.tip("main");
        // This merge keeps a file the other side deleted, as git itself leaves it: it
        // holds nothing of its own.
        r.git(&["checkout", "-q", "-b", "gone", "x"]);
        r.git(&["rm", "-q", "README.md"]);
        r.commit_all("gone");
        r.git(&["checkout", "-q", "main"]);
        r.git(&["merge", "-q", "--no-commit", "-s", "ours", "gone"]);
        r.commit_all("keep it");
        r.git(&["merge", "-q", "--no-edit", "z", "w"]);
        let own = SystemGit::new(&r.dir)
            .own_merges("main", std::slice::from_ref(&start))
            .unwrap();
        let shas: Vec<&str> = own.iter().map(|(sha, _)| sha.as_str()).collect();
        assert_eq!(shas, [&solved, &hides, &r.tip("main")]);
        assert_eq!(own[0].1, ["README.md"]);
        assert_eq!(own[1].1, [&odd, "\nhidden.txt"]);
        assert!(own[2].1.is_empty());
        // A submodule that a merge moves counts, also when git is set to hide them.
        r.branch("late", "late.txt", "1\n");
        r.git(&["config", "diff.ignoreSubmodules", "all"]);
        r.git(&["merge", "-q", "--no-commit", "--no-ff", "late"]);
        let entry = format!("160000,{},lib", "1".repeat(40));
        r.git(&["update-index", "--add", "--cacheinfo", &entry]);
        r.git(&["commit", "-q", "-m", "take late in"]);
        let own = SystemGit::new(&r.dir).own_merges("main", std::slice::from_ref(&start));
        assert_eq!(own.unwrap()[0].1, ["lib"]);
        // Git can't redo merges without a file they need: any of them may hold
        // something, so all come back.
        let blob = r.tip("other:README.md");
        let at = format!(".git/objects/{}/{}", &blob[..2], &blob[2..]);
        std::fs::remove_file(r.dir.join(at)).unwrap();
        let own = SystemGit::new(&r.dir).own_merges("main", &[start]).unwrap();
        assert_eq!(own.len(), 6);
        assert!(own.iter().all(|(_, paths)| paths.is_empty()));
    }

    #[test]
    fn a_file_git_cant_read_is_not_a_file_that_isnt_there() {
        let r = crate::testing::Repo::new();
        let git = SystemGit::new(&r.dir);
        let read = |rev: &str, path: &str| git.show_file(rev, path);
        assert_eq!(read("main", "README.md").unwrap().unwrap(), "hello\n");
        assert_eq!(read("main", "no/such.txt").unwrap(), None);
        assert_eq!(read("no-such-branch", "README.md").unwrap(), None);
        // A submodule's commit is in another repository.
        let entry = format!("160000,{},lib", "1".repeat(40));
        r.git(&["update-index", "--add", "--cacheinfo", &entry]);
        r.git(&["commit", "-q", "-m", "lib"]);
        assert_eq!(read("main", "lib").unwrap(), None);
        // In a clone without files or folders, whose remote can't be reached.
        let clone = r.tmp.path().join("clone");
        let from = format!("file://{}", r.dir.display());
        r.git(&["config", "uploadpack.allowFilter", "true"]);
        let bare = ["clone", "-q", "--bare", "--filter=tree:0", &from];
        r.git(&[&bare[..], &[clone.to_str().unwrap()]].concat());
        std::fs::rename(r.dir.join(".git"), r.dir.join("git")).unwrap();
        let there = SystemGit::new(&clone);
        assert!(there.show_file("main", "README.md").is_err());
        std::fs::rename(r.dir.join("git"), r.dir.join(".git")).unwrap();
        let blob = r.git(&["rev-parse", "main:README.md"]);
        let at = r.dir.join(".git/objects").join(&blob[..2]).join(&blob[2..]);
        std::fs::remove_file(at).unwrap();
        let why = read("main", "README.md").unwrap_err().to_string();
        assert!(why.contains("main:README.md"), "{why}");
    }

    #[test]
    fn a_signal_ends_a_git_that_waits_on_its_remote() {
        let r = crate::testing::Repo::new();
        r.git(&["remote", "add", "slow", "ext::sleep 30"]);
        let git = SystemGit {
            env: vec![("GIT_ALLOW_PROTOCOL".into(), "ext".into())],
            signals: Signals::arriving(libc::SIGTERM, Duration::from_millis(300)),
            ..SystemGit::new(&r.dir)
        };
        let started = std::time::Instant::now();
        let err = git.fetch("slow", &["main".to_string()]).unwrap_err();
        assert!(matches!(err, PawError::Interrupted(libc::SIGTERM)), "{err}");
        assert!(started.elapsed() < Duration::from_secs(15));
    }

    #[test]
    fn a_git_that_waits_too_long_is_stopped() {
        let r = crate::testing::Repo::new();
        r.git(&["remote", "add", "slow", "ext::sleep 30"]);
        let git = SystemGit {
            env: vec![("GIT_ALLOW_PROTOCOL".into(), "ext".into())],
            ..SystemGit::new(&r.dir)
        };
        let err = git
            .run_remote(&["fetch", "slow"], Duration::from_millis(300))
            .unwrap_err();
        assert!(err.to_string().contains("didn't finish in"), "{err}");
    }

    /// A repository on a branch to rebase, with a hook that never ends.
    fn stuck_in_a_hook() -> crate::testing::Repo {
        use std::os::unix::fs::PermissionsExt;
        let r = crate::testing::Repo::new();
        r.branch("feat/x", "x.txt", "x\n");
        r.write("base.txt", "moved\n");
        r.commit_all("base moves");
        let hook = r.dir.join(".git/hooks/pre-rebase");
        std::fs::write(&hook, "#!/bin/sh\nexec sleep 30\n").unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        r.git(&["checkout", "-q", "feat/x"]);
        r
    }

    #[test]
    fn a_rebase_that_waits_too_long_fails_for_that_branch_only() {
        let r = stuck_in_a_hook();
        let git = SystemGit::new(&r.dir);
        let out = git.run_rebase(&r.dir, &["rebase", "main"], Duration::from_millis(300));
        assert!(
            matches!(&out, Ok(RebaseOutcome::Failed(why)) if why.contains("didn't finish in")),
            "{out:?}"
        );
    }

    #[test]
    fn untracked_files_are_listed_only_when_asked_for() {
        let r = crate::testing::Repo::new();
        r.write("README.md", "edited\n");
        r.write("new.txt", "new\n");
        let git = SystemGit::new(&r.dir);
        assert_eq!(git.dirty_paths(&r.dir, false).unwrap(), ["README.md"]);
        let all = git.dirty_paths(&r.dir, true).unwrap();
        assert_eq!(all, ["README.md", "new.txt"]);
    }

    #[test]
    fn a_signal_does_not_cut_off_the_fast_forward_of_a_checkout() {
        use std::os::unix::fs::PermissionsExt;
        let r = crate::testing::Repo::new();
        r.branch("feat/x", "x.txt", "x\n");
        let hook = r.dir.join(".git/hooks/post-merge");
        std::fs::write(&hook, "#!/bin/sh\nsleep 1\necho done > .git/hooked\n").unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
        let git = SystemGit {
            signals: Signals::arriving(libc::SIGTERM, Duration::from_millis(100)),
            ..SystemGit::new(&r.dir)
        };
        git.merge_ff(&r.dir, "feat/x").unwrap();
        assert!(r.dir.join(".git/hooked").exists());
    }

    #[test]
    fn a_hook_or_signer_that_never_ends_stops_with_a_signal() {
        let r = stuck_in_a_hook();
        let git = SystemGit {
            signals: Signals::arriving(libc::SIGTERM, Duration::from_millis(300)),
            ..SystemGit::new(&r.dir)
        };
        let started = std::time::Instant::now();
        let err = git.rebase(&r.dir, "main", None).unwrap_err();
        assert!(matches!(err, PawError::Interrupted(_)), "{err}");
        assert!(started.elapsed() < Duration::from_secs(15));
    }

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
