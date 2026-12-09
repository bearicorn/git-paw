//! What a command prints when it loads a version-1 config (`list-clis`
//! stands in for any config-loading command: `status` returns before loading
//! when there is no session), and what
//! `add-cli` writes when it rewrites one.
//!
//! Covers `core-configuration` *Version-1 coordination keys warn once per key
//! family* and *git-paw writes and stamps only the version-2 layout*,
//! `core-deprecation` "The warning leaves stdout and the exit code alone", and
//! the `supervisor-config` scenarios about the deprecated auto-approval tables.

use std::fs;
use std::path::{Path, PathBuf};

use assert_cmd::Command;

mod helpers;
use helpers::*;

/// Runs `git paw <args>` in `repo` with an isolated home, so the operator's
/// own global config is never read or written.
fn git_paw(repo: &Path, home: &Path, args: &[&str]) -> std::process::Output {
    Command::cargo_bin("git-paw")
        .expect("binary exists")
        .current_dir(repo)
        .args(args)
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env_remove("XDG_DATA_HOME")
        .output()
        .expect("git paw runs")
}

fn write_repo_config(repo: &Path, text: &str) -> PathBuf {
    let path = repo.join(".git-paw").join("config.toml");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, text).unwrap();
    path
}

/// The global config file `git-paw` reads for `home`.
fn global_config(home: &Path) -> PathBuf {
    let base = if cfg!(target_os = "macos") {
        home.join("Library/Application Support")
    } else {
        home.join(".config")
    };
    base.join("git-paw").join("config.toml")
}

fn warning_lines(stderr: &[u8]) -> Vec<String> {
    String::from_utf8_lossy(stderr)
        .lines()
        .filter(|l| l.starts_with("warning:") && l.contains("deprecated"))
        .map(str::to_string)
        .collect()
}

#[test]
fn two_families_print_two_warnings_once_each() {
    let repo = setup_test_repo();
    let home = tempfile::tempdir().unwrap();
    write_repo_config(
        repo.path(),
        "[supervisor]\ncli = \"claude\"\napproval = \"full-auto\"\ntest_command = \"just check\"\n",
    );

    let out = git_paw(repo.path(), home.path(), &["list-clis"]);
    let lines = warning_lines(&out.stderr);

    let orchestrator: Vec<_> = lines
        .iter()
        .filter(|l| l.contains("[supervisor] cli"))
        .collect();
    assert_eq!(orchestrator.len(), 1, "{lines:#?}");
    assert!(orchestrator[0].contains("[supervisor] approval"));
    assert!(orchestrator[0].contains("[orchestrator] cli"));

    let gates: Vec<_> = lines
        .iter()
        .filter(|l| l.contains("[supervisor] test_command"))
        .collect();
    assert_eq!(gates.len(), 1, "{lines:#?}");
    assert!(gates[0].contains("[orchestrator.gates] test_command"));
    assert_eq!(lines.len(), 2, "{lines:#?}");
}

#[test]
fn the_warning_leaves_stdout_and_the_exit_code_alone() {
    let old = setup_test_repo();
    let new = setup_test_repo();
    let home = tempfile::tempdir().unwrap();
    write_repo_config(old.path(), "[supervisor]\ntest_command = \"just check\"\n");
    write_repo_config(
        new.path(),
        "default_mode = \"bare\"\n[orchestrator.gates]\ntest_command = \"just check\"\n",
    );

    // `list-clis` loads the repository config and prints nothing from it.
    let old_out = git_paw(old.path(), home.path(), &["list-clis"]);
    let new_out = git_paw(new.path(), home.path(), &["list-clis"]);

    let normalize = |out: &std::process::Output, repo: &Path| {
        String::from_utf8_lossy(&out.stdout).replace(&repo.display().to_string(), "<repo>")
    };
    assert_eq!(
        normalize(&old_out, old.path()),
        normalize(&new_out, new.path())
    );
    assert_eq!(old_out.status.code(), new_out.status.code());
    assert_eq!(warning_lines(&old_out.stderr).len(), 1);
    assert!(warning_lines(&new_out.stderr).is_empty());
}

#[test]
fn an_old_configuration_with_both_tables_loads_with_one_warning() {
    let repo = setup_test_repo();
    let home = tempfile::tempdir().unwrap();
    let file = write_repo_config(
        repo.path(),
        "[supervisor.auto_approve]\nenabled = true\nsafe_commands = [\"ls\"]\n\
         [supervisor.common_dev_allowlist]\nstacks = [\"rust\"]\nextra = [\"just lint\"]\n",
    );

    let out = git_paw(repo.path(), home.path(), &["list-clis"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let lines = warning_lines(&out.stderr);
    assert_eq!(lines.len(), 1, "{lines:#?}");
    let line = &lines[0];
    assert!(line.contains(&file.display().to_string()), "{line}");
    assert!(line.contains("[supervisor.auto_approve]"), "{line}");
    assert!(line.contains("[supervisor.common_dev_allowlist]"), "{line}");
    assert!(
        line.ends_with("it has no effect and can be removed"),
        "{line}"
    );
}

#[test]
fn a_repository_file_is_never_rewritten_to_drop_the_tables() {
    let repo = setup_test_repo();
    let home = tempfile::tempdir().unwrap();
    let raw = "[supervisor.auto_approve]\nenabled = true\n";
    let file = write_repo_config(repo.path(), raw);

    git_paw(repo.path(), home.path(), &["status"]);
    git_paw(repo.path(), home.path(), &["init"]);

    let after = fs::read_to_string(&file).unwrap();
    assert!(
        after.contains(raw),
        "the table must be byte-identical:\n{after}"
    );
}

fn add_cli(home: &Path, repo: &Path) -> std::process::Output {
    git_paw(
        repo,
        home,
        &["add-cli", "my-agent", "/usr/local/bin/my-agent"],
    )
}

#[test]
fn add_cli_rewrites_a_global_supervisor_table_in_the_version2_layout() {
    let repo = setup_test_repo();
    let home = tempfile::tempdir().unwrap();
    let global = global_config(home.path());
    fs::create_dir_all(global.parent().unwrap()).unwrap();
    fs::write(
        &global,
        "[clis.other]\ncommand = \"/bin/echo\"\n[supervisor]\nagent_approval = \"manual\"\n",
    )
    .unwrap();

    let out = add_cli(home.path(), repo.path());
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let saved = fs::read_to_string(&global).unwrap();
    assert!(saved.contains("version = 2"), "{saved}");
    assert!(!saved.contains("[supervisor"), "{saved}");
    let parsed: git_paw::config::PawConfig = saved.parse().unwrap();
    assert_eq!(
        parsed.supervisor.unwrap().agent_approval,
        Some(git_paw::config::ApprovalLevel::Manual)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let notices: Vec<_> = stdout.lines().filter(|l| l.contains("version-2")).collect();
    assert_eq!(notices.len(), 1, "{stdout}");
}

#[test]
fn add_cli_drops_the_deprecated_auto_approval_tables_and_names_them() {
    let repo = setup_test_repo();
    let home = tempfile::tempdir().unwrap();
    let global = global_config(home.path());
    fs::create_dir_all(global.parent().unwrap()).unwrap();
    fs::write(
        &global,
        "[clis.other]\ncommand = \"/bin/echo\"\n\
         [supervisor.auto_approve]\nenabled = true\n\
         [supervisor.common_dev_allowlist]\nstacks = [\"rust\"]\n",
    )
    .unwrap();

    let out = add_cli(home.path(), repo.path());
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let saved = fs::read_to_string(&global).unwrap();
    assert!(!saved.contains("auto_approve"), "{saved}");
    assert!(!saved.contains("common_dev_allowlist"), "{saved}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let notice = stdout
        .lines()
        .find(|l| l.contains("version-2"))
        .unwrap_or_else(|| panic!("no rewrite notice in:\n{stdout}"));
    assert!(notice.contains("[supervisor.auto_approve]"), "{notice}");
    assert!(
        notice.contains("[supervisor.common_dev_allowlist]"),
        "{notice}"
    );
}

#[test]
fn init_leaves_a_version1_file_unstamped_with_a_hint() {
    let repo = setup_test_repo();
    let home = tempfile::tempdir().unwrap();
    let table = "[supervisor]\nenabled = true\n";
    let file = write_repo_config(repo.path(), table);

    let out = git_paw(repo.path(), home.path(), &["init"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let after = fs::read_to_string(&file).unwrap();
    assert!(!after.lines().any(|l| l.starts_with("version")), "{after}");
    assert!(after.ends_with(table), "{after}");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let hints: Vec<_> = stdout
        .lines()
        .filter(|l| l.contains("git paw config migrate"))
        .collect();
    assert_eq!(hints.len(), 1, "{stdout}");
}

#[test]
fn init_stamps_a_layout_neutral_file() {
    let repo = setup_test_repo();
    let home = tempfile::tempdir().unwrap();
    let file = write_repo_config(repo.path(), "[broker]\nenabled = true\n");

    let out = git_paw(repo.path(), home.path(), &["init"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );

    let after = fs::read_to_string(&file).unwrap();
    assert!(after.lines().any(|l| l == "version = 2"), "{after}");
}

/// Spec scenario "A deprecated table warns once per command": with no mode
/// flag, `start` loads the configuration to pick the launch mode (stdin is
/// not a terminal, so the mode prompt answers bare) and again for the
/// launch, and shows the warning from one load only.
#[test]
fn start_prints_the_deprecated_table_warning_exactly_once() {
    let repo = setup_test_repo();
    let home = tempfile::tempdir().unwrap();
    write_repo_config(
        repo.path(),
        "default_cli = \"echo\"\n\n[clis.echo]\ncommand = \"echo\"\n\n\
         [supervisor.auto_approve]\nenabled = true\n",
    );
    git_ok(repo.path(), &["branch", "feat/a"]);

    let out = git_paw(
        repo.path(),
        home.path(),
        &[
            "start",
            "--dry-run",
            "--cli",
            "echo",
            "--branches",
            "feat/a",
        ],
    );

    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let lines = warning_lines(&out.stderr);
    assert_eq!(lines.len(), 1, "{lines:#?}");
    assert!(
        lines[0].contains("[supervisor.auto_approve]"),
        "{}",
        lines[0]
    );
}

fn git_ok(repo: &Path, args: &[&str]) {
    let status = std::process::Command::new("git")
        .current_dir(repo)
        .args(args)
        .status()
        .expect("run git");
    assert!(status.success(), "git {args:?}");
}

/// Set in the child process [`an_in_process_command_captures_the_warning`]
/// spawns, so the child runs the command and the parent reads its stderr.
const IN_PROCESS_CHILD: &str = "GIT_PAW_TEST_IN_PROCESS_CHILD";

/// Spec scenario "An in-process caller captures the warning": a command run
/// in-process with a capturing sink holds the warning, and the process
/// writes nothing about it to stderr. The test re-runs itself in a child
/// process so that process's stderr can be read.
#[test]
fn an_in_process_command_captures_the_warning() {
    if let Ok(repo) = std::env::var(IN_PROCESS_CHILD) {
        let ctx = git_paw::commands::CommandContext::new(PathBuf::from(repo));
        let mut out = git_paw::commands::CaptureOutput::default();
        git_paw::commands::clis::list_clis(
            &ctx,
            git_paw::commands::clis::ListClisOptions { json: true },
            &mut out,
        )
        .expect("list-clis runs");
        let captured = out
            .warnings
            .iter()
            .filter(|w| w.contains("[supervisor.auto_approve]"))
            .count();
        assert_eq!(captured, 1, "{:#?}", out.warnings);
        return;
    }

    let repo = setup_test_repo();
    write_repo_config(repo.path(), "[supervisor.auto_approve]\nenabled = true\n");
    let home = tempfile::tempdir().unwrap();
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "an_in_process_command_captures_the_warning",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(IN_PROCESS_CHILD, repo.path())
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path().join(".config"))
        .output()
        .expect("child test runs");

    let stdout = String::from_utf8_lossy(&child.stdout);
    let stderr = String::from_utf8_lossy(&child.stderr);
    assert!(child.status.success(), "{stdout}\n{stderr}");
    assert!(
        stdout.contains("1 passed"),
        "the child ran the check: {stdout}"
    );
    assert!(
        !stderr.contains("auto_approve"),
        "nothing about the warning reached stderr: {stderr}"
    );
}
