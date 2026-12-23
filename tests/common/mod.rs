//! A scratch repository and a sealed environment for running `git-paw`.

#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tempfile::TempDir;

/// A repository in a temporary folder, with its own config and state homes.
pub struct Repo {
    /// Holds the folders until the test ends.
    pub tmp: TempDir,
    /// The main checkout.
    pub dir: PathBuf,
}

impl Repo {
    /// A repository on `main` with one commit.
    pub fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("repo");
        std::fs::create_dir_all(&dir).unwrap();
        let r = Repo { tmp, dir };
        r.git(&["init", "-q", "-b", "main"]);
        r.write("README.md", "hello\n");
        r.commit_all("init");
        r
    }

    /// The folder for `$HOME`, `$XDG_CONFIG_HOME` and `$XDG_STATE_HOME`.
    pub fn home(&self) -> PathBuf {
        self.tmp.path().join("home")
    }

    fn env(&self, cmd: &mut Command) {
        let home = self.home();
        cmd.env("HOME", &home)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("XDG_STATE_HOME", home.join(".local/state"))
            .env("XDG_DATA_HOME", home.join(".local/share"))
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("NO_COLOR");
    }

    /// Runs git in the main checkout and returns its stdout.
    pub fn git(&self, args: &[&str]) -> String {
        self.git_in(&self.dir, args)
    }

    /// Runs git in a folder and returns its stdout; panics on failure.
    pub fn git_in(&self, dir: &Path, args: &[&str]) -> String {
        let mut cmd = Command::new("git");
        cmd.args(args).current_dir(dir);
        self.env(&mut cmd);
        let out = cmd.output().unwrap();
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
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

    /// Makes a branch from main with one commit writing `file`.
    pub fn branch(&self, name: &str, file: &str, text: &str) {
        self.git(&["checkout", "-q", "-b", name, "main"]);
        self.write(file, text);
        self.commit_all(name);
        self.git(&["checkout", "-q", "main"]);
    }

    /// A branch's tip.
    pub fn tip(&self, rev: &str) -> String {
        self.git(&["rev-parse", rev])
    }

    /// Runs `git-paw` in the main checkout.
    pub fn paw(&self, args: &[&str]) -> Run {
        self.paw_in(&self.dir, args)
    }

    /// Runs `git-paw` in a folder.
    pub fn paw_in(&self, dir: &Path, args: &[&str]) -> Run {
        Run(self.command(dir, args).output().unwrap())
    }

    /// Runs `git-paw` in the main checkout with one more variable set.
    pub fn paw_with(&self, var: (&str, &str), args: &[&str]) -> Run {
        let mut cmd = self.command(&self.dir, args);
        Run(cmd.env(var.0, var.1).output().unwrap())
    }

    /// Starts `git-paw` in the main checkout without waiting for it.
    pub fn spawn_paw(&self, args: &[&str]) -> std::process::Child {
        self.command(&self.dir, args)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap()
    }

    fn command(&self, dir: &Path, args: &[&str]) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_git-paw"));
        cmd.args(args)
            .current_dir(dir)
            .stdin(std::process::Stdio::null());
        self.env(&mut cmd);
        cmd
    }

    /// The state folder git-paw uses for this repository.
    pub fn state(&self) -> PathBuf {
        let root = self.home().join(".local/state/git-paw");
        std::fs::read_dir(&root)
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path()
    }
}

/// A finished `git-paw` run.
pub struct Run(pub Output);

impl Run {
    /// Its exit code.
    pub fn code(&self) -> i32 {
        self.0.status.code().unwrap_or(-1)
    }

    /// Its stdout.
    pub fn out(&self) -> String {
        String::from_utf8_lossy(&self.0.stdout).into_owned()
    }

    /// Its stderr.
    pub fn err(&self) -> String {
        String::from_utf8_lossy(&self.0.stderr).into_owned()
    }

    /// Its stdout as JSON.
    pub fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.0.stdout)
            .unwrap_or_else(|e| panic!("not JSON ({e}): {}\n{}", self.out(), self.err()))
    }

    /// Asserts the exit code, showing the output when it differs.
    pub fn expect(self, code: i32) -> Self {
        assert_eq!(
            self.code(),
            code,
            "stdout:\n{}\nstderr:\n{}",
            self.out(),
            self.err()
        );
        self
    }
}

/// A config with one branch type and a gate that fails when `broken` exists.
pub const GATED: &str = r#"version = 3
[branches.feature]
name = "feat/{name}"
[verify]
gate = ["test"]
[verify.checks]
test = ["sh", "-c", "test ! -f broken"]
"#;
