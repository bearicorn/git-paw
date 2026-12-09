//! `git paw init` end to end for `orchestrator-skill-export`: a fresh init
//! installs the standardized orchestrator and `cli-setup` skills under
//! `.git-paw/skills/` and the root `AGENTS.md` pointer, and re-runs report
//! `Updated` lines and a closing line that agree with what was written
//! (PP-30).
//!
//! What the rendered skills contain, the installed package set, the
//! `.gitignore` entries and the pointer section's placement are unit tests in
//! `src/init.rs` and `src/agents.rs`.

use std::fs;
use std::path::Path;
use std::process::Command as StdCommand;
use std::time::Duration;

use assert_cmd::Command;
use git_paw::skills::validate_skill_dir;
use serial_test::serial;
use tempfile::TempDir;

const ORCHESTRATOR_MD: &str = ".git-paw/skills/orchestrator/SKILL.md";

const CLI_SETUP_MD: &str = ".git-paw/skills/cli-setup/SKILL.md";
const POINTER_START: &str = "<!-- git-paw-orchestrator:start -->";

fn init_git_repo(dir: &Path) {
    for args in [
        &["init", "-b", "main"][..],
        &["config", "user.email", "test@test.com"],
        &["config", "user.name", "Test"],
    ] {
        let st = StdCommand::new("git")
            .current_dir(dir)
            .args(args)
            .status()
            .expect("git");
        assert!(st.success(), "git {args:?}");
    }
}

/// A fresh git repository.
fn repo() -> TempDir {
    let tmp = TempDir::new().expect("tempdir");
    init_git_repo(tmp.path());
    tmp
}

/// Runs `git paw <args>` in `root` with an isolated `HOME`; returns stdout.
fn paw(root: &Path, home: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::cargo_bin("git-paw")
        .expect("binary")
        .current_dir(root)
        .env("HOME", home)
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .args(args)
        .timeout(Duration::from_secs(120))
        .output()
        .expect("run git paw");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).to_string(),
    )
}

fn init(root: &Path) -> String {
    let home = TempDir::new().expect("home");
    let (ok, stdout) = paw(root, home.path(), &["init"]);
    assert!(ok, "git paw init failed:\n{stdout}");
    stdout
}

fn read(root: &Path, rel: &str) -> String {
    fs::read_to_string(root.join(rel)).unwrap_or_else(|e| panic!("read {rel}: {e}"))
}

fn closing_line(stdout: &str) -> &str {
    stdout.lines().last().unwrap_or("")
}

// core-init / Scenarios: Init installs the skill in a fresh repo; Init
// installs the cli-setup skill beside the orchestrator skill; Init creates
// AGENTS.md when absent; A re-run with current content reports nothing to do;
// Init overwrites a stale skill file; Init overwrites a stale cli-setup skill
// file; A stale helper is updated and the closing line agrees.
// skill-standardized / Scenario: Exported skill passes standardized validation
#[test]
#[serial]
fn init_installs_the_orchestrator_skill_in_a_fresh_repo() {
    let tmp = repo();
    let stdout = init(tmp.path());

    for created in [
        "Created .git-paw/",
        "Created .git-paw/logs/",
        &format!("Created {ORCHESTRATOR_MD}"),
        &format!("Created {CLI_SETUP_MD}"),
        "Created AGENTS.md",
    ] {
        assert!(stdout.contains(created), "missing {created:?}:\n{stdout}");
    }
    assert_eq!(closing_line(&stdout), "Initialized git-paw.");
    assert!(tmp.path().join(".git-paw/config.toml").is_file());
    assert!(tmp.path().join(".git-paw/logs").is_dir());
    assert!(read(tmp.path(), "AGENTS.md").contains(POINTER_START));
    // approval-command-safety: init seeds no agent CLI settings and writes no
    // setup record.
    assert!(
        !tmp.path().join(".claude").exists(),
        "no CLI settings directory"
    );
    assert!(
        !tmp.path().join(".git/git-paw/cli-setup.json").exists(),
        "no setup record"
    );

    let md = read(tmp.path(), ORCHESTRATOR_MD);
    assert_eq!(md.lines().next(), Some("---"));
    let frontmatter_end = md[3..].find("\n---").expect("closed frontmatter") + 3;
    assert!(md[..frontmatter_end].contains("name: orchestrator"));
    let meta = validate_skill_dir(&tmp.path().join(".git-paw/skills/orchestrator"))
        .expect("exported orchestrator skill validates");
    assert_eq!(meta.name, "orchestrator");

    // A re-run with everything current changes nothing and says so.
    let stdout = init(tmp.path());
    assert!(!stdout.contains("Updated"), "{stdout}");
    assert_eq!(closing_line(&stdout), "Already initialized. Nothing to do.");

    // Stale exports and a stale helper are rewritten and reported, and the
    // closing line agrees; a current helper is not reported.
    let fresh_orchestrator = read(tmp.path(), ORCHESTRATOR_MD);
    let fresh_cli_setup = read(tmp.path(), CLI_SETUP_MD);
    fs::write(tmp.path().join(ORCHESTRATOR_MD), "stale local content\n").unwrap();
    fs::write(tmp.path().join(CLI_SETUP_MD), "stale local content\n").unwrap();
    fs::write(tmp.path().join(".git-paw/scripts/sweep.sh"), "# stale\n").unwrap();
    let stdout = init(tmp.path());
    for updated in [
        &format!("Updated {ORCHESTRATOR_MD}"),
        &format!("Updated {CLI_SETUP_MD}"),
        "Updated .git-paw/scripts/sweep.sh",
    ] {
        assert!(stdout.contains(updated), "missing {updated:?}:\n{stdout}");
    }
    assert!(
        !stdout.contains("Updated .git-paw/scripts/broker.sh"),
        "{stdout}"
    );
    assert_eq!(read(tmp.path(), ORCHESTRATOR_MD), fresh_orchestrator);
    assert_eq!(read(tmp.path(), CLI_SETUP_MD), fresh_cli_setup);
    assert_eq!(closing_line(&stdout), "Initialized git-paw.");
}
