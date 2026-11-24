//! `approval-level-truth` scenarios observed through the binary: the
//! `approval:` line of `git paw start --dry-run`, the doctor `approval
//! levels` check, the version-1 `auto` warning, and the `auto` level's
//! launch safety. No tmux needed.

use std::fs;
use std::path::Path;

use assert_cmd::Command;

mod helpers;
use helpers::*;

fn cmd() -> Command {
    Command::cargo_bin("git-paw").expect("binary exists")
}

fn write_config(repo: &Path, body: &str) {
    let paw = repo.join(".git-paw");
    fs::create_dir_all(&paw).expect("create .git-paw");
    fs::write(paw.join("config.toml"), body).expect("write config");
}

/// Runs `git paw <args>` in `repo` with an isolated, empty `HOME`, so no
/// global config is loaded.
fn run(repo: &Path, args: &[&str]) -> std::process::Output {
    let home = tempfile::TempDir::new().expect("home tempdir");
    cmd()
        .current_dir(repo)
        .env("HOME", home.path())
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .args(args)
        .output()
        .expect("run git-paw")
}

/// The plan's stdout for a dry run of one worker on `feat/a`.
fn plan(repo: &Path, extra: &[&str]) -> String {
    let mut args = vec!["start", "--bare", "--dry-run", "--branches", "feat/a"];
    args.extend_from_slice(extra);
    let out = run(repo, &args);
    assert!(
        out.status.success(),
        "stderr:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// The `approval:` line directly below `feat/a`'s `runs:` line.
fn approval_line(stdout: &str) -> &str {
    let lines: Vec<&str> = stdout.lines().collect();
    let runs = lines
        .iter()
        .position(|l| l.trim_start().starts_with("runs:"))
        .unwrap_or_else(|| panic!("no runs: line in:\n{stdout}"));
    let next = lines.get(runs + 1).copied().unwrap_or_default().trim();
    assert!(
        next.starts_with("approval:"),
        "the approval line follows runs:\n{stdout}"
    );
    next
}

/// A `claude` worker that launches `echo`, so no real CLI is needed.
const CLAUDE: &str = "default_cli = \"claude\"\n[clis.claude]\ncommand = \"echo\"\n";

// --- tmux-orchestration: the dry-run plan names each worker's approval ---

#[test]
fn the_default_level_is_auto_in_every_version() {
    for (case, config) in [
        ("version 2", format!("version = 2\n{CLAUDE}")),
        ("version 1", format!("[broker]\nenabled = true\n{CLAUDE}")),
    ] {
        let tr = setup_test_repo();
        write_config(tr.path(), &config);
        let stdout = plan(tr.path(), &["--cli", "claude"]);
        assert_eq!(
            approval_line(&stdout),
            "approval: auto \u{2192} --permission-mode auto",
            "{case}"
        );
    }
}

#[test]
fn a_version1_explicit_auto_shows_accept_edits() {
    let tr = setup_test_repo();
    write_config(
        tr.path(),
        &format!("{CLAUDE}[supervisor]\nagent_approval = \"auto\"\n"),
    );
    let stdout = plan(tr.path(), &["--cli", "claude"]);
    assert_eq!(
        approval_line(&stdout),
        "approval: accept-edits \u{2192} --permission-mode acceptEdits"
    );
}

#[test]
fn an_override_is_attributed() {
    let tr = setup_test_repo();
    write_config(
        tr.path(),
        "version = 2\ndefault_cli = \"claude\"\n[workers]\napproval = \"accept-edits\"\n\
         [clis.claude]\ncommand = \"echo\"\n\
         approval_args = { \"accept-edits\" = \"--permission-mode auto\" }\n",
    );
    let stdout = plan(tr.path(), &["--cli", "claude"]);
    assert_eq!(
        approval_line(&stdout),
        "approval: accept-edits \u{2192} --permission-mode auto ([clis.claude].approval_args)"
    );
}

#[test]
fn a_level_with_no_flags_says_so() {
    let tr = setup_test_repo();
    write_config(
        tr.path(),
        "version = 2\ndefault_cli = \"qwen\"\n[workers]\napproval = \"auto\"\n\
         [clis.qwen]\ncommand = \"echo\"\n",
    );
    let stdout = plan(tr.path(), &["--cli", "qwen"]);
    assert_eq!(
        approval_line(&stdout),
        "approval: auto \u{2192} no flags (the CLI's default permission mode)"
    );
}

#[test]
fn profiles_show_their_own_level() {
    let tr = setup_test_repo();
    write_config(
        tr.path(),
        &format!(
            "version = 2\n{CLAUDE}[workers]\napproval = \"accept-edits\"\n\
             [profiles.deep]\nkind = \"worker\"\ndescription = \"Deep\"\ncli = \"claude\"\n\
             approval = \"auto\"\n"
        ),
    );
    let with_profile = plan(tr.path(), &["--profile", "deep"]);
    assert_eq!(
        approval_line(&with_profile),
        "approval: auto \u{2192} --permission-mode auto"
    );
    let plain = plan(tr.path(), &["--cli", "claude"]);
    assert_eq!(
        approval_line(&plain),
        "approval: accept-edits \u{2192} --permission-mode acceptEdits"
    );
}

// --- preflight-diagnostics: doctor reports what each approval level launches ---

/// The `approval levels` row of `git paw doctor --json`, and the exit code.
fn doctor_row(repo: &Path) -> (serde_json::Value, Option<i32>) {
    let out = run(repo, &["doctor", "--json"]);
    let report = String::from_utf8_lossy(&out.stdout);
    let json: serde_json::Value = serde_json::from_str(&report).expect("doctor json");
    let row = json["checks"]
        .as_array()
        .expect("checks array")
        .iter()
        .find(|c| c["name"] == "approval levels")
        .cloned()
        .unwrap_or_else(|| panic!("no approval levels row in:\n{report}"));
    (row, out.status.code())
}

fn detail(row: &serde_json::Value) -> String {
    row["detail"].as_str().unwrap_or_default().to_string()
}

/// The detail line for `level` (padded to the level column).
fn level_line(detail: &str, level: &str) -> String {
    detail
        .lines()
        .map(str::trim)
        .find(|l| l.split_whitespace().next() == Some(level))
        .unwrap_or_else(|| panic!("no {level} line in:\n{detail}"))
        .to_string()
}

#[test]
fn doctor_lists_every_level_with_its_flags() {
    let tr = setup_test_repo();
    write_config(tr.path(), CLAUDE);
    let (row, _) = doctor_row(tr.path());
    assert_eq!(row["status"], "ok", "{row}");
    let detail = detail(&row);
    assert!(detail.contains("claude (claude family)"), "{detail}");
    assert!(
        level_line(&detail, "manual").ends_with("no flags"),
        "{detail}"
    );
    assert!(
        level_line(&detail, "accept-edits").ends_with("--permission-mode acceptEdits"),
        "{detail}"
    );
    // With no coordination tables the headless hand-off still runs on
    // default_cli at the inherited level, so the orchestrator is marked too.
    assert!(
        level_line(&detail, "auto")
            .contains("--permission-mode auto \u{2190} in effect: workers, orchestrator"),
        "{detail}"
    );
    assert!(
        level_line(&detail, "full-auto").ends_with("--dangerously-skip-permissions"),
        "{detail}"
    );
}

#[test]
fn doctor_shows_an_accept_edits_worker_with_the_auto_hint() {
    let tr = setup_test_repo();
    write_config(
        tr.path(),
        &format!("{CLAUDE}[supervisor]\nagent_approval = \"auto\"\n"),
    );
    let (row, _) = doctor_row(tr.path());
    assert_eq!(row["status"], "ok", "{row}");
    let detail = detail(&row);
    assert!(
        level_line(&detail, "accept-edits").contains("in effect: workers"),
        "{detail}"
    );
    assert!(
        detail.contains("`auto` launches the CLI's own auto mode"),
        "{detail}"
    );
}

#[test]
fn doctor_marks_an_override() {
    let tr = setup_test_repo();
    write_config(
        tr.path(),
        "version = 2\ndefault_cli = \"claude\"\n[clis.claude]\ncommand = \"echo\"\n\
         approval_args = { \"auto\" = \"--permission-mode auto --model opus\" }\n",
    );
    let (row, _) = doctor_row(tr.path());
    let detail = detail(&row);
    assert!(
        level_line(&detail, "auto")
            .contains("--permission-mode auto --model opus [clis.claude].approval_args"),
        "{detail}"
    );
}

#[test]
fn doctor_warns_for_a_level_in_effect_with_no_flags() {
    let tr = setup_test_repo();
    write_config(
        tr.path(),
        "version = 2\ndefault_cli = \"qwen\"\n[workers]\napproval = \"auto\"\n\
         [clis.qwen]\ncommand = \"echo\"\n",
    );
    let (row, _) = doctor_row(tr.path());
    assert_eq!(row["status"], "warn", "{row}");
    assert!(detail(&row).contains("qwen at auto"), "{row}");
    assert!(
        row["remedy"]
            .as_str()
            .unwrap_or_default()
            .contains("[clis.qwen].approval_args"),
        "{row}"
    );
}

#[test]
fn doctor_marks_profiles_and_the_orchestrator() {
    let tr = setup_test_repo();
    write_config(
        tr.path(),
        &format!(
            "version = 2\n{CLAUDE}[workers]\napproval = \"accept-edits\"\n\
             [orchestrator]\ncli = \"claude\"\napproval = \"full-auto\"\n\
             [profiles.deep]\nkind = \"worker\"\ndescription = \"Deep\"\ncli = \"claude\"\n\
             approval = \"auto\"\n"
        ),
    );
    let (row, _) = doctor_row(tr.path());
    let detail = detail(&row);
    assert!(
        level_line(&detail, "accept-edits").contains("in effect: workers"),
        "{detail}"
    );
    assert!(
        level_line(&detail, "auto").contains("in effect: profile deep"),
        "{detail}"
    );
    assert!(
        level_line(&detail, "full-auto").contains("in effect: orchestrator"),
        "{detail}"
    );
}

// --- core-configuration: a version-1 `auto` warns once per file ---

/// `git paw status` reads no config when there is no session, so the load
/// is observed through a bare dry run, which loads it the same way.
#[test]
fn a_version1_auto_warns_once_on_stderr_only() {
    let v1 = setup_test_repo();
    write_config(
        v1.path(),
        "default_cli = \"claude\"\n[supervisor]\nagent_approval = \"auto\"\n\
         [clis.claude]\ncommand = \"echo\"\n\
         [profiles.routine]\nkind = \"worker\"\ndescription = \"d\"\ncli = \"claude\"\n\
         approval = \"auto\"\n",
    );
    let v2 = setup_test_repo();
    write_config(
        v2.path(),
        "version = 2\ndefault_cli = \"claude\"\ndefault_mode = \"bare\"\n[orchestrator]\n\
         [workers]\napproval = \"accept-edits\"\n\
         [clis.claude]\ncommand = \"echo\"\n\
         [profiles.routine]\nkind = \"worker\"\ndescription = \"d\"\ncli = \"claude\"\n\
         approval = \"accept-edits\"\n",
    );
    let args = [
        "start",
        "--bare",
        "--dry-run",
        "--cli",
        "claude",
        "--branches",
        "feat/a",
    ];
    let old = run(v1.path(), &args);
    let new = run(v2.path(), &args);
    let stderr = String::from_utf8_lossy(&old.stderr);
    let lines: Vec<&str> = stderr
        .lines()
        .filter(|l| l.contains("version-1 approval value"))
        .collect();
    assert_eq!(lines.len(), 1, "{stderr}");
    for needle in [
        "config.toml",
        "supervisor.agent_approval",
        "profiles.routine.approval",
        "accept-edits",
        "0.21.0",
    ] {
        assert!(
            lines[0].contains(needle),
            "{needle:?} missing: {}",
            lines[0]
        );
    }
    // The plans differ only in the session and worktree paths, which name
    // each repository.
    let plan = |out: &std::process::Output, repo: &Path| {
        String::from_utf8_lossy(&out.stdout).replace(&repo.display().to_string(), "<repo>")
    };
    let strip = |s: String| -> Vec<String> {
        s.lines()
            .filter(|l| !l.contains("Session:") && !l.contains("feat/a \u{2192}"))
            .map(str::to_string)
            .collect()
    };
    assert_eq!(strip(plan(&old, v1.path())), strip(plan(&new, v2.path())));
    assert_eq!(old.status.code(), new.status.code());
    assert!(old.status.success(), "{stderr}");
}

#[test]
fn unset_approvals_do_not_warn_about_auto() {
    let tr = setup_test_repo();
    write_config(
        tr.path(),
        &format!("{CLAUDE}[supervisor]\nenabled = true\n"),
    );
    let out = run(
        tr.path(),
        &[
            "start",
            "--bare",
            "--dry-run",
            "--cli",
            "claude",
            "--branches",
            "feat/a",
        ],
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains("\"auto\""), "{stderr}");
}

#[test]
fn config_check_reports_the_version1_auto() {
    let tr = setup_test_repo();
    write_config(
        tr.path(),
        "[clis.claude]\ncommand = \"echo\"\napproval_args = { auto = \"--x\" }\n",
    );
    let out = run(tr.path(), &["config", "check"]);
    let all = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let line = all
        .lines()
        .find(|l| l.contains("clis.claude.approval_args.auto"))
        .unwrap_or_else(|| panic!("no finding in:\n{all}"));
    assert!(
        line.contains("accept-edits") || all.contains("accept-edits"),
        "{all}"
    );
    assert!(all.contains("0.21.0"), "{all}");
}

// --- approval-command-safety: the auto level hands judgement to the CLI ---

#[test]
fn an_auto_worker_carries_only_the_cli_mode_flag_and_writes_no_settings() {
    let tr = setup_test_repo();
    write_config(
        tr.path(),
        &format!("version = 2\n{CLAUDE}[workers]\napproval = \"auto\"\n"),
    );
    let stdout = plan(tr.path(), &["--cli", "claude"]);
    let runs = stdout
        .lines()
        .find(|l| l.trim_start().starts_with("runs:"))
        .expect("runs line");
    assert!(runs.contains("--permission-mode auto"), "{runs}");
    for denied in ["--allowedTools", "--allowed-tools", "--settings "] {
        assert!(!runs.contains(denied), "{denied} in {runs}");
    }
    assert!(!tr.path().join(".claude").exists(), "no .claude/ written");
}
