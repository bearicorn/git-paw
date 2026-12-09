use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use super::*;
use crate::config::profiles::{ProfileKind, ProfileName};
use crate::config::{
    ApprovalLevel, BrokerPublish, BudgetCost, OnExhausted, RoleGatingMode, TellMode,
    WorktreePlacement,
};

/// The expected `(key_path, severity)` list of one case.
type Expected = &'static [(Option<&'static str>, Severity)];

const KINDS: [ConfigKind; 2] = [ConfigKind::Global, ConfigKind::Repo];

fn path_for(kind: ConfigKind) -> PathBuf {
    match kind {
        ConfigKind::Global => PathBuf::from("/home/u/.config/git-paw/config.toml"),
        ConfigKind::Repo => PathBuf::from("/repo/.git-paw/config.toml"),
    }
}

/// `(key_path, severity)` of every finding, in order.
fn summary(findings: &[ConfigFinding]) -> Vec<(Option<&str>, Severity)> {
    findings
        .iter()
        .map(|f| (f.key_path.as_deref(), f.severity))
        .collect()
}

#[test]
fn each_finding_kind_is_reported_with_its_key_and_severity_in_both_files() {
    use Severity::{Error, Warning};
    let cases: &[(&str, &str, Expected)] = &[
        ("empty file", "", &[]),
        (
            "unknown key",
            "[broker]\nprot = 9119\n",
            &[(Some("broker.prot"), Warning)],
        ),
        ("explicit empty list", "[worktree.env]\ncopy = []\n", &[]),
        ("explicit empty unknown table", "[later]\n", &[]),
        (
            "deprecated tables",
            "[supervisor.auto_approve]\nenabled = true\n\n\
             [supervisor.common_dev_allowlist]\nstacks = [\"rust\", \"elixir\"]\n",
            &[
                (Some("supervisor.auto_approve"), Warning),
                (Some("supervisor.common_dev_allowlist"), Warning),
            ],
        ),
        (
            "unknown default CLI",
            "default_cli = \"clade\"\n",
            &[(Some("default_cli"), Warning)],
        ),
        (
            "unknown default spec CLI",
            "default_spec_cli = \"clade\"\n",
            &[(Some("default_spec_cli"), Warning)],
        ),
        ("built-in default CLI", "default_cli = \"claude\"\n", &[]),
        (
            "default CLI defined under [clis]",
            "default_cli = \"mine\"\n[clis.mine]\ncommand = \"mine\"\n",
            &[],
        ),
        (
            "approval level rejected at load",
            "[clis.x]\ncommand = \"x\"\napproval_args = { always = \"--yolo\" }\n",
            &[(Some("clis.x.approval_args"), Error)],
        ),
        (
            "session template rejected at load",
            "[clis.x]\ncommand = \"x\"\nresume_args = \"--resume\"\n",
            &[(Some("clis.x.resume_args"), Error)],
        ),
        (
            "port stride",
            "[worktree.ports]\nbase = 3000\nstride = 1\nvars = [\"A\", \"B\"]\n",
            &[(Some("worktree.ports.stride"), Warning)],
        ),
        (
            "newer version",
            "version = 99\nbogus = 1\n",
            &[(Some("version"), Error)],
        ),
        (
            "invalid version",
            "version = 0\n",
            &[(Some("version"), Error)],
        ),
        (
            "syntax error",
            "bogus = 1\nname = \"open\n",
            &[(None, Error)],
        ),
        (
            "type mismatch",
            "[broker]\nport = \"high\"\n",
            &[(Some("broker.port"), Error)],
        ),
        (
            "type mismatch beside an unknown key",
            "mouse = 3\nbogus = 1\n",
            &[(Some("mouse"), Error), (Some("bogus"), Warning)],
        ),
    ];
    for kind in KINDS {
        let path = path_for(kind);
        for (name, raw, expected) in cases {
            let findings = validate_file(kind, &path, raw);
            assert_eq!(
                summary(&findings),
                *expected,
                "{kind} / {name}: {findings:#?}"
            );
            for f in &findings {
                assert_eq!(f.file, path, "{kind} / {name}");
                assert!(!f.message.is_empty() && !f.remedy.is_empty(), "{f:?}");
            }
        }
    }
}

#[test]
fn a_type_error_names_the_key_whose_value_is_wrong() {
    for (raw, key) in [
        ("[broker]\nport = \"high\"\n", "broker.port"),
        ("mouse = 3\n", "mouse"),
        (
            "[clis.x]\ncommand = \"x\"\nprompt_profile = { readiness_markers = 3 }\n",
            "clis.x.prompt_profile.readiness_markers",
        ),
        ("[clis.x]\ndisplay_name = \"X\"\n", "clis.x"),
    ] {
        let findings = validate_file(ConfigKind::Repo, Path::new("c.toml"), raw);
        assert_eq!(
            summary(&findings),
            [(Some(key), Severity::Error)],
            "{raw:?}"
        );
        assert!(findings[0].remedy.contains(key), "{:?}", findings[0]);
    }
}

#[test]
fn a_syntax_error_names_its_line_and_is_the_only_finding() {
    let raw = "default_cli = \"clade\"\nbogus = 1\n[broker]\nbind = \"127.0.0.1\n";
    let findings = validate_file(ConfigKind::Repo, Path::new("c.toml"), raw);
    assert_eq!(findings.len(), 1, "{findings:#?}");
    assert_eq!(findings[0].severity, Severity::Error);
    assert!(
        findings[0].message.contains("line 4"),
        "{}",
        findings[0].message
    );
}

#[test]
fn a_deprecated_table_is_one_finding_naming_its_release_and_no_effect() {
    let raw = "[supervisor.auto_approve]\nenabled = true\nsafe_commands = [\"ls\"]\n\
               [supervisor.common_dev_allowlist]\nstacks = [\"rust\", \"elixir\"]\n";
    let findings = validate_file(ConfigKind::Repo, Path::new("c.toml"), raw);
    assert_eq!(findings.len(), 2, "{findings:#?}");
    for f in &findings {
        assert!(f.message.contains("0.17.0"), "{}", f.message);
        assert!(f.message.contains("no effect"), "{}", f.message);
        assert!(f.remedy.contains("remove"), "{}", f.remedy);
        assert!(!format!("{f:?}").contains("elixir"), "{f:?}");
    }
}

#[test]
fn a_broken_file_does_not_stop_the_other_file_being_validated() {
    let repo = validate_file(ConfigKind::Repo, &path_for(ConfigKind::Repo), "[broker\n");
    let global = validate_file(
        ConfigKind::Global,
        &path_for(ConfigKind::Global),
        "[broker]\nprot = 1\n",
    );
    assert_eq!(summary(&repo), [(None, Severity::Error)]);
    assert_eq!(summary(&global), [(Some("broker.prot"), Severity::Warning)]);
}

#[test]
fn config_version_reports_what_the_migration_api_reads() {
    for (raw, expected) in [
        ("", Some(1)),
        ("version = 1\n", Some(1)),
        ("version = 99\n", Some(99)),
        ("version = 0\n", None),
        ("version = \"one\"\n", None),
        ("[broken\n", None),
    ] {
        assert_eq!(config_version(raw), expected, "{raw:?}");
    }
}

/// A `ConfigFile` with every field set to a value that serializes, built from
/// full struct literals so a new wire field fails to compile here until it
/// is added.
#[allow(clippy::too_many_lines)]
fn every_field() -> wire::ConfigFile {
    let s = || Some("x".to_string());
    let list = || Some(vec!["x".to_string()]);
    let name = ProfileName::new("p").expect("valid name");
    wire::ConfigFile {
        version: Some(1),
        default_cli: s(),
        default_spec_cli: s(),
        default_mode: Some(crate::config::DefaultMode::Coordinated),
        default_profile: Some(name.clone()),
        branch_prefix: s(),
        mouse: Some(true),
        clis: HashMap::from([(
            "c".to_string(),
            wire::CustomCli {
                command: "c".into(),
                display_name: s(),
                submit_delay_ms: Some(1),
                settings_path: s(),
                approval_args: HashMap::from([("auto".to_string(), "--a".to_string())]),
                prompt_profile: Some(wire::CliPromptProfileOverride {
                    readiness_markers: list(),
                    approval_markers: list(),
                    live_prompt_markers: list(),
                    mid_response_markers: list(),
                    prompt_boilerplate_markers: list(),
                    command_header_markers: list(),
                    file_prompt_pattern: s(),
                    option_line_pattern: s(),
                    broad_grant_marker: s(),
                    input_sigils: list(),
                    mode_accept_edits_markers: list(),
                    mode_interactive_markers: list(),
                    stream_error_markers: list(),
                    context_bloat_pattern: s(),
                    paste_buffer_pattern: s(),
                    cli_unavailable_markers: list(),
                    menu_cursor_glyphs: list(),
                    menu_footer_markers: list(),
                }),
                session_id_args: s(),
                resume_args: s(),
                mcp: Some(true),
                headless_args: s(),
                family: s(),
                args: s(),
                sandbox: s(),
                sandbox_args: s(),
                inherit_operator_config: true,
            },
        )]),
        presets: HashMap::from([(
            "p".to_string(),
            wire::Preset {
                branches: vec!["b".into()],
                cli: "c".into(),
            },
        )]),
        profiles: BTreeMap::from([(
            name,
            wire::ProfileEntry {
                kind: ProfileKind::Worker,
                description: "d".into(),
                cli: "c".into(),
                args: s(),
                skill: s(),
                approval: Some(ApprovalLevel::Manual),
                timeout_seconds: Some(1),
            },
        )]),
        specs: Some(wire::SpecsConfig {
            wave: None,
            dir: s(),
            spec_type: s(),
        }),
        logging: Some(wire::LoggingConfig {
            enabled: true,
            ..Default::default()
        }),
        dashboard: Some(wire::DashboardConfig {
            enabled: Some(true),
            show_message_log: true,
            broker_log: wire::BrokerLogConfig {
                max_messages: 1,
                default_visible: true,
                height_lines: 1,
            },
        }),
        broker: wire::BrokerConfig {
            enabled: true,
            port: Some(1),
            bind: "b".into(),
            watcher: wire::WatcherConfig {
                republish_working_ttl_seconds: Some(1),
            },
            wave_stall_minutes: Some(1),
        },
        orchestrator: Some(wire::OrchestratorTable {
            cli: s(),
            approval: Some(ApprovalLevel::Manual),
            verify_on_commit_nudge: Some(true),
            auto_revert: Some(true),
            gates: wire::GatesTable {
                test_command: s(),
                lint_command: s(),
                build_command: s(),
                doc_build_command: s(),
                doc_tool_command: s(),
                spec_validate_command: s(),
                fmt_check_command: s(),
                security_audit_command: s(),
            },
            escalation: wire::EscalationConfig {
                enabled: true,
                timeout_seconds: 7,
            },
        }),
        workers: Some(wire::WorkersTable {
            approval: Some(ApprovalLevel::Manual),
            strict_branch_guard: Some(true),
            resume_nudge: Some(true),
            resume_message: Some("x".into()),
            tell: wire::TellConfig {
                mode: TellMode::default(),
                inventory_max_age_seconds: 1,
            },
        }),
        drive: Some(wire::DriveTable {
            manual_approvals_log: Some(true),
            branch_refresh: Some(true),
            no_progress_window_seconds: Some(1),
            context_bloat_threshold_k: Some(1),
            blocked_on_orchestrator_window_seconds: Some(1),
            budget_max_tokens: Some(1),
            budget_max_cost: Some(BudgetCost::new(1.0).expect("positive")),
            budget_on_exhausted: Some(OnExhausted::default()),
            wake_gap_seconds: Some(1),
            committed_idle_seconds: Some(1),
            correction: wire::CorrectionConfig {
                auto_loopback: true,
                max_cycles: 1,
                on_exhausted: OnExhausted::default(),
                escalate_after_cycles: 1,
                gate_tags: vec!["x".into()],
            },
            conflict: wire::ConflictConfig {
                window_seconds: 1,
                warn_on_intent_overlap: true,
                escalate_on_violation: true,
            },
            learnings: wire::DriveLearnings {
                enabled: true,
                flush_interval_seconds: 1,
                broker_publish: BrokerPublish::default(),
            },
        }),
        governance: wire::GovernanceConfig {
            adr: Some(PathBuf::from("x")),
            test_strategy: Some(PathBuf::from("x")),
            security: Some(PathBuf::from("x")),
            dod: Some(PathBuf::from("x")),
            constitution: Some(PathBuf::from("x")),
            readme: Some(PathBuf::from("x")),
            docs: Some(PathBuf::from("x")),
        },
        layout: Some(wire::LayoutConfig {
            border_affordances: Some(true),
            max_agents: Some(1),
            agents_per_row: Some(1),
        }),
        opsx: Some(wire::OpsxConfig {
            role_gating: Some(RoleGatingMode::Warn),
        }),
        mcp: wire::McpConfig {
            name: s(),
            allow_repo_writes: true,
        },
        worktree_placement: Some(WorktreePlacement::Child),
        docs_base_url: s(),
        finish: Some(wire::FinishConfig {
            strategy: Some(crate::config::FinishStrategy::MergeCommit),
        }),
        worktree: Some(wire::WorktreeConfig {
            env: Some(wire::WorktreeEnvConfig {
                copy: vec!["x".into()],
            }),
            ports: Some(wire::WorktreePortsConfig {
                base: 1,
                stride: 1,
                vars: vec!["x".into()],
            }),
            hooks: Some(wire::WorktreeHooksConfig {
                on_create: s(),
                on_remove: s(),
            }),
            shared_deps: Some(wire::WorktreeSharedDepsConfig {
                links: vec!["x".into()],
            }),
        }),
    }
}

/// Every key path in `value`, depth first.
fn key_paths(value: &toml::Value, prefix: &str, out: &mut Vec<String>) {
    let Some(table) = value.as_table() else {
        return;
    };
    for (key, child) in table {
        let path = if prefix.is_empty() {
            key.clone()
        } else {
            format!("{prefix}.{key}")
        };
        out.push(path.clone());
        key_paths(child, &path, out);
    }
}

#[test]
fn every_wire_field_is_a_known_key() {
    let doc = toml::Value::try_from(every_field()).expect("fixture serializes");
    let mut found: Vec<String> = Vec::new();
    walk(&ROOT, &doc, "", &mut found);
    assert!(
        found.is_empty(),
        "wire fields missing from the known-key tree: {found:?}"
    );

    // The fixture really serialized every field: each table field it sets
    // appears, deprecated ones included.
    let mut paths = Vec::new();
    key_paths(&doc, "", &mut paths);
    for expected in [
        "orchestrator.gates.security_audit_command",
        "orchestrator.escalation.timeout_seconds",
        "workers.tell.inventory_max_age_seconds",
        "drive.learnings.broker_publish",
        "clis.c.inherit_operator_config",
        "clis.c.prompt_profile.menu_footer_markers",
        "worktree.hooks.on_remove",
        "worktree.shared_deps.links",
    ] {
        assert!(
            paths.iter().any(|p| p == expected),
            "{expected} not in {paths:?}"
        );
    }
}

/// Scenarios: Each old key is a finding with its new name; A user-level
/// version-1 file names its path.
#[test]
fn a_version1_key_names_the_migrate_command_with_the_path_for_a_non_repo_file() {
    let raw = "[supervisor]\ntest_command = \"just check\"\nagent_approval = \"manual\"\n";
    for (kind, command) in [
        (ConfigKind::Repo, "`git paw config migrate`"),
        (
            ConfigKind::Global,
            "`git paw config migrate --path /home/u/.config/git-paw/config.toml`",
        ),
    ] {
        let findings = validate_file(kind, &path_for(kind), raw);
        for (key, new) in [
            (
                "supervisor.test_command",
                "[orchestrator.gates] test_command",
            ),
            ("supervisor.agent_approval", "[workers] approval"),
        ] {
            let f = findings
                .iter()
                .find(|f| f.key_path.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("{kind}: no finding for {key}: {findings:?}"));
            assert_eq!(f.severity, Severity::Warning, "{kind} {key}");
            assert!(f.message.contains(new), "{kind}: {}", f.message);
            assert!(f.remedy.contains(command), "{kind}: {}", f.remedy);
        }
    }
}
