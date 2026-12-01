//! End-to-end tests for `git paw doctor`.
//!
//! These drive the real binary against throwaway git repositories and observe
//! only its public surface — stdout, the `--json` document, and the exit code.
//! Every run is isolated with its own `HOME`/XDG directories so the developer's
//! real user-level config and session receipts cannot leak into a verdict.
//!
//! The per-check ✓/⚠/✗ decisions are unit-tested over injected state in
//! `src/doctor_tests.rs`; what is pinned here is the end-to-end contract the
//! `preflight-diagnostics` capability specifies: the grouped report, the
//! exit-code rule, the `--json` shape, and that a static run mutates nothing.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use assert_cmd::Command as AssertCommand;
use serial_test::serial;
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

    /// Runs `doctor --json` and returns `(exit code, parsed document)`.
    fn doctor_json(&self) -> (i32, serde_json::Value) {
        self.doctor_json_with(&[], &[])
    }

    /// Runs `doctor --json` with extra flags and environment, returning
    /// `(exit code, parsed document)`.
    fn doctor_json_with(&self, args: &[&str], env: &[(&str, &str)]) -> (i32, serde_json::Value) {
        let mut full = vec!["doctor", "--json"];
        full.extend_from_slice(args);
        let mut cmd = self.paw(&full);
        for (key, value) in env {
            cmd.env(key, value);
        }
        let out = cmd.output().expect("run doctor");
        let stdout = String::from_utf8_lossy(&out.stdout).to_string();
        let parsed = serde_json::from_str(&stdout).unwrap_or_else(|e| {
            panic!("--json stdout should be one JSON document ({e}):\n{stdout}")
        });
        (
            out.status.code().expect("doctor exited via a signal"),
            parsed,
        )
    }
}

/// Snapshots every file under `root` as `path -> (len, modified)`, so a later
/// comparison catches a creation, a deletion, and an in-place rewrite alike.
fn snapshot(root: &Path) -> BTreeMap<PathBuf, (u64, std::time::SystemTime)> {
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
                out.insert(path, (meta.len(), modified));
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
fn every_non_passing_check_prints_a_remedy() {
    // A bare repository has no `.git-paw/` at all, so several checks are
    // non-✓ — each one must still say what to do about it.
    let sandbox = Sandbox::new();
    let (_, document) = sandbox.doctor_json();

    let non_passing: Vec<&serde_json::Value> = checks(&document)
        .iter()
        .filter(|c| c["status"] != "ok")
        .collect();
    assert!(
        !non_passing.is_empty(),
        "an unprovisioned repository should produce non-✓ checks: {document}"
    );
    for check in non_passing {
        let remedy = check["remedy"].as_str().unwrap_or("");
        assert!(
            !remedy.trim().is_empty(),
            "every ⚠/✗ check needs a remedy; got: {check}"
        );
    }
}

#[test]
fn doctor_outside_a_git_repository_fails_with_a_remedy() {
    let sandbox = Sandbox::without_git();
    let (code, document) = sandbox.doctor_json();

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
// Exit-code contract
// ---------------------------------------------------------------------------

// preflight-diagnostics / Scenario: A bundled script is missing — in an
// initialised repository, a missing package helper is ✗ naming `git paw init`.
#[test]
fn a_missing_package_helper_fails_naming_init() {
    let sandbox = Sandbox::new();
    sandbox.init();
    std::fs::remove_file(
        sandbox
            .repo
            .join(".git-paw/skills/orchestrator/scripts/sweep.sh"),
    )
    .expect("remove sweep.sh");
    let (code, document) = sandbox.doctor_json();

    let sweep = checks(&document)
        .iter()
        .find(|c| {
            c["group"] == "Bundled scripts"
                && c["name"] == "sweep.sh"
                && c["detail"]
                    .as_str()
                    .is_some_and(|d| d.contains(".git-paw/skills/orchestrator/scripts/sweep.sh"))
        })
        .unwrap_or_else(|| panic!("sweep.sh should be checked: {document}"));
    assert_eq!(sweep["status"], "fail");
    assert!(
        sweep["remedy"]
            .as_str()
            .unwrap_or("")
            .contains("git paw init"),
        "the remedy should point at `git paw init`; check: {sweep}"
    );
    assert_ne!(code, 0);
}

#[test]
fn provisioning_resolves_the_bundled_script_failures_and_warnings_alone_exit_zero() {
    let sandbox = Sandbox::new();
    sandbox.init();
    let (code, document) = sandbox.doctor_json();

    let scripts: Vec<&serde_json::Value> = checks(&document)
        .iter()
        .filter(|c| c["group"] == "Bundled scripts")
        .collect();
    assert!(!scripts.is_empty(), "document: {document}");
    for check in &scripts {
        assert_ne!(
            check["status"], "fail",
            "`git paw init` should resolve every bundled-script ✗; check: {check}"
        );
    }

    // Whatever warnings this machine produces, a ⚠ alone never fails the
    // process — only a ✗ does.
    if !checks(&document).iter().any(|c| c["status"] == "fail") {
        assert_eq!(code, 0, "⚠-only reports exit 0; document: {document}");
    }
}

// ---------------------------------------------------------------------------
// `--json`
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Spec-workflow reachability (GP-30)
// ---------------------------------------------------------------------------

/// The repo-relative path of the `/opsx:apply` definition doctor looks for.
const OPSX_APPLY_DEFINITION: &str = ".claude/commands/opsx/apply.md";

impl Sandbox {
    /// Provisions an `OpenSpec` repository whose single discovered change
    /// resolves to the `claude` worker CLI, under the given placement, with
    /// the `/opsx:apply` definition present at the root and either committed
    /// or left ignored.
    fn with_openspec_workflow(&self, placement: &str, committed: bool) {
        std::fs::write(
            self.repo.join(".git-paw/config.toml"),
            format!(
                "default_spec_cli = \"claude\"\n\
                 worktree_placement = \"{placement}\"\n\
                 \n\
                 [specs]\n\
                 type = \"openspec\"\n\
                 dir = \"openspec/changes\"\n"
            ),
        )
        .expect("write config");

        let change = self.repo.join("openspec/changes/demo-change");
        std::fs::create_dir_all(&change).expect("create change dir");
        std::fs::write(change.join("tasks.md"), "## 1. Work\n\n- [ ] 1.1 do it\n")
            .expect("write tasks.md");

        let definition = self.repo.join(OPSX_APPLY_DEFINITION);
        std::fs::create_dir_all(definition.parent().expect("has a parent"))
            .expect("create definition dir");
        std::fs::write(&definition, "# /opsx:apply\n").expect("write definition");

        if committed {
            self.git(&["add", "--", OPSX_APPLY_DEFINITION]);
            self.git(&["commit", "-m", "add the workflow definition"]);
        } else {
            // The real GP-30 condition: the spec tool's directory is ignored,
            // so the definition can never travel into a worktree.
            std::fs::write(self.repo.join(".gitignore"), ".claude/\n").expect("write .gitignore");
        }
    }

    /// Commits everything git will take, so a linked worktree checks it out.
    fn commit_all(&self) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-m", "provision"]);
    }

    /// Runs `git` in the repository, asserting it succeeded.
    fn git(&self, args: &[&str]) {
        let out = Command::new("git")
            .current_dir(&self.repo)
            .args(args)
            .output()
            .unwrap_or_else(|e| panic!("git {args:?}: {e}"));
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// Runs `doctor --json` from `dir` instead of the repository root.
    fn doctor_json_in(&self, dir: &Path) -> serde_json::Value {
        let mut cmd = self.paw(&["doctor", "--json"]);
        cmd.current_dir(dir);
        let out = cmd.output().expect("run doctor");
        let stdout = String::from_utf8_lossy(&out.stdout).to_string();
        serde_json::from_str(&stdout).unwrap_or_else(|e| {
            panic!("--json stdout should be one JSON document ({e}):\n{stdout}")
        })
    }
}

/// Returns the spec-workflow check from a parsed `--json` document.
fn spec_workflow_check(document: &serde_json::Value) -> &serde_json::Value {
    checks(document)
        .iter()
        .find(|c| c["name"] == "spec workflow")
        .unwrap_or_else(|| panic!("the report should carry the spec-workflow check: {document}"))
}

#[test]
fn a_family_variant_finds_its_familys_workflow_definitions() {
    // preflight-diagnostics scenario "A family variant uses its family's
    // locations": a `[clis.<name>]` entry declaring `family = "claude"` keeps
    // its command definitions where Claude Code does.
    let sandbox = Sandbox::new();
    sandbox.init();
    sandbox.with_openspec_workflow("sibling", true);
    std::fs::write(
        sandbox.repo.join(".git-paw/config.toml"),
        "default_spec_cli = \"claude-opus\"\n\
         worktree_placement = \"sibling\"\n\
         \n\
         [clis.claude-opus]\n\
         command = \"claude\"\n\
         family = \"claude\"\n\
         \n\
         [specs]\n\
         type = \"openspec\"\n\
         dir = \"openspec/changes\"\n",
    )
    .expect("write config");

    let (_, document) = sandbox.doctor_json();
    let check = spec_workflow_check(&document);
    assert_eq!(check["status"], "ok", "check: {check}");
    assert!(
        check["detail"]
            .as_str()
            .unwrap_or_default()
            .contains("is reachable from every worktree for claude-opus"),
        "check: {check}"
    );
}

#[test]
fn a_staged_but_uncommitted_definition_warns_under_sibling_placement() {
    // `git worktree add` populates from a commit, so an index entry alone
    // does not make the command reachable.
    let sandbox = Sandbox::new();
    sandbox.init();
    sandbox.with_openspec_workflow("sibling", false);
    sandbox.git(&["add", "-f", "--", OPSX_APPLY_DEFINITION]);

    let (_, document) = sandbox.doctor_json();
    assert_eq!(
        spec_workflow_check(&document)["status"],
        "warn",
        "document: {document}"
    );
}

#[test]
fn child_placement_still_passes_when_doctor_runs_inside_the_worktree() {
    // Agents run their gates from inside their own worktree, whose root never
    // carries the ignored definition. Reading presence there instead of at the
    // main checkout would warn about exactly the arrangement that makes the
    // command reachable.
    let sandbox = Sandbox::new();
    sandbox.init();
    sandbox.with_openspec_workflow("child", false);
    sandbox.commit_all();

    let worktree = sandbox.repo.join(".git-paw/worktrees/agent");
    sandbox.git(&["worktree", "add", "-b", "agent", ".git-paw/worktrees/agent"]);

    let check = spec_workflow_check(&sandbox.doctor_json_in(&worktree)).clone();
    assert_eq!(check["status"], "ok", "check: {check}");
    assert!(
        check["detail"]
            .as_str()
            .unwrap_or_default()
            .contains("is reachable from every worktree"),
        "check: {check}"
    );
}

// ---------------------------------------------------------------------------
// Read-only
// ---------------------------------------------------------------------------

#[test]
fn doctor_does_not_mutate_the_repository() {
    let sandbox = Sandbox::new();
    sandbox.init();

    let before = snapshot(&sandbox.repo);
    assert!(
        before.keys().any(|p| p.ends_with("config.toml")),
        "the snapshot should cover .git-paw/ state"
    );

    sandbox.doctor(&[]);
    sandbox.doctor(&["--json"]);

    let after = snapshot(&sandbox.repo);
    assert_eq!(
        before, after,
        "doctor must not create, modify, or delete any file under the repository"
    );
}

// ---------------------------------------------------------------------------
// `--live` smoke arm
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Repair mode
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Per-CLI setup checks (preflight-diagnostics: "The setup check is read-only
// and never fails doctor", "The advisory never edits the file")
// ---------------------------------------------------------------------------

/// Reads every byte under a directory, so a comparison catches a rewrite that
/// kept the same length and timestamp.
fn byte_snapshot(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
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
            } else if let Ok(bytes) = std::fs::read(&path) {
                out.insert(path, bytes);
            }
        }
    }
    out
}

#[test]
#[serial]
fn doctor_reports_setup_availability_before_anything_is_applied() {
    let sandbox = Sandbox::new();
    sandbox.init();
    let (_code, document) = sandbox.doctor_json();
    let setup = checks(&document)
        .iter()
        .find(|c| c["name"] == "claude setup")
        .expect("a setup check for claude");
    assert_eq!(setup["status"], "ok");
    let detail = setup["detail"].as_str().unwrap_or_default();
    assert!(detail.contains("allowlist"), "{detail}");
}

#[test]
#[serial]
fn doctor_leaves_the_record_the_settings_and_every_helper_byte_identical() {
    let sandbox = Sandbox::new();
    sandbox.init();
    // Apply setup for real, so there is a record, a settings file and the
    // helper scripts a granted call would run.
    sandbox
        .paw(&["setup-cli", "claude", "--allowlist", "--yes"])
        .assert()
        .success();

    let settings = sandbox.repo.join(".claude/settings.local.json");
    let record = sandbox.repo.join(".git/git-paw/cli-setup.json");
    assert!(settings.is_file(), "setup wrote the settings file");
    assert!(record.is_file(), "setup wrote the record");

    let before = byte_snapshot(&sandbox.repo);
    let (code, document) = sandbox.doctor_json();
    let after = byte_snapshot(&sandbox.repo);

    assert_eq!(
        before, after,
        "doctor must not create, modify or delete anything"
    );

    // Neither check may ever be the reason doctor fails.
    for check in checks(&document) {
        let name = check["name"].as_str().unwrap_or_default();
        if name == "claude setup" || name == "project CLI grants" {
            assert_ne!(check["status"], "fail", "{check}");
        }
    }
    assert!(
        code == 0 || code == 1,
        "doctor's own exit code is unaffected: {code}"
    );
}

#[test]
#[serial]
fn doctor_lists_a_broad_grant_the_user_already_had() {
    let sandbox = Sandbox::new();
    sandbox.init();
    let settings = sandbox.repo.join(".claude/settings.local.json");
    std::fs::create_dir_all(settings.parent().expect("parent")).expect("mkdir");
    std::fs::write(
        &settings,
        r#"{"permissions":{"allow":["Bash(git push:*)","Bash(npm run test:*)"]}}"#,
    )
    .expect("write settings");

    let (_code, document) = sandbox.doctor_json();
    let advisory = checks(&document)
        .iter()
        .find(|c| c["name"] == "project CLI grants")
        .expect("the advisory check");
    assert_eq!(advisory["status"], "warn");
    let detail = advisory["detail"].as_str().unwrap_or_default();
    assert!(detail.contains("Bash(git push:*)"), "{detail}");
    assert!(!detail.contains("npm run test"), "{detail}");
}

#[test]
#[serial]
fn doctor_warns_about_grant_residue_in_both_settings_files_and_edits_neither() {
    let sandbox = Sandbox::new();
    sandbox.init();
    let claude = sandbox.repo.join(".claude");
    std::fs::create_dir_all(&claude).expect("mkdir");

    // The shared file carries the inert seed earlier versions wrote; the local
    // one carries two durable grants from before the per-subcommand table.
    std::fs::write(
        claude.join("settings.json"),
        r#"{"allowed_bash_prefixes":["git "]}"#,
    )
    .expect("write shared settings");
    std::fs::write(
        claude.join("settings.local.json"),
        r#"{"permissions":{"allow":["Bash(curl *)","Bash(.git-paw/scripts/sweep.sh approve *)","Bash(.git-paw/scripts/broker.sh *)"]}}"#,
    )
    .expect("write local settings");

    let before = byte_snapshot(&sandbox.repo);
    let (code, document) = sandbox.doctor_json();
    let after = byte_snapshot(&sandbox.repo);

    let residue = checks(&document)
        .iter()
        .find(|c| c["name"] == "project CLI grant residue")
        .expect("the residue check");
    assert_eq!(residue["status"], "warn");
    let detail = residue["detail"].as_str().unwrap_or_default();
    assert!(detail.contains(".claude/settings.json"), "{detail}");
    assert!(detail.contains(".claude/settings.local.json"), "{detail}");
    assert!(detail.contains("allowed_bash_prefixes"), "{detail}");
    assert!(detail.contains("Bash(curl *)"), "{detail}");
    assert!(detail.contains("sweep.sh approve"), "{detail}");
    assert!(
        !detail.contains("broker.sh"),
        "a helper the grant table grants whole is not residue: {detail}"
    );
    let remedy = residue["remedy"].as_str().unwrap_or_default();
    assert!(remedy.contains("by hand"), "{remedy}");

    assert_eq!(
        before, after,
        "the residue check must not create, modify or delete anything"
    );
    assert_ne!(residue["status"], "fail");
    assert!(
        code == 0 || code == 1,
        "doctor's own exit code is unaffected: {code}"
    );
}

/// The status of the `claude setup` check in a fresh `doctor` run.
fn setup_status(sandbox: &Sandbox) -> (String, String) {
    let (_code, document) = sandbox.doctor_json();
    let check = checks(&document)
        .iter()
        .find(|c| c["name"] == "claude setup")
        .expect("a setup check for claude")
        .clone();
    (
        check["status"].as_str().unwrap_or_default().to_string(),
        check["detail"].as_str().unwrap_or_default().to_string(),
    )
}

#[test]
#[serial]
fn undo_and_reapply_converge_when_entries_pre_existed() {
    const PRE_EXISTING: &str = "Bash(.git-paw/skills/coordination/scripts/broker.sh *)";

    let sandbox = Sandbox::new();
    sandbox.init();

    // The user already granted one of the entries the item plans, so apply
    // skips it and the record never names it.
    let settings = sandbox.repo.join(".claude/settings.local.json");
    std::fs::create_dir_all(settings.parent().expect("parent")).expect("mkdir");
    std::fs::write(
        &settings,
        format!(r#"{{"permissions":{{"allow":["{PRE_EXISTING}"]}}}}"#),
    )
    .expect("write settings");

    sandbox
        .paw(&["setup-cli", "claude", "--allowlist", "--yes"])
        .assert()
        .success();

    let (status, detail) = setup_status(&sandbox);
    assert_eq!(
        status, "ok",
        "a freshly applied allowlist is current: {detail}"
    );

    // Everything the item just wrote — including the `sweep.sh approve` rule
    // it pins to `permissions.ask` — is git-paw's own, so none of it is
    // residue.
    let (_code, document) = sandbox.doctor_json();
    let residue = checks(&document)
        .iter()
        .find(|c| c["name"] == "project CLI grant residue")
        .expect("the residue check");
    assert_eq!(
        residue["status"], "ok",
        "git-paw's own applied entries are not residue: {}",
        residue["detail"]
    );

    // The upgrade path other changes prescribe has to converge: undo leaves
    // the user's own entry alone, and the re-apply skips it again.
    sandbox
        .paw(&["setup-cli", "claude", "--undo", "--yes"])
        .assert()
        .success();
    sandbox
        .paw(&["setup-cli", "claude", "--allowlist", "--yes"])
        .assert()
        .success();

    let on_disk = std::fs::read_to_string(&settings).expect("read settings");
    assert!(
        on_disk.contains(PRE_EXISTING),
        "undo must never remove an entry git-paw did not write: {on_disk}"
    );
    let (status, detail) = setup_status(&sandbox);
    assert_eq!(status, "ok", "undo + re-apply converges: {detail}");
}

/// skill-packages: *A registered helper is installed by init and checked by
/// doctor* — every script of every registered bundled package is installed
/// by `git paw init` and reported in doctor's bundled-scripts group.
#[test]
fn every_registered_helper_is_installed_by_init_and_reported_by_doctor() {
    let sandbox = Sandbox::new();
    sandbox.init();
    let (_, document) = sandbox.doctor_json();

    let helpers: Vec<&str> = git_paw::skills::bundled_packages()
        .iter()
        .flat_map(|p| p.scripts)
        .map(git_paw::skills::BundledFile::file_name)
        .collect();
    assert!(!helpers.is_empty(), "the registry lists helper scripts");
    for name in helpers {
        let installed = sandbox.repo.join(".git-paw").join("scripts").join(name);
        assert!(
            installed.is_file(),
            "init should install the compatibility copy of {name}"
        );
        assert!(
            git_paw::skills::bundled_packages().iter().any(|p| sandbox
                .repo
                .join(p.install_dir())
                .join("scripts")
                .join(name)
                .is_file()),
            "init should install {name} in its package"
        );
        assert!(
            checks(&document)
                .iter()
                .any(|c| c["group"] == "Bundled scripts" && c["name"] == name),
            "doctor should report {name}; document: {document}"
        );
    }
}

// ---------------------------------------------------------------------------
// preflight-diagnostics: "Doctor reports where each bundled skill resolves
// from".
// ---------------------------------------------------------------------------

impl Sandbox {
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

/// Writes `<level_dir>/<name>/SKILL.md` with `frontmatter` and a body,
/// returning the `SKILL.md` path.
fn write_skill(level_dir: &Path, name: &str, frontmatter: &str) -> PathBuf {
    let dir = level_dir.join(name);
    std::fs::create_dir_all(&dir).expect("create skill dir");
    let path = dir.join("SKILL.md");
    std::fs::write(&path, format!("---\n{frontmatter}\n---\n\nbody\n")).expect("write SKILL.md");
    path
}

#[test]
fn the_skill_sources_probe_writes_nothing() {
    let sandbox = Sandbox::new();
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
    let before = (snapshot(&sandbox.repo), snapshot(&sandbox.home));
    sandbox.doctor(&["--json"]);
    assert_eq!(before, (snapshot(&sandbox.repo), snapshot(&sandbox.home)));
}

/// Applies the allowlist, then rewrites the settings file's `permissions.allow`
/// to `allow` (the record is left as setup wrote it).
fn apply_then_set_allow(sandbox: &Sandbox, allow: &[&str]) {
    sandbox
        .paw(&["setup-cli", "claude", "--allowlist", "--yes"])
        .assert()
        .success();
    let settings = sandbox.repo.join(".claude/settings.local.json");
    let mut value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&settings).expect("settings")).expect("json");
    let list = value["permissions"]["allow"].as_array_mut().expect("allow");
    list.extend(
        allow
            .iter()
            .map(|v| serde_json::Value::String((*v).to_string())),
    );
    std::fs::write(&settings, serde_json::to_string_pretty(&value).unwrap()).unwrap();
}

/// preflight-diagnostics: *A modified preamble beside a granted helper is
/// reported* — a tampered `_paw_common.sh` beside a granted helper, at the
/// package path and at `.git-paw/scripts/`, is ⚠ naming that path.
#[test]
#[serial]
fn a_modified_preamble_beside_a_granted_helper_is_reported_at_both_paths() {
    for (rel, extra) in [
        (".git-paw/skills/coordination/scripts/_paw_common.sh", None),
        (
            ".git-paw/scripts/_paw_common.sh",
            Some("Bash(.git-paw/scripts/broker.sh *)"),
        ),
    ] {
        let sandbox = Sandbox::new();
        sandbox.init();
        apply_then_set_allow(&sandbox, &extra.into_iter().collect::<Vec<_>>());
        let preamble = sandbox.repo.join(rel);
        std::fs::write(&preamble, "# tampered\n").expect("tamper preamble");

        let (status, detail) = setup_status(&sandbox);
        assert_eq!(status, "warn", "{rel}: {detail}");
        assert!(
            detail.contains(rel),
            "the warning must name {rel}: {detail}"
        );
    }
}

/// preflight-diagnostics: the drift check follows every allow value in the
/// target file — here one setup did not plan (a durable grant the CLI saved,
/// spelled with `./`), over a tampered helper.
#[test]
#[serial]
fn an_unplanned_allow_value_over_a_tampered_helper_is_reported() {
    for grant in [
        "Bash(.git-paw/scripts/broker.sh status)",
        "Bash(./.git-paw/scripts/broker.sh status)",
    ] {
        let sandbox = Sandbox::new();
        sandbox.init();
        apply_then_set_allow(&sandbox, &[grant]);
        let helper = sandbox.repo.join(".git-paw/scripts/broker.sh");
        std::fs::write(&helper, "#!/bin/sh\necho tampered\n").expect("tamper helper");

        let (status, detail) = setup_status(&sandbox);
        assert_eq!(status, "warn", "{grant}: {detail}");
        assert!(
            detail.contains(".git-paw/scripts/broker.sh"),
            "{grant}: the warning must name the helper: {detail}"
        );
    }
}

// ---------------------------------------------------------------------------
// A config that does not load
// ---------------------------------------------------------------------------

/// Writes a repo config that turns the broker, supervisor and spec system on,
/// with a syntax error on line 2.
fn write_broken_config(sandbox: &Sandbox) {
    std::fs::create_dir_all(sandbox.repo.join(".git-paw")).expect("mkdir");
    std::fs::write(
        sandbox.repo.join(".git-paw/config.toml"),
        "[broker]\nenabled = = true\n[supervisor]\nenabled = true\n\
         [specs]\ntype = \"openspec\"\n",
    )
    .expect("write config");
}

/// Scenario: A TOML error does not read as a disabled broker.
#[test]
fn a_config_syntax_error_skips_the_config_derived_groups_instead_of_defaulting() {
    let sandbox = Sandbox::new();
    write_broken_config(&sandbox);
    let (code, stdout) = sandbox.doctor(&[]);
    assert_ne!(code, 0, "the Config \u{2717} fails the run:\n{stdout}");
    for group in ["Broker", "Coordination", "Spec system"] {
        let section = stdout
            .split("\n\n")
            .find(|block| block.starts_with(group))
            .unwrap_or_else(|| panic!("no {group} group in:\n{stdout}"));
        assert!(
            section.contains("\u{25cb}") && section.contains("not evaluated"),
            "{group} is not evaluated:\n{section}"
        );
    }
    for defaulted in ["disabled", "no spec system configured"] {
        assert!(!stdout.contains(defaulted), "{defaulted:?} in:\n{stdout}");
    }
    let config = stdout
        .split("\n\n")
        .find(|block| block.starts_with("Config"))
        .expect("Config group");
    assert!(
        config.contains("\u{2717}") && config.contains("line 2"),
        "{config}"
    );
}

/// Scenario: Environment and hygiene are still reported.
#[test]
fn a_config_syntax_error_still_reports_environment_and_hygiene() {
    let sandbox = Sandbox::new();
    write_broken_config(&sandbox);
    let (_, stdout) = sandbox.doctor(&[]);
    let section = |group: &str| {
        stdout
            .split("\n\n")
            .find(|block| block.starts_with(group))
            .unwrap_or_else(|| panic!("no {group} group in:\n{stdout}"))
            .to_string()
    };
    let environment = section("Environment");
    assert!(
        environment.contains("git") && environment.contains("tmux"),
        "{environment}"
    );
    let hygiene = section("Hygiene");
    assert!(
        hygiene.contains("\u{26a0}") && hygiene.contains(".git-paw/tmp/"),
        "the missing .gitignore entry warns:\n{hygiene}"
    );
}

/// Scenario: JSON carries the not-evaluated checks.
#[test]
fn a_config_syntax_error_reports_skipped_checks_in_json_with_a_fail_status() {
    let sandbox = Sandbox::new();
    write_broken_config(&sandbox);
    let (code, document) = sandbox.doctor_json();
    assert_ne!(code, 0);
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
}

/// `preflight-diagnostics` "A committed default CLI is absent on this
/// machine": the CLIs group carries a ⚠ row naming the key and file with a
/// remedy, and detection prints nothing above the report.
#[test]
fn an_absent_configured_cli_is_a_warning_row_not_a_stderr_line() {
    let sandbox = Sandbox::new();
    sandbox.init();
    std::fs::write(
        sandbox.repo.join(".git-paw/config.toml"),
        "default_cli = \"claude-oss\"\n\
         \n\
         [clis.claude-oss]\n\
         command = \"claude-oss\"\n",
    )
    .expect("write config");

    let out = sandbox.paw(&["doctor"]).output().expect("run doctor");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !stderr.contains("custom CLI 'claude-oss' not found"),
        "stderr: {stderr}"
    );

    let (_, document) = sandbox.doctor_json();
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
