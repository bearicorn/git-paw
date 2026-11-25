//! Tests for the `accept-edits` level and the version-1 `auto` migration
//! (`approval-level-truth`).

use std::path::Path;

use tempfile::TempDir;

use super::*;
use crate::agent_cli::{CliProfile, LaunchSession};

fn parse(text: &str) -> PawConfig {
    text.parse().expect("config parses")
}

/// The error loading `text` from a file reports, load-time checks included.
fn load_error(text: &str) -> String {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    std::fs::write(&path, text).unwrap();
    load_config_file(&path).unwrap_err().to_string()
}

/// The worker approval a launch resolves: `[workers] approval`, else the
/// default.
fn worker_level(config: &PawConfig) -> ApprovalLevel {
    config
        .supervisor
        .clone()
        .unwrap_or_default()
        .worker_approval()
}

fn orchestrator_level(config: &PawConfig) -> ApprovalLevel {
    config
        .supervisor
        .clone()
        .unwrap_or_default()
        .orchestrator_approval()
}

/// The pane command a plain worker on `cli` launches under `config`.
fn worker_command(config: &PawConfig, cli: &str) -> String {
    CliProfile::resolve(cli, &config.clis)
        .launch_command(&worker_level(config), LaunchSession::None)
}

/// `config.toml` in a fresh repository with `repo_text`, and a global file
/// with `global_text` when given; returns the merged load.
fn load_merged(repo_text: Option<&str>, global_text: Option<&str>) -> PawConfig {
    let tmp = TempDir::new().unwrap();
    let repo = tmp.path().join("repo");
    std::fs::create_dir_all(repo.join(".git-paw")).unwrap();
    if let Some(text) = repo_text {
        std::fs::write(repo.join(".git-paw").join("config.toml"), text).unwrap();
    }
    let global = tmp.path().join("global.toml");
    if let Some(text) = global_text {
        std::fs::write(&global, text).unwrap();
    }
    load_config_from(&global, &repo)
        .expect("config loads")
        .config
}

// --- core-configuration: version-1 `auto` approval values load as `accept-edits` ---

#[test]
fn a_version1_auto_worker_launches_exactly_as_before() {
    let config = parse("default_cli = \"claude\"\n[supervisor]\nagent_approval = \"auto\"\n");
    assert_eq!(worker_level(&config), ApprovalLevel::AcceptEdits);
    // The command v0.20.0 built for this config, byte for byte.
    assert_eq!(
        worker_command(&config, "claude"),
        "env CLAUDE_CODE_DISABLE_AUTO_MEMORY=1 CLAUDE_CODE_PLUGIN_DIRS= \
         CLAUDE_CODE_ENABLE_PROMPT_SUGGESTION=false claude --setting-sources project,local \
         --permission-mode acceptEdits"
    );
}

#[test]
fn every_version1_auto_path_migrates() {
    let config = parse(
        "[supervisor]\nagent_approval = \"auto\"\napproval = \"auto\"\n\
         [profiles.routine]\nkind = \"worker\"\ndescription = \"d\"\ncli = \"claude\"\n\
         approval = \"auto\"\n\
         [clis.claude]\ncommand = \"claude\"\napproval_args = { auto = \"--permission-mode auto\" }\n",
    );
    let group = config.supervisor.clone().unwrap();
    assert_eq!(group.agent_approval, Some(ApprovalLevel::AcceptEdits));
    assert_eq!(group.approval, Some(ApprovalLevel::AcceptEdits));
    let routine = config.profiles.values().next().unwrap();
    assert_eq!(routine.approval, Some(ApprovalLevel::AcceptEdits));
    let args = &config.clis["claude"].approval_args;
    for key in ["accept-edits", "auto"] {
        assert_eq!(
            args.get(key).map(String::as_str),
            Some("--permission-mode auto"),
            "{key}: {args:?}"
        );
    }
}

/// The version-1 `approval_args` key `auto` is copied, not renamed: a worker
/// left at the default (now `auto`) keeps launching exactly what v0.20.0
/// launched for it, whether the CLI has a family row or none.
#[test]
fn a_version1_auto_override_still_reaches_default_workers() {
    const RESTRICT: &str = "--permission-mode acceptEdits --disallowedTools Bash(git push:*)";
    for (case, entry) in [
        ("claude family", "family = \"claude\"\n"),
        ("no family", ""),
    ] {
        let config = parse(&format!(
            "[clis.cw]\ncommand = \"cw\"\n{entry}approval_args = {{ auto = \"{RESTRICT}\" }}\n"
        ));
        assert_eq!(worker_level(&config), ApprovalLevel::Auto, "{case}");
        let command = worker_command(&config, "cw");
        assert!(command.ends_with(RESTRICT), "{case}: {command}");
        let edits = CliProfile::resolve("cw", &config.clis)
            .launch_command(&ApprovalLevel::AcceptEdits, LaunchSession::None);
        assert!(edits.ends_with(RESTRICT), "{case}: {edits}");
    }
}

#[test]
fn an_existing_accept_edits_key_is_not_overwritten_by_the_copy() {
    let config = parse(
        "[clis.x]\ncommand = \"x\"\napproval_args = { auto = \"--a\", accept-edits = \"--e\" }\n",
    );
    let args = &config.clis["x"].approval_args;
    assert_eq!(args.get("accept-edits").map(String::as_str), Some("--e"));
    assert_eq!(args.get("auto").map(String::as_str), Some("--a"));
}

#[test]
fn version1_auto_paths_migrate_without_a_supervisor_table() {
    let config = parse(
        "[profiles.routine]\nkind = \"worker\"\ndescription = \"d\"\ncli = \"claude\"\n\
         approval = \"auto\"\n",
    );
    let routine = config.profiles.values().next().unwrap();
    assert_eq!(routine.approval, Some(ApprovalLevel::AcceptEdits));
}

#[test]
fn other_approval_values_and_keys_are_left_as_written() {
    let config = parse(
        "[supervisor]\nagent_approval = \"full-auto\"\napproval = \"manual\"\n\
         [clis.x]\ncommand = \"x\"\napproval_args = { full-auto = \"--y\", manual = \"--m\" }\n",
    );
    let group = config.supervisor.clone().unwrap();
    assert_eq!(group.agent_approval, Some(ApprovalLevel::FullAuto));
    assert_eq!(group.approval, Some(ApprovalLevel::Manual));
    let mut keys: Vec<&String> = config.clis["x"].approval_args.keys().collect();
    keys.sort();
    assert_eq!(keys, ["full-auto", "manual"]);
}

#[test]
fn a_hand_written_auto_mode_override_keeps_working() {
    let config = parse(
        "[supervisor]\nagent_approval = \"auto\"\n\
         [clis.claude]\ncommand = \"claude\"\napproval_args = { auto = \"--permission-mode auto\" }\n",
    );
    let command = worker_command(&config, "claude");
    assert!(command.contains("--permission-mode auto"), "{command}");
    assert!(!command.contains("acceptEdits"), "{command}");
}

#[test]
fn a_version2_auto_is_the_cli_auto_mode_and_is_not_rewritten() {
    let config = parse(
        "version = 2\n[workers]\napproval = \"auto\"\n\
         [profiles.deep]\nkind = \"worker\"\ndescription = \"d\"\ncli = \"claude\"\n\
         approval = \"auto\"\n\
         [clis.claude]\ncommand = \"claude\"\napproval_args = { auto = \"--permission-mode auto --x\" }\n",
    );
    assert_eq!(worker_level(&config), ApprovalLevel::Auto);
    let deep = config.profiles.values().next().unwrap();
    assert_eq!(deep.approval, Some(ApprovalLevel::Auto));
    assert!(config.clis["claude"].approval_args.contains_key("auto"));
    assert!(worker_command(&config, "claude").ends_with("--permission-mode auto --x"));
}

#[test]
fn every_unset_worker_approval_resolves_to_auto() {
    let claude = "default_cli = \"claude\"\n";
    for (case, repo) in [
        (
            "version-1 file with no worker approval",
            Some(format!("{claude}[broker]\nenabled = true\n")),
        ),
        (
            "version-1 file with a [supervisor] table and no approval",
            Some(format!("{claude}[supervisor]\nenabled = true\n")),
        ),
        (
            "version-2 file with no approval keys",
            Some(format!("version = 2\n{claude}")),
        ),
        ("no configuration file", None),
    ] {
        let config = load_merged(repo.as_deref(), None);
        assert_eq!(worker_level(&config), ApprovalLevel::Auto, "{case}");
        let command = worker_command(&config, "claude");
        assert!(
            command.contains("--permission-mode auto"),
            "{case}: {command}"
        );
        assert!(!command.contains("acceptEdits"), "{case}: {command}");
        assert_eq!(orchestrator_level(&config), ApprovalLevel::Auto, "{case}");
    }
}

#[test]
fn a_set_worker_approval_wins_over_an_unset_one() {
    let config = load_merged(
        Some("[broker]\nenabled = true\n"),
        Some("version = 2\n[workers]\napproval = \"manual\"\n"),
    );
    assert_eq!(worker_level(&config), ApprovalLevel::Manual);
    assert_eq!(orchestrator_level(&config), ApprovalLevel::Manual);
}

/// An unset approval in the repository file never overrides a set one in
/// the global file, even when the repository file has coordination tables of
/// its own (a coordinated `init` writes `[orchestrator.gates]`; a version-1
/// `[supervisor]` table always yields `[orchestrator]`).
#[test]
fn an_unset_repository_approval_never_overrides_a_set_global_one() {
    let global = "version = 2\n[workers]\napproval = \"manual\"\n\
                  [orchestrator]\napproval = \"accept-edits\"\n";
    for (case, repo) in [
        (
            "version-2 gates only",
            "version = 2\n[orchestrator.gates]\ntest_command = \"just check\"\n",
        ),
        (
            "version-1 [supervisor] enabled",
            "[supervisor]\nenabled = true\n",
        ),
        (
            "version-2 [drive] only",
            "version = 2\n[drive]\nmanual_approvals_log = false\n",
        ),
        (
            "version-2 [workers] with other keys but no approval",
            "version = 2\n[workers]\nstrict_branch_guard = false\n",
        ),
    ] {
        let config = load_merged(Some(repo), Some(global));
        assert_eq!(worker_level(&config), ApprovalLevel::Manual, "{case}");
        assert_eq!(
            orchestrator_level(&config),
            ApprovalLevel::AcceptEdits,
            "{case}"
        );
        assert!(
            !worker_command(&config, "claude").contains("--permission-mode"),
            "{case}"
        );
    }
}

#[test]
fn add_cli_names_rewritten_values_and_copied_keys_separately() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    std::fs::write(
        &path,
        "[supervisor]\nagent_approval = \"auto\"\n\
         [clis.claude]\ncommand = \"claude\"\napproval_args = { auto = \"--x\" }\n",
    )
    .unwrap();
    let notice = add_custom_cli_to(&path, "my-agent", "/bin/my-agent", None)
        .unwrap()
        .expect("a rewrite notice");
    assert!(
        notice.contains(
            "rewrote the version-1 approval \"auto\" as \"accept-edits\" at \
             supervisor.agent_approval;"
        ),
        "{notice}"
    );
    assert!(
        notice.ends_with(
            "copied approval_args key auto to accept-edits at clis.claude.approval_args.auto"
        ),
        "{notice}"
    );
}

#[test]
fn a_global_version1_auto_survives_an_unset_repository_approval() {
    let config = load_merged(
        Some("version = 2\n[orchestrator.gates]\ntest_command = \"just check\"\n"),
        Some("[supervisor]\nagent_approval = \"auto\"\n"),
    );
    assert_eq!(worker_level(&config), ApprovalLevel::AcceptEdits);
    assert_eq!(orchestrator_level(&config), ApprovalLevel::AcceptEdits);
}

#[test]
fn a_set_repository_approval_still_wins() {
    let config = load_merged(
        Some("version = 2\n[workers]\napproval = \"full-auto\"\n"),
        Some("version = 2\n[workers]\napproval = \"manual\"\n"),
    );
    assert_eq!(worker_level(&config), ApprovalLevel::FullAuto);
}

#[test]
fn a_delegate_profile_keeps_its_manual_default() {
    let config = parse(
        "[profiles.explorer]\nkind = \"delegate\"\ndescription = \"d\"\ncli = \"claude\"\n\
         skill = \"explorer\"\n",
    );
    let explorer = config.profiles.values().next().unwrap();
    assert_eq!(
        explorer.effective_approval(worker_level(&config)),
        ApprovalLevel::Manual
    );
}

#[test]
fn migration_leaves_the_file_untouched() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    let raw = "[profiles.routine]\nkind = \"worker\"\ndescription = \"d\"\ncli = \"claude\"\n\
               approval = \"auto\"\n";
    std::fs::write(&path, raw).unwrap();
    let before = std::fs::metadata(&path).unwrap().modified().unwrap();
    let _ = load_config_file(&path).unwrap().unwrap().discard_warnings();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), raw);
    assert_eq!(
        std::fs::metadata(&path).unwrap().modified().unwrap(),
        before
    );
}

// --- core-configuration: a version-1 `auto` warns once per file ---

fn warnings_for(raw: &str) -> Vec<String> {
    version1_warnings(Path::new("/repo/.git-paw/config.toml"), raw)
}

#[test]
fn one_warning_names_every_version1_auto_path() {
    let lines = warnings_for(
        "[supervisor]\nagent_approval = \"auto\"\n\
         [profiles.routine]\nkind = \"worker\"\ndescription = \"d\"\ncli = \"c\"\n\
         approval = \"auto\"\n",
    );
    let auto: Vec<&String> = lines
        .iter()
        .filter(|l| l.contains("version-1 approval value"))
        .collect();
    assert_eq!(auto.len(), 1, "{lines:#?}");
    let line = auto[0];
    for needle in [
        "/repo/.git-paw/config.toml",
        "supervisor.agent_approval",
        "profiles.routine.approval",
        "accept-edits",
        "0.21.0",
        "own auto mode",
    ] {
        assert!(line.contains(needle), "{needle:?} missing from {line}");
    }
}

#[test]
fn the_warning_says_a_copied_override_applies_at_both_levels() {
    let lines = warnings_for("[clis.x]\ncommand = \"x\"\napproval_args = { auto = \"--a\" }\n");
    let line = lines
        .iter()
        .find(|l| l.contains("clis.x.approval_args.auto"))
        .unwrap_or_else(|| panic!("{lines:#?}"));
    assert!(
        line.contains("applies at both accept-edits and auto"),
        "{line}"
    );
}

#[test]
fn unset_or_other_approvals_do_not_warn_about_auto() {
    for raw in [
        "[supervisor]\nenabled = true\n",
        "[supervisor]\nagent_approval = \"full-auto\"\n",
        "version = 2\n[workers]\napproval = \"auto\"\n",
    ] {
        let lines = warnings_for(raw);
        assert!(
            lines.iter().all(|l| !l.contains("\"auto\"")),
            "{raw}: {lines:#?}"
        );
    }
}

#[test]
fn the_registry_holds_the_version1_auto_entry() {
    let dep =
        crate::deprecation::lookup(crate::deprecation::V1_AUTO_APPROVAL.item).expect("registered");
    assert_eq!(dep.kind.label(), "configuration value");
    assert_eq!(dep.since, "0.21.0");
    assert_eq!(dep.removed_in, None);
    assert_eq!(
        dep.replacement,
        crate::deprecation::Replacement::Use("\"accept-edits\"")
    );
}

#[test]
fn config_check_reports_a_version1_auto_args_key() {
    let findings = validate::validate_file(
        validate::ConfigKind::Global,
        Path::new("/home/u/.config/git-paw/config.toml"),
        "[clis.claude]\ncommand = \"claude\"\napproval_args = { auto = \"--x\" }\n",
    );
    let finding = findings
        .iter()
        .find(|f| f.key_path.as_deref() == Some("clis.claude.approval_args.auto"))
        .unwrap_or_else(|| panic!("no finding: {findings:#?}"));
    assert_eq!(finding.severity, validate::Severity::Warning);
    assert!(
        finding.message.contains("accept-edits"),
        "{}",
        finding.message
    );
    assert!(finding.message.contains("0.21.0"), "{}", finding.message);
}

// --- core-configuration: rewriting a file never changes what its `auto` means ---

#[test]
fn add_cli_writes_the_migrated_value_and_names_it() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    std::fs::write(
        &path,
        "[clis.claude]\ncommand = \"claude\"\napproval_args = { auto = \"--permission-mode auto\" }\n",
    )
    .unwrap();
    let notice = add_custom_cli_to(&path, "my-agent", "/bin/my-agent", None)
        .unwrap()
        .expect("a rewrite notice");
    assert!(
        notice.contains(
            "copied approval_args key auto to accept-edits at clis.claude.approval_args.auto"
        ),
        "{notice}"
    );
    let written = std::fs::read_to_string(&path).unwrap();
    let doc: toml::Table = toml::from_str(&written).unwrap();
    assert_eq!(doc["version"].as_integer(), Some(2), "{written}");
    let args = doc["clis"]["claude"]["approval_args"].as_table().unwrap();
    for key in ["accept-edits", "auto"] {
        assert_eq!(
            args.get(key).and_then(toml::Value::as_str),
            Some("--permission-mode auto"),
            "{key}: {written}"
        );
    }
}

#[test]
fn add_cli_leaves_an_unset_worker_approval_unset() {
    for (case, raw) in [
        ("one custom CLI", "[clis.mine]\ncommand = \"/bin/mine\"\n"),
        (
            "a [supervisor] table with no approval",
            "[supervisor]\nenabled = true\n[clis.mine]\ncommand = \"/bin/mine\"\n",
        ),
    ] {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("config.toml");
        std::fs::write(&path, raw).unwrap();
        let notice = add_custom_cli_to(&path, "my-agent", "/bin/my-agent", None).unwrap();
        let written = std::fs::read_to_string(&path).unwrap();
        let doc: toml::Table = toml::from_str(&written).unwrap();
        assert_eq!(doc["version"].as_integer(), Some(2), "{case}: {written}");
        for table in ["workers", "orchestrator"] {
            assert!(
                doc.get(table).and_then(|t| t.get("approval")).is_none(),
                "{case}: {written}"
            );
        }
        assert!(
            notice.as_deref().is_none_or(|n| !n.contains("approval")),
            "{case}: {notice:?}"
        );
    }
}

// --- supervisor-config / cli-agent-profiles: the four levels ---

#[test]
fn invalid_levels_name_all_four_accepted_values() {
    for (case, text) in [
        (
            "worker approval",
            "version = 2\n[workers]\napproval = \"yolo\"\n",
        ),
        (
            "approval_args key",
            "[clis.mycli]\ncommand = \"mycli\"\napproval_args = { yolo-mode = \"--x\" }\n",
        ),
        (
            "profile approval",
            "[profiles.p]\nkind = \"worker\"\ndescription = \"d\"\ncli = \"c\"\napproval = \"yolo\"\n",
        ),
    ] {
        let err = load_error(text);
        for name in ["manual", "accept-edits", "auto", "full-auto"] {
            assert!(err.contains(name), "{case}: {name} missing from {err}");
        }
    }
}

#[test]
fn accept_edits_parses_everywhere_a_level_is_written() {
    let config = parse(
        "version = 2\n[workers]\napproval = \"accept-edits\"\n\
         [orchestrator]\napproval = \"accept-edits\"\n\
         [profiles.careful]\nkind = \"worker\"\ndescription = \"Edits only\"\ncli = \"claude\"\n\
         approval = \"accept-edits\"\n\
         [clis.mycli]\ncommand = \"mycli\"\napproval_args = { accept-edits = \"--edits-only\" }\n",
    );
    assert_eq!(worker_level(&config), ApprovalLevel::AcceptEdits);
    assert_eq!(orchestrator_level(&config), ApprovalLevel::AcceptEdits);
    let careful = config.profiles.values().next().unwrap();
    assert_eq!(careful.approval, Some(ApprovalLevel::AcceptEdits));
    assert!(
        CliProfile::resolve("claude", &config.clis)
            .launch_command(&ApprovalLevel::AcceptEdits, LaunchSession::None)
            .contains("--permission-mode acceptEdits")
    );
    assert!(
        CliProfile::resolve("mycli", &config.clis)
            .launch_command(&ApprovalLevel::AcceptEdits, LaunchSession::None)
            .contains("--edits-only")
    );
}

#[test]
fn an_override_for_one_level_does_not_apply_to_another() {
    let config = parse(
        "version = 2\n[clis.claude]\ncommand = \"claude\"\napproval_args = { auto = \"--some-auto-flag\" }\n",
    );
    assert_eq!(
        resolve_approval_flags("claude", &ApprovalLevel::AcceptEdits, &config.clis),
        "--permission-mode acceptEdits"
    );
}

#[test]
fn a_declared_family_supplies_both_new_rows() {
    let config = parse("[clis.claude-oss]\ncommand = \"claude\"\nfamily = \"claude\"\n");
    assert_eq!(
        resolve_approval_flags("claude-oss", &ApprovalLevel::AcceptEdits, &config.clis),
        "--permission-mode acceptEdits"
    );
    assert_eq!(
        resolve_approval_flags("claude-oss", &ApprovalLevel::Auto, &config.clis),
        "--permission-mode auto"
    );
}

#[test]
fn an_accept_edits_override_flag_is_denied_in_a_delegate_s_args() {
    let err = load_error(
        "[clis.mine]\ncommand = \"mine\"\napproval_args = { accept-edits = \"--edits-ok\" }\n\
         [profiles.fixer]\nkind = \"delegate\"\ndescription = \"d\"\ncli = \"mine\"\n\
         skill = \"explorer\"\nargs = \"--edits-ok\"\n",
    );
    assert!(err.contains("profiles.fixer"), "{err}");
    assert!(err.contains("args"), "{err}");
}

#[test]
fn an_accept_edits_delegate_is_a_writer() {
    let active = [crate::delegate::ActiveRun {
        profile: "careful".into(),
        level: ApprovalLevel::AcceptEdits,
        pid: std::process::id(),
        pgid: None,
        deadline: None,
        program: None,
        leader_start: None,
        ..crate::delegate::test_support::active_run()
    }];
    let err = crate::delegate::admit(&active, ApprovalLevel::Manual).unwrap_err();
    assert!(err.contains("careful"), "{err}");
    assert!(crate::delegate::admit(&[], ApprovalLevel::AcceptEdits).is_ok());
    let reader = [crate::delegate::ActiveRun {
        level: ApprovalLevel::Manual,
        ..active[0].clone()
    }];
    assert!(crate::delegate::admit(&reader, ApprovalLevel::AcceptEdits).is_err());
}
