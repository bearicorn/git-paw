//! End-to-end tests for `git paw setup-cli`, through the real binary.
//!
//! `HOME` is redirected into the sandbox and stdin is never a terminal, so a
//! run can only ever touch the throwaway repository, and the confirmation
//! gate's no-terminal branch is the default rather than a special case.
//!
//! The shipped `claude` fact row is verified (see the change's fact gate), so
//! the writing paths are exercised here through the binary itself. The pure
//! planning, rendering, undo and apply layers have their own unit tests in
//! `src/cli_setup/` and `src/commands/setup_cli.rs`; `init` writing no CLI
//! settings is checked in `tests/cli_init_orchestrator_export.rs`.

use std::path::{Path, PathBuf};
use std::process::Command;

use assert_cmd::Command as AssertCommand;
use tempfile::TempDir;

/// A throwaway repository with an isolated `HOME`.
struct Sandbox {
    _dir: TempDir,
    repo: PathBuf,
    home: PathBuf,
}

impl Sandbox {
    fn new() -> Self {
        let dir = TempDir::new().expect("create sandbox");
        let repo = dir.path().join("repo");
        let home = dir.path().join("home");
        std::fs::create_dir_all(&repo).expect("create repo");
        std::fs::create_dir_all(&home).expect("create home");
        for args in [
            vec!["init", "-q", "-b", "main"],
            vec!["config", "user.email", "t@test.invalid"],
            vec!["config", "user.name", "Test"],
            // A developer's global ignore file must not decide whether the
            // exclusion line is planned.
            vec!["config", "core.excludesFile", "/dev/null"],
            vec!["commit", "-q", "--allow-empty", "-m", "initial"],
        ] {
            let out = Command::new("git")
                .current_dir(&repo)
                .args(&args)
                .output()
                .unwrap_or_else(|e| panic!("git {args:?}: {e}"));
            assert!(out.status.success(), "git {args:?} failed");
        }
        Self {
            _dir: dir,
            repo,
            home,
        }
    }

    /// Runs `git-paw` in the sandbox with stdin closed, so it is never a
    /// terminal.
    fn paw(&self, args: &[&str]) -> AssertCommand {
        let mut cmd = AssertCommand::cargo_bin("git-paw").expect("binary exists");
        cmd.args(args)
            .current_dir(&self.repo)
            .env("HOME", &self.home)
            .env("XDG_CONFIG_HOME", self.home.join(".config"))
            .env("XDG_DATA_HOME", self.home.join(".local/share"))
            .write_stdin("");
        cmd
    }

    /// Runs `setup-cli` and returns `(exit code, stdout, stderr)`.
    fn setup(&self, args: &[&str]) -> (i32, String, String) {
        let mut full = vec!["setup-cli"];
        full.extend_from_slice(args);
        let out = self.paw(&full).output().expect("run setup-cli");
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).to_string(),
            String::from_utf8_lossy(&out.stderr).to_string(),
        )
    }

    fn settings(&self) -> PathBuf {
        self.repo.join(".claude/settings.local.json")
    }

    fn record(&self) -> PathBuf {
        self.repo.join(".git/git-paw/cli-setup.json")
    }

    fn write_settings(&self, body: &str) {
        let path = self.settings();
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(path, body).expect("write settings");
    }

    fn git_status(&self) -> String {
        let out = Command::new("git")
            .current_dir(&self.repo)
            .args(["status", "--porcelain"])
            .output()
            .expect("git status");
        String::from_utf8_lossy(&out.stdout).to_string()
    }

    /// Asserts that neither the settings file nor the record exists.
    fn assert_wrote_nothing(&self) {
        assert!(
            !self.settings().exists(),
            "a refused or unattempted run must create no settings file"
        );
        assert!(
            !self.record().exists(),
            "a refused or unattempted run must create no setup record"
        );
    }
}

/// Every byte under a directory, for a "nothing changed" comparison.
fn byte_snapshot(root: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
    let mut out = std::collections::BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() {
                stack.push(path);
            } else if let Ok(bytes) = std::fs::read(&path) {
                out.insert(path, bytes);
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Writing, recording and undo (cli-setup: "Writing requires confirmation on
// a terminal or an explicit --yes", "Writes add only the planned entries",
// "Every write is recorded", "Undo removes exactly what git-paw added";
// approval-command-safety: "No permission grants are seeded into agent CLI
// settings files")
// ---------------------------------------------------------------------------

#[test]
fn yes_applies_the_plan_records_it_and_leaves_git_status_clean() {
    let sandbox = Sandbox::new();

    // A dry run writes nothing, even with --yes.
    let (code, _out, err) = sandbox.setup(&["claude", "--allowlist", "--dry-run", "--yes"]);
    assert_eq!(code, 0, "{err}");
    sandbox.assert_wrote_nothing();

    // No terminal and no --yes: nothing attempted, and stderr says what to do.
    let (code, _out, err) = sandbox.setup(&["claude", "--allowlist"]);
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("--yes"), "stderr must name --yes: {err}");
    assert!(
        !err.contains("Cancelled."),
        "a bare cancellation leaves the user with nothing to act on: {err}"
    );
    sandbox.assert_wrote_nothing();

    let (code, out, err) = sandbox.setup(&["claude", "--allowlist", "--yes"]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("Applied"), "{out}");

    let written: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(sandbox.settings()).expect("settings"))
            .expect("valid json");
    let allow = written["permissions"]["allow"]
        .as_array()
        .expect("allow")
        .clone();
    assert_eq!(allow.len(), 12, "the twelve grant-table entries");
    assert!(
        allow
            .iter()
            .any(|v| v == "Bash(.git-paw/skills/orchestrator/scripts/sweep.sh events *)"),
        "the read-only events grant must be written; got {allow:?}"
    );
    assert!(
        written["permissions"]["deny"]
            .as_array()
            .expect("deny")
            .iter()
            .any(|v| v == "Edit(**/.git-paw/scripts/**)")
    );
    assert!(
        written["permissions"]["deny"]
            .as_array()
            .expect("deny")
            .iter()
            .any(|v| v == "Edit(**/.git-paw/skills/**)")
    );

    let record: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(sandbox.record()).expect("record"))
            .expect("valid json");
    assert!(record["schema_version"].is_number());
    assert!(!record["entries"].as_array().expect("entries").is_empty());

    assert_eq!(
        sandbox.git_status(),
        "",
        "the created file is excluded, so the working tree stays clean"
    );

    // A worktree added later is not extended: no settings directory there,
    // and the main checkout's file and the record stay byte-identical.
    let settings_before = std::fs::read(sandbox.settings()).expect("settings");
    let record_before = std::fs::read(sandbox.record()).expect("record");
    let wt = sandbox.repo.join(".git-paw/worktrees/feat-x");
    std::fs::create_dir_all(wt.parent().expect("parent")).expect("mkdir");
    let added = Command::new("git")
        .current_dir(&sandbox.repo)
        .args([
            "worktree",
            "add",
            "-q",
            &wt.to_string_lossy(),
            "-b",
            "feat/x",
        ])
        .output()
        .expect("git worktree add");
    assert!(added.status.success(), "git worktree add");
    assert!(
        !wt.join(".claude").exists(),
        "no settings directory is created in a worktree"
    );
    assert_eq!(
        std::fs::read(sandbox.settings()).expect("settings"),
        settings_before
    );
    assert_eq!(
        std::fs::read(sandbox.record()).expect("record"),
        record_before
    );

    // Read-only commands leave the record and the files it names untouched.
    sandbox.paw(&["init"]).assert().success();
    let before = byte_snapshot(&sandbox.repo);
    for args in [
        vec!["status"],
        vec!["list-clis"],
        vec!["doctor"],
        vec!["setup-cli", "claude", "--allowlist", "--dry-run"],
    ] {
        let _ = sandbox.paw(&args).output();
    }
    assert_eq!(
        byte_snapshot(&sandbox.repo),
        before,
        "no read-only command may touch the setup record or the files it names"
    );
}

#[test]
fn undo_removes_what_was_added_and_keeps_what_the_user_had() {
    let sandbox = Sandbox::new();
    sandbox.write_settings(r#"{"permissions":{"allow":["Bash(make test *)"]}}"#);
    sandbox
        .paw(&["setup-cli", "claude", "--allowlist", "--yes"])
        .assert()
        .success();

    // Undo is gated like setup: no terminal and no --yes removes nothing.
    let before = std::fs::read_to_string(sandbox.settings()).expect("settings");
    let (code, _out, err) = sandbox.setup(&["claude", "--undo"]);
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("--yes"), "{err}");
    assert_eq!(
        std::fs::read_to_string(sandbox.settings()).expect("settings"),
        before,
        "every recorded entry stays in place"
    );

    let (code, out, err) = sandbox.setup(&["claude", "--undo", "--yes"]);
    assert_eq!(code, 0, "{err}");
    assert!(out.contains("Removed"), "{out}");

    let left: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(sandbox.settings()).expect("settings"))
            .expect("valid json");
    let allow: Vec<&str> = left["permissions"]["allow"]
        .as_array()
        .expect("allow")
        .iter()
        .filter_map(serde_json::Value::as_str)
        .collect();
    assert_eq!(allow, vec!["Bash(make test *)"]);
}

// The MCP surface is guarded where it is actually defined, over the live
// tool registry and its frozen allowlist:
// `mcp::server::tests::no_tool_applies_cli_setup_or_writes_cli_settings`.
// A `git paw mcp --help` grep was tried here first and dropped: `--help`
// enumerates no tools, so it would stay green if a setup tool were added.
