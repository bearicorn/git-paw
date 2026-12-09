//! End-to-end tests for the per-CLI live smoke (`git paw doctor --live
//! --cli <NAME>`, `preflight-diagnostics`) and for the rule that neither the
//! static report nor plain `--live` runs an AI CLI.
//!
//! A stub CLI (a small Python script, so its foreground process is not a
//! shell) prints a version, shows its own readiness marker, and exits on
//! end-of-input. The scoring table is unit-tested over the fake terminal in
//! `src/live_cli.rs`; here the real binary drives a real, private tmux server
//! once for the reaches-readiness path.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use assert_cmd::Command as AssertCommand;
use tempfile::TempDir;

struct Sandbox {
    _dir: TempDir,
    repo: PathBuf,
    home: PathBuf,
    bin: PathBuf,
}

fn tmux_available() -> bool {
    Command::new("tmux")
        .arg("-V")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn python3_available() -> bool {
    Command::new("python3")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn write_exe(path: &Path, body: &str) {
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

impl Sandbox {
    fn new() -> Self {
        let dir = TempDir::new().unwrap();
        let repo = dir.path().join("repo");
        let home = dir.path().join("home");
        let bin = dir.path().join("bin");
        for d in [&repo, &home, &bin] {
            std::fs::create_dir_all(d).unwrap();
        }
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.email", "t@e.st"][..],
            &["config", "user.name", "Test"][..],
        ] {
            Command::new("git")
                .current_dir(&repo)
                .args(args)
                .output()
                .unwrap();
        }
        std::fs::write(repo.join("README.md"), "x").unwrap();
        Command::new("git")
            .current_dir(&repo)
            .args(["add", "."])
            .output()
            .unwrap();
        Command::new("git")
            .current_dir(&repo)
            .args(["commit", "-q", "-m", "init"])
            .output()
            .unwrap();
        Self {
            _dir: dir,
            repo,
            home,
            bin,
        }
    }

    /// A `claude` on PATH that records every execution in `claude.log`.
    fn recording_claude(&self) -> PathBuf {
        let log = self.bin.join("claude.log");
        write_exe(
            &self.bin.join("claude"),
            &format!(
                "#!/bin/sh\necho \"$*\" >> '{}'\necho '2.1.0 (Claude Code)'\n",
                log.display()
            ),
        );
        log
    }

    /// The stub CLI, registered as `[clis.stub]` with its own readiness
    /// marker.
    fn stub_cli(&self) {
        let exe = self.bin.join("stub-cli");
        write_exe(
            &exe,
            "#!/usr/bin/env python3\n\
             import sys\n\
             if '--version' in sys.argv:\n\
             \x20   print('stub 1.5.0')\n\
             \x20   sys.exit(0)\n\
             print('STUB READY >', flush=True)\n\
             try:\n\
             \x20   sys.stdin.read()\n\
             except KeyboardInterrupt:\n\
             \x20   pass\n",
        );
        std::fs::create_dir_all(self.repo.join(".git-paw")).unwrap();
        std::fs::write(
            self.repo.join(".git-paw/config.toml"),
            format!(
                "[clis.stub]\ncommand = \"{}\"\n[clis.stub.prompt_profile]\nreadiness_markers = [\"STUB READY\"]\n",
                exe.display()
            ),
        )
        .unwrap();
    }

    fn paw(&self, args: &[&str]) -> AssertCommand {
        let mut cmd = AssertCommand::cargo_bin("git-paw").unwrap();
        cmd.args(args)
            .current_dir(&self.repo)
            .env("HOME", &self.home)
            .env("XDG_CONFIG_HOME", self.home.join(".config"))
            .env("XDG_DATA_HOME", self.home.join(".local/share"))
            .env(
                "PATH",
                format!(
                    "{}:{}",
                    self.bin.display(),
                    std::env::var("PATH").unwrap_or_default()
                ),
            );
        cmd
    }
}

/// Spec scenario "`--cli` requires `--live`".
#[test]
fn cli_requires_live() {
    let sb = Sandbox::new();
    let out = sb.paw(&["doctor", "--cli", "claude"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2), "usage error");
    assert!(String::from_utf8_lossy(&out.stderr).contains("--live"));
}

/// Spec scenario "Tier reporting does not run the CLI": the static report
/// shows the detected CLI without executing it.
#[test]
fn the_static_report_does_not_run_the_cli() {
    let sb = Sandbox::new();
    let log = sb.recording_claude();
    let out = sb.paw(&["doctor", "--json"]).output().unwrap();
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).expect("json");
    assert!(
        doc["checks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["id"] == "clis.detected"
                && c["detail"].as_str().unwrap_or("").contains("claude")),
        "claude detected"
    );
    assert!(
        !log.exists(),
        "the static report ran the CLI: {:?}",
        std::fs::read_to_string(&log)
    );
}

/// Spec scenarios "A CLI that reaches readiness passes" (one tmux
/// end-to-end run), "`--json --live --cli` names the installed version" and
/// "Plain `--live` still spawns no AI CLI" (the roster `claude` on PATH is
/// never executed; only the named stub is).
#[test]
fn a_stub_cli_reaches_readiness_on_a_private_server() {
    if !tmux_available() || !python3_available() {
        eprintln!("skipped: needs tmux and python3");
        return;
    }
    let sb = Sandbox::new();
    let claude_log = sb.recording_claude();
    sb.stub_cli();
    // The stub is a python3 script; under a loaded parallel run it can take
    // longer than the 2 s production readiness wait to draw its prompt.
    let out = sb
        .paw(&["doctor", "--json", "--live", "--cli", "stub"])
        .env("GIT_PAW_READINESS_TIMEOUT_MS", "20000")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let doc: serde_json::Value = serde_json::from_str(&stdout)
        .unwrap_or_else(|e| panic!("one JSON document ({e}):\n{stdout}"));
    let checks = doc["checks"].as_array().unwrap();
    let check = |step: &str| {
        checks
            .iter()
            .find(|c| c["id"] == format!("live-smoke.cli-stub-{step}"))
            .unwrap_or_else(|| panic!("no {step} check in {stdout}"))
    };
    assert!(
        check("detection")["detail"]
            .as_str()
            .unwrap()
            .contains("1.5.0")
    );
    for step in ["detection", "launch", "readiness", "liveness", "exit"] {
        assert_eq!(check(step)["status"], "ok", "{step}: {}", check(step));
    }
    assert!(
        !sb.repo.join(".git-paw/tmp/live-cli-stub").exists(),
        "the throwaway tree is removed"
    );
    assert!(!claude_log.exists(), "plain --live ran the roster CLI");
}

/// Spec scenario "The JSON report carries the support array": one roster CLI
/// and one custom CLI on PATH give two entries; the custom one has a null
/// tier, and the schema version stays 1.
#[test]
fn the_json_report_carries_the_support_array() {
    let sb = Sandbox::new();
    sb.recording_claude();
    let agent = sb.bin.join("my-agent");
    write_exe(&agent, "#!/bin/sh\nexit 0\n");
    std::fs::create_dir_all(sb.repo.join(".git-paw")).unwrap();
    std::fs::write(
        sb.repo.join(".git-paw/config.toml"),
        format!("[clis.my-agent]\ncommand = \"{}\"\n", agent.display()),
    )
    .unwrap();
    // Only the sandbox's CLIs on PATH, so no other installed CLI is listed.
    let out = sb
        .paw(&["doctor", "--json"])
        .env("PATH", format!("{}:/usr/bin:/bin", sb.bin.display()))
        .output()
        .unwrap();
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).expect("json");
    assert_eq!(doc["schema_version"], 1);
    let support = doc["support"].as_array().expect("support array");
    assert_eq!(support.len(), 2, "{support:?}");
    let mine = support
        .iter()
        .find(|e| e["binary"] == "my-agent")
        .expect("my-agent");
    assert!(mine["tier"].is_null());
    assert_eq!(mine["custom"], true);
    let claude = support
        .iter()
        .find(|e| e["binary"] == "claude")
        .expect("claude");
    assert_eq!(claude["custom"], false);
}

/// Spec scenario "Plain `--live` still spawns no AI CLI": the lifecycle
/// smoke runs its dummy CLI, never a detected one.
#[test]
fn plain_live_spawns_no_ai_cli() {
    let sb = Sandbox::new();
    let log = sb.recording_claude();
    let out = sb.paw(&["doctor", "--json", "--live"]).output().unwrap();
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).expect("json");
    let ids: Vec<&str> = doc["checks"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|c| c["id"].as_str())
        .collect();
    assert!(
        ids.iter().any(|id| id.starts_with("live-smoke.")),
        "{ids:?}"
    );
    assert!(
        !ids.iter().any(|id| id.starts_with("live-smoke.cli-")),
        "{ids:?}"
    );
    assert!(
        !log.exists(),
        "plain --live ran the CLI: {:?}",
        std::fs::read_to_string(&log)
    );
}
