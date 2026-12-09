//! End-to-end tests for `git paw doctor`.
//!
//! These drive the real binary against throwaway git repositories and observe
//! only its public surface — stdout, stderr, the `--json` document, and the
//! exit code. Every run is isolated with its own `HOME`/XDG directories so the
//! developer's real user-level config and session receipts cannot leak into a
//! verdict.
//!
//! The per-check ✓/⚠/✗ decisions, and each probe over a real repository, are
//! unit-tested in `src/doctor_tests.rs`; what is pinned here is what only a
//! whole run shows: the grouped report, the run outside a repository, that a
//! config load error skips the probes built on it, that detection prints
//! nothing above the report, and that a static run writes nothing.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use assert_cmd::Command as AssertCommand;
use tempfile::TempDir;

/// The nine groups `git paw doctor` reports under.
const GROUPS: [&str; 9] = [
    "Environment",
    "CLIs",
    "Config",
    "Spec system",
    "Bundled scripts",
    "Broker",
    "Coordination",
    "Session",
    "Hygiene",
];

/// A throwaway sandbox: a git repository plus the isolated `HOME` every
/// `git paw` child in this suite runs under.
struct Sandbox {
    _dir: TempDir,
    repo: PathBuf,
    home: PathBuf,
}

impl Sandbox {
    /// Creates a sandbox whose repository has one commit.
    fn new() -> Self {
        Self::build(true)
    }

    /// Creates a sandbox whose "repository" directory is not a git repository.
    fn without_git() -> Self {
        Self::build(false)
    }

    fn build(git: bool) -> Self {
        let dir = TempDir::new().expect("create sandbox");
        let repo = dir.path().join("repo");
        let home = dir.path().join("home");
        std::fs::create_dir_all(&repo).expect("create repo dir");
        std::fs::create_dir_all(&home).expect("create home dir");

        if git {
            for args in [
                vec!["init", "-b", "main"],
                vec!["config", "user.email", "test@test.com"],
                vec!["config", "user.name", "Test"],
            ] {
                Command::new("git")
                    .current_dir(&repo)
                    .args(&args)
                    .output()
                    .unwrap_or_else(|e| panic!("git {args:?}: {e}"));
            }
            std::fs::write(repo.join("README.md"), "# test").expect("write README");
            // Git rewrites .git/index on the first `status` after a commit.
            // Run it here, so that rewrite never happens during a test's
            // check that doctor writes nothing.
            for args in [
                vec!["add", "."],
                vec!["commit", "-m", "initial"],
                vec!["status", "--porcelain"],
            ] {
                Command::new("git")
                    .current_dir(&repo)
                    .args(&args)
                    .output()
                    .unwrap_or_else(|e| panic!("git {args:?}: {e}"));
            }
        }

        Self {
            _dir: dir,
            repo,
            home,
        }
    }

    /// Builds a `git-paw` invocation rooted in the sandbox, with the user-level
    /// config and session directories redirected into the sandbox's `HOME`.
    fn paw(&self, args: &[&str]) -> AssertCommand {
        let mut cmd = AssertCommand::cargo_bin("git-paw").expect("binary exists");
        cmd.args(args)
            .current_dir(&self.repo)
            .env("HOME", &self.home)
            .env("XDG_CONFIG_HOME", self.home.join(".config"))
            .env("XDG_DATA_HOME", self.home.join(".local/share"));
        cmd
    }

    /// Runs `git paw init` so the repository is fully provisioned.
    fn init(&self) {
        self.paw(&["init"]).assert().success();
    }

    /// Runs doctor and returns `(exit code, stdout)`.
    fn doctor(&self, args: &[&str]) -> (i32, String) {
        let mut full = vec!["doctor"];
        full.extend_from_slice(args);
        let out = self.paw(&full).output().expect("run doctor");
        (
            out.status.code().expect("doctor exited via a signal"),
            String::from_utf8_lossy(&out.stdout).to_string(),
        )
    }

    /// Runs `doctor --json` and returns `(exit code, parsed document, stderr)`.
    fn doctor_json(&self) -> (i32, serde_json::Value, String) {
        let out = self
            .paw(&["doctor", "--json"])
            .output()
            .expect("run doctor");
        let stdout = String::from_utf8_lossy(&out.stdout).to_string();
        let parsed = serde_json::from_str(&stdout).unwrap_or_else(|e| {
            panic!("--json stdout should be one JSON document ({e}):\n{stdout}")
        });
        (
            out.status.code().expect("doctor exited via a signal"),
            parsed,
            String::from_utf8_lossy(&out.stderr).to_string(),
        )
    }

    /// Writes `.git-paw/config.toml` with `text`.
    fn write_config(&self, text: &str) {
        std::fs::create_dir_all(self.repo.join(".git-paw")).expect("mkdir .git-paw");
        std::fs::write(self.repo.join(".git-paw/config.toml"), text).expect("write config");
    }

    /// The user skill-override directory for this sandbox's `HOME`.
    fn user_skills_dir(&self) -> PathBuf {
        let config = if cfg!(target_os = "macos") {
            self.home.join("Library").join("Application Support")
        } else {
            self.home.join(".config")
        };
        config.join("git-paw").join("agent-skills")
    }
}

/// Snapshots every file under `root` as `path -> (bytes, modified)`, so a
/// later comparison catches a creation, a deletion, a rewrite with the same
/// bytes and a same-length edit alike.
fn snapshot(root: &Path) -> BTreeMap<PathBuf, (Vec<u8>, std::time::SystemTime)> {
    let mut out = BTreeMap::new();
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
            } else {
                let modified = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
                let bytes = std::fs::read(&path).unwrap_or_default();
                out.insert(path, (bytes, modified));
            }
        }
    }
    out
}

/// Returns every check entry in a parsed `--json` document.
fn checks(document: &serde_json::Value) -> &Vec<serde_json::Value> {
    document["checks"]
        .as_array()
        .unwrap_or_else(|| panic!("the document should carry a checks array: {document}"))
}

/// Writes `<level_dir>/<name>/SKILL.md` with `frontmatter` and a body.
fn write_skill(level_dir: &Path, name: &str, frontmatter: &str) {
    let dir = level_dir.join(name);
    std::fs::create_dir_all(&dir).expect("create skill dir");
    std::fs::write(
        dir.join("SKILL.md"),
        format!("---\n{frontmatter}\n---\n\nbody\n"),
    )
    .expect("write SKILL.md");
}

// ---------------------------------------------------------------------------
// The grouped report
// ---------------------------------------------------------------------------

#[test]
fn doctor_prints_a_grouped_report_with_a_status_on_every_check() {
    let sandbox = Sandbox::new();
    sandbox.init();
    let (_, stdout) = sandbox.doctor(&[]);

    for group in GROUPS {
        assert!(
            stdout.contains(group),
            "the report should carry the '{group}' group; got:\n{stdout}"
        );
    }

    // Every non-heading, non-summary body line opens with a status glyph.
    let body: Vec<&str> = stdout
        .lines()
        .filter(|l| l.starts_with("  ") && !l.trim_start().starts_with('\u{21b3}'))
        .collect();
    assert!(!body.is_empty(), "the report should have checks:\n{stdout}");
    for line in body {
        let glyph = line.trim_start().chars().next().unwrap_or(' ');
        assert!(
            ['\u{2713}', '\u{26a0}', '\u{2717}', '\u{25cb}'].contains(&glyph),
            "every check line should open with ✓/⚠/✗/○; got: {line:?}"
        );
    }
}

#[test]
fn doctor_outside_a_git_repository_fails_with_a_remedy() {
    let sandbox = Sandbox::without_git();
    let (code, document, _) = sandbox.doctor_json();

    let repo_check = checks(&document)
        .iter()
        .find(|c| c["group"] == "Environment" && c["name"] == "git repository")
        .unwrap_or_else(|| panic!("the Environment group should report on the repository"));
    assert_eq!(repo_check["status"], "fail", "check: {repo_check}");
    assert!(
        !repo_check["remedy"].as_str().unwrap_or("").is_empty(),
        "the ✗ needs a remedy; check: {repo_check}"
    );
    assert_ne!(code, 0, "a ✗ means a non-zero exit");
}

// ---------------------------------------------------------------------------
// Read-only
// ---------------------------------------------------------------------------

/// preflight-diagnostics: a static run creates, modifies and deletes nothing —
/// under the repository (config, installed packages, both CLI settings files,
/// including grant residue the advisory reports) or under `HOME` (a user skill
/// override the skill-sources probe resolves).
#[test]
fn doctor_does_not_mutate_the_repository() {
    let sandbox = Sandbox::new();
    sandbox.init();
    write_skill(
        &sandbox.user_skills_dir(),
        "coordination",
        "name: coordination\ndescription: mine",
    );
    write_skill(
        &sandbox.repo.join(".agents").join("skills"),
        "cli-setup",
        "name: cli-setup\ndescription: x",
    );
    let claude = sandbox.repo.join(".claude");
    std::fs::create_dir_all(&claude).expect("mkdir .claude");
    std::fs::write(
        claude.join("settings.json"),
        r#"{"allowed_bash_prefixes":["git "]}"#,
    )
    .expect("write shared settings");
    std::fs::write(
        claude.join("settings.local.json"),
        r#"{"permissions":{"allow":["Bash(curl *)","Bash(git push:*)"]}}"#,
    )
    .expect("write local settings");

    let before = (snapshot(&sandbox.repo), snapshot(&sandbox.home));
    assert!(
        before.0.keys().any(|p| p.ends_with("config.toml")),
        "the snapshot should cover .git-paw/ state"
    );

    sandbox.doctor(&[]);
    let (_, document, _) = sandbox.doctor_json();
    for name in ["project CLI grant residue", "project CLI grants"] {
        assert!(
            checks(&document)
                .iter()
                .any(|c| c["name"] == name && c["status"] == "warn"),
            "the run should have read the settings files ({name}): {document}"
        );
    }

    assert_eq!(
        before,
        (snapshot(&sandbox.repo), snapshot(&sandbox.home)),
        "doctor must not create, modify, or delete any file under the repository or HOME"
    );
}

// ---------------------------------------------------------------------------
// A config that does not load
// ---------------------------------------------------------------------------

/// Scenarios "A TOML error does not read as a disabled broker", "Environment
/// and hygiene are still reported" and "JSON carries the not-evaluated
/// checks": a config that turns the broker, supervisor and spec system on,
/// with a syntax error on line 2.
#[test]
fn a_config_syntax_error_skips_the_config_derived_groups_instead_of_defaulting() {
    let sandbox = Sandbox::new();
    sandbox.write_config(
        "[broker]\nenabled = = true\n[supervisor]\nenabled = true\n\
         [specs]\ntype = \"openspec\"\n",
    );
    let (code, document, _) = sandbox.doctor_json();
    assert_ne!(code, 0, "the Config \u{2717} fails the run: {document}");
    assert_eq!(document["status"], "fail", "{document}");

    for group in ["Broker", "Coordination", "Spec system"] {
        let entries: Vec<_> = checks(&document)
            .iter()
            .filter(|c| c["group"] == group)
            .collect();
        assert_eq!(entries.len(), 1, "{group}: {document}");
        assert_eq!(entries[0]["status"], "skipped", "{group}: {document}");
        assert!(
            entries[0]["detail"]
                .as_str()
                .is_some_and(|d| d.starts_with("not evaluated")),
            "{group}: {document}"
        );
    }
    let text = document.to_string();
    for defaulted in ["disabled", "no spec system configured"] {
        assert!(!text.contains(defaulted), "{defaulted:?} in: {document}");
    }
    assert!(
        checks(&document).iter().any(|c| c["group"] == "Config"
            && c["status"] == "fail"
            && c["detail"].as_str().is_some_and(|d| d.contains("line 2"))),
        "the Config ✗ names the line: {document}"
    );

    for name in ["git", "tmux"] {
        assert!(
            checks(&document)
                .iter()
                .any(|c| c["group"] == "Environment" && c["name"] == name),
            "Environment still reports {name}: {document}"
        );
    }
    assert!(
        checks(&document).iter().any(|c| c["group"] == "Hygiene"
            && c["status"] == "warn"
            && c["detail"]
                .as_str()
                .is_some_and(|d| d.contains(".git-paw/tmp/"))),
        "the missing .gitignore entry warns: {document}"
    );
}

/// `preflight-diagnostics` "A committed default CLI is absent on this
/// machine": the CLIs group carries a ⚠ row naming the key and file with a
/// remedy, and detection prints nothing above the report.
#[test]
fn an_absent_configured_cli_is_a_warning_row_not_a_stderr_line() {
    let sandbox = Sandbox::new();
    sandbox.write_config(
        "default_cli = \"claude-oss\"\n\
         \n\
         [clis.claude-oss]\n\
         command = \"claude-oss\"\n",
    );

    let (_, document, stderr) = sandbox.doctor_json();
    assert!(
        !stderr.contains("custom CLI 'claude-oss' not found"),
        "stderr: {stderr}"
    );
    let row = checks(&document)
        .iter()
        .find(|c| c["id"] == "clis.configured-claude-oss")
        .unwrap_or_else(|| panic!("no configured-CLI row: {document}"));
    assert_eq!(row["group"], "CLIs", "row: {row}");
    assert_eq!(row["status"], "warn", "row: {row}");
    let detail = row["detail"].as_str().unwrap_or_default();
    assert!(
        detail.contains("default_cli in .git-paw/config.toml"),
        "detail: {detail}"
    );
    let remedy = row["remedy"].as_str().unwrap_or_default();
    assert!(
        remedy.contains("[clis.claude-oss] command"),
        "remedy: {remedy}"
    );
}
