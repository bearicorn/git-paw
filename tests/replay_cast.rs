//! `session-logging` "Animated replay via --cast", end to end: `git paw
//! replay <agent> --cast` runs whatever `asciinema` is first on `PATH`, here
//! a stub script that records its arguments.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tempfile::TempDir;

mod helpers;
use helpers::{TestRepo, setup_test_repo};

const RECORD: &str = "paw-x-20261018T100000Z";

const MANIFEST: &str = r#"{"version":1,"session":"paw-x","repo_path":"/repo","started_at":"2026-10-18T10:00:00Z","agents":[{"agent_id":"feat-a","branch":"feat/a","cli":"claude","worktree_path":"/wt","start_commit":"","attached_at":"2026-10-18T10:00:01Z"}]}"#;

const CAST: &str = "{\"version\":2,\"width\":80,\"height\":24,\"timestamp\":1792317600}\n\
                    [0.5,\"o\",\"hello\"]\n";

/// A repository whose one record holds `feat/a`'s capture `file`, and a
/// `bin` directory for the stub player.
struct Sandbox {
    repo: TestRepo,
    home: TempDir,
    bin: TempDir,
}

impl Sandbox {
    fn new(file: &str, contents: &str) -> Self {
        let repo = setup_test_repo();
        let dir = repo.path().join(".git-paw/logs").join(RECORD);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("manifest.json"), MANIFEST).unwrap();
        std::fs::write(dir.join(file), contents).unwrap();
        // git-paw needs git; linking it in keeps any other `asciinema` off
        // the child's PATH.
        let bin = TempDir::new().unwrap();
        let git = String::from_utf8(
            Command::new("sh")
                .args(["-c", "command -v git"])
                .output()
                .unwrap()
                .stdout,
        )
        .unwrap();
        std::os::unix::fs::symlink(git.trim(), bin.path().join("git")).unwrap();
        Self {
            repo,
            home: TempDir::new().unwrap(),
            bin,
        }
    }

    /// The capture's path as git-paw names it: under the repository root
    /// git reports, which resolves symbolic links such as macOS's `/var`.
    fn capture(&self, file: &str) -> PathBuf {
        self.repo
            .path()
            .canonicalize()
            .unwrap()
            .join(".git-paw/logs")
            .join(RECORD)
            .join(file)
    }

    /// Installs a stub `asciinema` that writes its arguments, one per line,
    /// to `args.txt` beside it and exits with `code`.
    fn stub_player(&self, code: i32) -> PathBuf {
        let args = self.bin.path().join("args.txt");
        let stub = self.bin.path().join("asciinema");
        std::fs::write(
            &stub,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\nexit {code}\n",
                args.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        args
    }

    /// `git paw replay feat/a --cast` with only the stub directory on
    /// `PATH`.
    fn replay_cast(&self) -> Output {
        Command::new(assert_cmd::cargo::cargo_bin("git-paw"))
            .args(["replay", "feat/a", "--cast"])
            .current_dir(self.repo.path())
            .env("HOME", self.home.path())
            .env("PATH", self.bin.path())
            .env("NO_COLOR", "1")
            .env_remove("XDG_DATA_HOME")
            .env_remove("XDG_CONFIG_HOME")
            .output()
            .expect("run git paw replay")
    }
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn read_args(path: &Path) -> Vec<String> {
    std::fs::read_to_string(path)
        .expect("the stub player ran")
        .lines()
        .map(str::to_owned)
        .collect()
}

#[test]
fn played_through_asciinema() {
    let sandbox = Sandbox::new("feat--a.cast", CAST);
    let args = sandbox.stub_player(0);
    let out = sandbox.replay_cast();
    assert!(out.status.success(), "{}", stderr(&out));
    let cast = sandbox.capture("feat--a.cast");
    assert_eq!(
        read_args(&args),
        ["play".to_string(), cast.display().to_string()]
    );
}

#[test]
fn player_failure_propagates() {
    let sandbox = Sandbox::new("feat--a.cast", CAST);
    sandbox.stub_player(1);
    let out = sandbox.replay_cast();
    assert!(!out.status.success());
    assert!(stderr(&out).contains("status 1"), "{}", stderr(&out));
}

#[test]
fn no_player_installed() {
    let sandbox = Sandbox::new("feat--a.cast", CAST);
    let out = sandbox.replay_cast();
    assert!(!out.status.success());
    let cast = sandbox.capture("feat--a.cast");
    assert!(
        stderr(&out).contains(&cast.display().to_string()),
        "{}",
        stderr(&out)
    );
}

#[test]
fn legacy_capture_has_no_timing() {
    let sandbox = Sandbox::new("feat--a.log", "bytes");
    let args = sandbox.stub_player(0);
    let out = sandbox.replay_cast();
    assert!(!out.status.success());
    assert!(stderr(&out).contains("--raw"), "{}", stderr(&out));
    assert!(!args.exists(), "no player runs for a legacy capture");
}
