//! For tests of the use cases, run in-process: a scratch repository driven by
//! real git, and fakes for every other port, so a test scripts what checks,
//! hooks and hosts answer, what the person types, which processes look busy
//! and when a signal arrives, then reads back what the command printed.
//!
//! Helpers here panic on a broken setup: that is a failed test, not an error
//! to handle.
#![allow(clippy::missing_panics_doc, clippy::new_without_default)]

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tempfile::TempDir;

use crate::adapters::files_fs::FsFiles;
use crate::adapters::git_cli::SystemGit;
use crate::adapters::store_fs::FsStore;
use crate::app::{Env, Ports};
use crate::config::load::Places;
use crate::error::{PawError, Result};
use crate::output::{Captured, Output};
use crate::ports::{Activity, Ask, Clock, Git, ProcInfo, Procs, RunOpts, RunOutput};

/// What a scripted program does when run.
pub type Script = Rc<dyn Fn(&[String], &RunOpts) -> RunOutput>;

/// A program's result: its exit code and stdout.
pub fn exits(code: i32, stdout: &str) -> RunOutput {
    RunOutput {
        code: Some(code),
        stdout: stdout.to_string(),
        ..RunOutput::default()
    }
}

/// What the fake processes know and saw.
#[derive(Default)]
pub struct ProcsState {
    /// Programs by argument-list prefix; the first match answers. A program
    /// with no script exits 0 with no output.
    pub scripts: Vec<(Vec<String>, Script)>,
    /// Every argument list run, in order.
    pub calls: Vec<Vec<String>>,
    /// Folders with processes working in them.
    pub busy: Vec<PathBuf>,
    /// Programs `which` doesn't find.
    pub missing: Vec<String>,
    /// A signal that arrives once this many programs have run.
    pub signal_after: Option<(usize, i32)>,
    /// Process ids that are running, besides this one.
    pub alive: Vec<u32>,
}

/// The [`Procs`] port, scripted. Clones share one state.
#[derive(Clone, Default)]
pub struct FakeProcs(pub Rc<RefCell<ProcsState>>);

impl FakeProcs {
    /// Scripts every run whose argument list starts with `prefix`.
    pub fn on(&self, prefix: &[&str], script: impl Fn(&[String], &RunOpts) -> RunOutput + 'static) {
        self.0.borrow_mut().scripts.push((
            prefix.iter().map(ToString::to_string).collect(),
            Rc::new(script),
        ));
    }

    /// The argument lists run so far that start with `prefix`.
    pub fn ran(&self, prefix: &[&str]) -> Vec<Vec<String>> {
        self.0
            .borrow()
            .calls
            .iter()
            .filter(|c| c.len() >= prefix.len() && c.iter().zip(prefix).all(|(a, b)| a == b))
            .cloned()
            .collect()
    }
}

impl Procs for FakeProcs {
    fn run(&self, argv: &[String], opts: &RunOpts) -> Result<RunOutput> {
        if let Some(sig) = self.interrupted().filter(|_| !opts.cleanup) {
            return Err(PawError::Interrupted(sig));
        }
        let script = {
            let mut st = self.0.borrow_mut();
            st.calls.push(argv.to_vec());
            st.scripts
                .iter()
                .find(|(p, _)| argv.len() >= p.len() && argv.iter().zip(p).all(|(a, b)| a == b))
                .map(|(_, s)| Rc::clone(s))
        };
        let out = script.map_or_else(|| exits(0, ""), |s| s(argv, opts));
        if let Some(log) = &opts.log {
            let _ = std::fs::write(log, format!("{}{}", out.stdout, out.stderr));
        }
        Ok(out)
    }

    fn which(&self, program: &str) -> Option<PathBuf> {
        let st = self.0.borrow();
        (!st.missing.iter().any(|m| m == program)).then(|| PathBuf::from("/usr/bin").join(program))
    }

    fn working_under(&self, dir: &Path) -> Activity {
        let st = self.0.borrow();
        let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
        if st.busy.iter().any(|b| canon(b).starts_with(canon(dir))) {
            Activity::Found(vec![ProcInfo {
                pid: 999,
                name: "agent".into(),
            }])
        } else {
            Activity::NoneFound
        }
    }

    fn interrupted(&self) -> Option<i32> {
        let st = self.0.borrow();
        st.signal_after
            .and_then(|(n, sig)| (st.calls.len() >= n).then_some(sig))
    }

    fn own_pid(&self) -> u32 {
        4242
    }

    fn pid_alive(&self, pid: u32) -> bool {
        pid == 4242 || self.0.borrow().alive.contains(&pid)
    }
}

/// The [`Clock`] port, set by hand. Clones share one time.
#[derive(Clone)]
pub struct FakeClock(pub Rc<Cell<u64>>);

impl Default for FakeClock {
    /// An hour from now, so files the test just wrote don't look recent.
    fn default() -> Self {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        FakeClock(Rc::new(Cell::new(now + 3600)))
    }
}

impl Clock for FakeClock {
    fn now(&self) -> u64 {
        self.0.get()
    }

    fn awake(&self) -> Duration {
        Duration::from_secs(self.0.get())
    }
}

/// What the fake person at the terminal answers.
#[derive(Default)]
pub struct AskState {
    /// Whether there is a terminal.
    pub terminal: bool,
    /// Answers, in order: `y`, `n`, or a number for a choice.
    pub answers: VecDeque<String>,
    /// The questions asked.
    pub asked: Vec<String>,
    /// What happens while a question waits for its answer.
    pub meanwhile: Option<Rc<dyn Fn()>>,
}

/// The [`Ask`] port, scripted. Clones share one state.
#[derive(Clone, Default)]
pub struct FakeAsk(pub Rc<RefCell<AskState>>);

impl FakeAsk {
    /// A terminal where the person gives these answers.
    pub fn answering(&self, answers: &[&str]) {
        let mut st = self.0.borrow_mut();
        st.terminal = true;
        st.answers = answers.iter().map(ToString::to_string).collect();
    }
}

impl Ask for FakeAsk {
    fn can_ask(&self) -> bool {
        self.0.borrow().terminal
    }

    fn yes_no(&self, question: &str) -> bool {
        let mut st = self.0.borrow_mut();
        st.asked.push(question.to_string());
        if let Some(happens) = &st.meanwhile {
            happens();
        }
        st.answers.pop_front().is_some_and(|a| a == "y")
    }

    fn choice(&self, question: &str, options: &[&str]) -> Option<usize> {
        let mut st = self.0.borrow_mut();
        st.asked.push(question.to_string());
        let n: usize = st.answers.pop_front()?.parse().ok()?;
        (1..=options.len()).contains(&n).then(|| n - 1)
    }
}

/// The fakes behind an [`Env`], kept by the test to script and inspect.
#[derive(Clone, Default)]
pub struct Fakes {
    /// Processes.
    pub procs: FakeProcs,
    /// The clock.
    pub clock: FakeClock,
    /// The person at the terminal.
    pub ask: FakeAsk,
}

/// A repository in a temporary folder, on `main` with one commit, with its
/// own home for config and state.
pub struct Repo {
    /// Holds the folders until the test ends.
    pub tmp: TempDir,
    /// The main checkout.
    pub dir: PathBuf,
}

/// Variables that seal git from the person's own config and give it an
/// identity.
fn sealed() -> Vec<(String, String)> {
    [
        ("GIT_CONFIG_GLOBAL", "/dev/null"),
        ("GIT_CONFIG_NOSYSTEM", "1"),
        ("GIT_AUTHOR_NAME", "t"),
        ("GIT_AUTHOR_EMAIL", "t@example.com"),
        ("GIT_COMMITTER_NAME", "t"),
        ("GIT_COMMITTER_EMAIL", "t@example.com"),
    ]
    .iter()
    .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
    .collect()
}

impl Repo {
    /// A repository on `main` with one commit.
    pub fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp
            .path()
            .join("repo")
            .canonicalize()
            .unwrap_or_else(|_| tmp.path().join("repo"));
        std::fs::create_dir_all(&dir).unwrap();
        let dir = dir.canonicalize().unwrap();
        let r = Repo { tmp, dir };
        r.git(&["init", "-q", "-b", "main"]);
        r.write("README.md", "hello\n");
        r.commit_all("init");
        r
    }

    /// Runs git in the main checkout; panics on failure.
    pub fn git(&self, args: &[&str]) -> String {
        self.git_in(&self.dir, args)
    }

    /// Runs git in a folder; panics on failure.
    pub fn git_in(&self, dir: &Path, args: &[&str]) -> String {
        // No two commits are made in the same second, as by people.
        static MADE: AtomicU64 = AtomicU64::new(1_700_000_000);
        let at = MADE.fetch_add(60, Ordering::Relaxed);
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .envs(sealed())
            .env("GIT_AUTHOR_DATE", format!("@{at} +0000"))
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// Writes a file in the main checkout.
    pub fn write(&self, rel: &str, text: &str) {
        let p = self.dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    /// Commits everything in the main checkout.
    pub fn commit_all(&self, msg: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", msg]);
    }

    /// Writes and commits the repository's config.
    pub fn config(&self, text: &str) {
        self.write(".git-paw/config.toml", text);
        self.commit_all("config");
    }

    /// A branch from `main` with one commit writing `file`.
    pub fn branch(&self, name: &str, file: &str, text: &str) {
        self.git(&["checkout", "-q", "-b", name, "main"]);
        self.write(file, text);
        self.commit_all(name);
        self.git(&["checkout", "-q", "main"]);
    }

    /// A revision's commit.
    pub fn tip(&self, rev: &str) -> String {
        self.git(&["rev-parse", rev])
    }

    /// An environment for a use case: real git and files, fake processes,
    /// clock and terminal, with state and config under the test's own home.
    /// Build it after the commits the config needs.
    pub fn env(&self, fakes: &Fakes) -> Env {
        let places = Places::under(&self.tmp.path().join("home"));
        let git = SystemGit {
            env: sealed(),
            ..SystemGit::new(&self.dir)
        };
        let (main, home) = git.main_checkout(&self.dir).unwrap();
        Env::new(
            Ports {
                git: Box::new(git),
                files: Box::new(FsFiles),
                procs: Box::new(fakes.procs.clone()),
                clock: Box::new(fakes.clock.clone()),
                ask: Box::new(fakes.ask.clone()),
            },
            Box::new(FsStore::new(places.state_dir(&home))),
            places,
            (main.clone(), home),
            main,
        )
        .unwrap()
    }
}

/// Text output kept in memory, and the handle to read it.
pub fn text() -> (Output, Captured) {
    Output::capture(false)
}

/// JSON output kept in memory, and the handle to read it.
pub fn json() -> (Output, Captured) {
    Output::capture(true)
}

/// A config with one branch type and a gate of one check, `test`.
pub const GATED: &str = "version = 3\n[branches.feature]\nname = \"feat/{name}\"\n[verify]\ngate = [\"test\"]\n[verify.checks]\ntest = [\"run-tests\"]\n";
