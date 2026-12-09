//! Unit tests for the pure `doctor` check functions.
//!
//! Each check is a pure function from probed inputs to [`CheckResult`]s, so
//! every ✓/⚠/✗ decision is exercised over injected state — no real git, tmux,
//! config file, port, or session is involved. Extracted into a `#[path]` child
//! file to keep `doctor.rs` production-only.

use super::*;
use crate::config::validate::ConfigKind;

/// Finds the check named `name`, panicking with the available names when it is
/// absent — a missing check should read as a test failure, not a silent skip.
fn named<'a>(checks: &'a [CheckResult], name: &str) -> &'a CheckResult {
    checks.iter().find(|c| c.name == name).unwrap_or_else(|| {
        let available: Vec<&str> = checks.iter().map(|c| c.name.as_str()).collect();
        panic!("no check named '{name}'; available: {available:?}")
    })
}

/// A tool probe that resolves with the given version banner.
fn tool(banner: &str) -> ToolProbe {
    ToolProbe {
        path: Some(format!(
            "/usr/bin/{}",
            banner.split_whitespace().next().unwrap_or("tool")
        )),
        version: Some(banner.to_string()),
    }
}

/// An environment where both tools are present and current and we are in a repo.
fn healthy_environment() -> EnvironmentProbe {
    EnvironmentProbe {
        git: tool("git version 2.39.3"),
        tmux: tool("tmux 3.4"),
        in_repo: true,
    }
}

// -- Status model ---------------------------------------------------------

fn worker(cli: &str, declared: Option<&str>) -> WorkerSandboxProbe {
    WorkerSandboxProbe {
        cli: cli.into(),
        declared: declared.map(Into::into),
        refusal: None,
        wrapper_agent_binary: None,
        profile: None,
        full_auto: None,
    }
}

const SBX_MODE: &str = "wrapper";

/// One unsandboxed (`claude`) and one wrapper-declared (`sbx`) worker.
fn mixed_workers(full_auto: bool) -> SandboxModeProbe {
    SandboxModeProbe {
        full_auto,
        workers: vec![worker("claude", None), worker("sbx", Some(SBX_MODE))],
    }
}

fn row_for<'a>(checks: &'a [CheckResult], cli: &str) -> &'a CheckResult {
    let name = format!("sandbox mode: {cli}");
    checks
        .iter()
        .find(|c| c.name == name)
        .unwrap_or_else(|| panic!("no {name:?} row in {checks:?}"))
}

#[test]
fn at_full_auto_an_undeclared_worker_warns_naming_itself_with_a_remedy() {
    let checks = check_sandbox_mode(&mixed_workers(true));
    let row = row_for(&checks, "claude");
    assert_eq!(row.status, CheckStatus::Warn);
    assert!(row.detail.contains("claude"), "{row:?}");
    assert!(
        row.remedy
            .as_deref()
            .is_some_and(|r| r.contains("sandbox guide")),
        "{row:?}"
    );
}

/// Scenario "A declared sandbox at full-auto is not shown as verified".
#[test]
fn at_full_auto_a_declared_worker_warns_declared_not_verified() {
    let checks = check_sandbox_mode(&mixed_workers(true));
    let row = row_for(&checks, "sbx");
    assert_eq!(row.status, CheckStatus::Warn);
    assert!(
        row.detail
            .contains(&format!("sbx: {SBX_MODE} (declared, not verified)")),
        "{row:?}"
    );
    assert!(row.remedy.is_some());
}

#[test]
fn below_full_auto_workers_pass_and_a_declared_one_keeps_its_label() {
    let checks = check_sandbox_mode(&mixed_workers(false));
    assert!(
        checks.iter().all(|c| c.status == CheckStatus::Ok),
        "{checks:?}"
    );
    assert!(row_for(&checks, "claude").detail.contains("claude: none"));
    assert!(
        row_for(&checks, "sbx")
            .detail
            .contains(&format!("sbx: {SBX_MODE} (declared)"))
    );
}

/// Scenario "A wrapper that is the agent CLI itself warns".
#[test]
fn a_wrapper_whose_command_is_an_agent_binary_warns_at_any_level() {
    for full_auto in [false, true] {
        let mut sbx = worker("sbx", Some(SBX_MODE));
        sbx.wrapper_agent_binary = Some("claude".into());
        let checks = check_sandbox_mode(&SandboxModeProbe {
            full_auto,
            workers: vec![sbx],
        });
        let row = row_for(&checks, "sbx");
        assert_eq!(row.status, CheckStatus::Warn, "full_auto = {full_auto}");
        assert!(row.detail.contains("`claude`"), "{row:?}");
    }
}

/// Scenario "Doctor reports a launch the sandbox rule would refuse".
#[test]
fn a_launch_that_would_be_refused_fails_with_the_refusal() {
    let mut codex = worker("codex", Some("native"));
    codex.refusal = Some("[clis.codex] declares sandbox = \"native\"".into());
    let checks = check_sandbox_mode(&SandboxModeProbe {
        full_auto: true,
        workers: vec![codex],
    });
    let row = row_for(&checks, "codex");
    assert_eq!(row.status, CheckStatus::Fail);
    assert!(row.detail.contains("would be refused"), "{row:?}");
    assert!(row.remedy.is_some());
}

#[test]
fn with_no_worker_cli_the_check_never_warns() {
    for full_auto in [false, true] {
        let checks = check_sandbox_mode(&SandboxModeProbe {
            full_auto,
            workers: Vec::new(),
        });
        assert_eq!(checks.len(), 1);
        assert_eq!(checks[0].status, CheckStatus::Ok, "full_auto = {full_auto}");
    }
}

#[test]
fn the_report_surfaces_an_unsandboxed_full_auto_warning() {
    let checks = run_checks(&Probes {
        sandbox_mode: mixed_workers(true),
        ..Probes::default()
    });
    assert_eq!(row_for(&checks, "claude").status, CheckStatus::Warn);
}

/// A `skill sources` probe driving the check into both non-✓ branches.
fn broken_skill_sources() -> SkillSourcesProbe {
    SkillSourcesProbe {
        skills: vec![(
            "coordination".into(),
            SkillSource::Broken {
                path: Some("/repo/.agents/skills/coordination/SKILL.md".into()),
                error: "invalid frontmatter".into(),
            },
        )],
        ignored_overrides: vec!["/repo/.agents/skills/cli-setup".into()],
    }
}

/// A spec workflow whose only definition exists but is not committed.
fn uncommitted_spec_workflow() -> SpecWorkflowProbe {
    SpecWorkflowProbe {
        resolved_format: Some("openspec".into()),
        command: Some("/opsx:apply".into()),
        placement: WorktreePlacement::Sibling,
        clis: vec![WorkflowCliProbe {
            cli: "claude".into(),
            locations: vec![WorkflowDefinitionProbe {
                path: ".claude/commands/opsx/apply.md".into(),
                present: true,
                committed: false,
            }],
        }],
    }
}

#[test]
fn every_non_ok_check_carries_a_remedy() {
    // The report contract: a ⚠ or ✗ is only actionable with a remedy line.
    // Drive every check function into its non-✓ branches at once.
    let probes = Probes {
        environment: EnvironmentProbe::default(),
        sandbox: SandboxProbe {
            backend: "sandbox-exec",
            available: true,
        },
        sandbox_mode: SandboxModeProbe::default(),
        approval_levels: ApprovalLevelsProbe::default(),
        worker_user_settings: WorkerUserSettingsProbe::default(),
        clis: Vec::new(),
        cli_identities: vec![CliIdentityProbe {
            id: "fast".into(),
            ambiguity: Some("[clis.fast] is ambiguous".into()),
        }],
        configured_clis: Vec::new(),
        cli_setup: crate::cli_setup::doctor::SetupProbe::default(),
        broad_grants: crate::cli_setup::doctor::BroadGrantProbe::default(),
        grant_residue: crate::cli_setup::doctor::ResidueProbe {
            files: vec![(
                ".claude/settings.local.json".into(),
                r#"{"permissions":{"allow":["Bash(curl *)"]}}"#.into(),
            )],
        },
        config: ConfigProbe {
            path: ".git-paw/config.toml".into(),
            present: true,
            placement: WorktreePlacement::Sibling,
            files: vec![config_file(
                ConfigKind::Repo,
                ".git-paw/config.toml",
                "[broker\n",
            )],
            ..ConfigProbe::default()
        },
        spec_system: SpecSystemProbe::default(),
        spec_cli: SpecCliProbe {
            configured_default_spec_cli: Some("claude-oss".into()),
            discovered_spec_count: 1,
            resolved_clis: vec!["claude".into()],
        },
        spec_workflow: uncommitted_spec_workflow(),
        bundled_scripts: failing_bundled_scripts(),
        skill_sources: broken_skill_sources(),
        broker: BrokerProbe {
            enabled: true,
            bind: "127.0.0.1".into(),
            port: 9119,
            port_source: crate::config::PortSource::Pinned,
            port_state: PortState::Foreign,
        },
        supervisor: SupervisorProbe {
            enabled: true,
            gates: vec![GateCommandProbe {
                label: "test_command",
                command: "nope check".into(),
                binary: "nope".into(),
                on_path: false,
            }],
            sweep_installed: false,
            unenforceable_cost_cap: false,
        },
        session: SessionProbe::Reconciled {
            session: "paw-demo".into(),
            drifts: every_drift(),
            unobserved: Vec::new(),
        },
        hygiene: HygieneProbe {
            missing_gitignore_entries: vec![".git-paw/logs/".into()],
            stale_orchestrator_pointer: true,
            tracked_generated: Some(vec![crate::init::TrackedGenerated {
                entry: ".git-paw/scripts/",
                files: vec![".git-paw/scripts/broker.sh".into()],
            }]),
        },
    };

    let checks = run_checks(&probes);
    assert!(!checks.is_empty(), "the report should not be empty");
    for check in &checks {
        match check.status {
            CheckStatus::Ok => assert!(
                check.remedy.is_none(),
                "a ✓ check should carry no remedy: {check:?}"
            ),
            CheckStatus::Warn | CheckStatus::Fail | CheckStatus::Skipped => {
                let remedy = check.remedy.as_deref().unwrap_or("");
                assert!(
                    !remedy.trim().is_empty(),
                    "every ⚠/✗ check needs an actionable remedy: {check:?}"
                );
            }
        }
    }
}

#[test]
fn report_covers_every_documented_group() {
    let checks = run_checks(&Probes {
        environment: healthy_environment(),
        ..Probes::default()
    });
    for group in [
        GROUP_ENVIRONMENT,
        GROUP_CLIS,
        GROUP_CONFIG,
        GROUP_SPEC_SYSTEM,
        GROUP_BUNDLED_SCRIPTS,
        GROUP_BROKER,
        GROUP_COORDINATION,
        GROUP_HYGIENE,
    ] {
        assert!(
            checks.iter().any(|c| c.group == group),
            "the report should cover the '{group}' group"
        );
    }
}

// -- Version parsing ------------------------------------------------------

#[test]
fn parse_version_reads_the_leading_major_minor_pair() {
    for (banner, expected) in [
        ("git version 2.39.3 (Apple Git-146)", Some((2, 39))),
        ("git version 2.5.0", Some((2, 5))),
        ("tmux 3.4", Some((3, 4))),
        ("tmux 3.3a", Some((3, 3))),
        ("tmux next-3.5", Some((3, 5))),
        ("Python 3.12.4", Some((3, 12))),
        ("tmux master", None),
        ("", None),
    ] {
        assert_eq!(parse_version(banner), expected, "banner: {banner}");
    }
}

// -- Environment ----------------------------------------------------------

#[test]
fn environment_check_grades_each_tool_state() {
    for (name, probe, expected) in [
        ("tmux", ToolProbe::default(), CheckStatus::Fail),
        ("tmux", tool("tmux 3.4"), CheckStatus::Ok),
        ("tmux", tool("tmux 1.6"), CheckStatus::Fail),
        (
            "tmux",
            ToolProbe {
                path: Some("/usr/bin/tmux".into()),
                version: None,
            },
            CheckStatus::Warn,
        ),
        ("git", ToolProbe::default(), CheckStatus::Fail),
        ("git", tool("git version 2.39.3"), CheckStatus::Ok),
        ("git", tool("git version 2.4.0"), CheckStatus::Fail),
    ] {
        let mut environment = healthy_environment();
        if name == "tmux" {
            environment.tmux = probe;
        } else {
            environment.git = probe;
        }
        let checks = check_environment(&environment);
        assert_eq!(
            named(&checks, name).status,
            expected,
            "{name} state should grade as {expected:?}"
        );
    }
}

#[test]
fn missing_tmux_remedy_names_the_install_command() {
    let checks = check_environment(&EnvironmentProbe {
        tmux: ToolProbe::default(),
        ..healthy_environment()
    });
    let check = named(&checks, "tmux");
    assert_eq!(check.status, CheckStatus::Fail);
    let remedy = check.remedy.as_deref().unwrap_or_default();
    assert!(
        remedy.contains("install tmux"),
        "the remedy should tell the user to install tmux; got: {remedy}"
    );
}

#[test]
fn outside_a_repository_the_environment_group_fails() {
    let checks = check_environment(&EnvironmentProbe {
        in_repo: false,
        ..healthy_environment()
    });
    let check = named(&checks, "git repository");
    assert_eq!(check.status, CheckStatus::Fail);
    assert!(check.remedy.is_some(), "a ✗ needs a remedy");
}

// -- CLIs -----------------------------------------------------------------

#[test]
fn no_resolving_cli_warns_and_names_the_launch_failure() {
    let checks = check_clis(&[]);
    let check = named(&checks, "detected CLIs");
    assert_eq!(
        check.status,
        CheckStatus::Warn,
        "an empty roster warns rather than fails — it only blocks a launch"
    );
    let remedy = check.remedy.as_deref().unwrap_or_default();
    assert!(
        remedy.contains("add-cli") || remedy.contains("[clis."),
        "the remedy should point at installing or registering a CLI; got: {remedy}"
    );
}

/// Spec scenario "Doctor flags an ambiguous shim" (`cli-provider`): one
/// row per entry, ✗ with the refusal and the fix when a launch would refuse.
#[test]
fn an_ambiguous_cli_entry_fails_and_an_unambiguous_one_passes() {
    let checks = check_cli_identities(&[
        CliIdentityProbe {
            id: "fast".into(),
            ambiguity: Some("[clis.fast] is ambiguous: /a vs /b".into()),
        },
        CliIdentityProbe {
            id: "sonnet".into(),
            ambiguity: None,
        },
    ]);
    let fast = named(&checks, "[clis.fast]");
    assert_eq!(fast.status, CheckStatus::Fail);
    assert!(fast.detail.contains("/a vs /b"), "{}", fast.detail);
    let remedy = fast.remedy.as_deref().unwrap_or_default();
    assert!(remedy.contains("rename the [clis.fast] key"), "{remedy}");
    assert!(remedy.contains("full path"), "{remedy}");
    assert_eq!(named(&checks, "[clis.sonnet]").status, CheckStatus::Ok);
}

/// `preflight-diagnostics` "Configured CLIs are checked on this machine":
/// a resolving CLI is ✓ with its path; an absent one is ⚠ naming the key, the
/// file and the remedies.
#[test]
fn configured_cli_rows_report_the_path_or_the_key_and_file() {
    let checks = check_configured_clis(&[
        ConfiguredCliProbe {
            id: "claude".into(),
            sources: vec![ConfiguredCliSource {
                key: "default_cli".into(),
                file: ".git-paw/config.toml".into(),
            }],
            resolved: Some("/usr/local/bin/claude".into()),
        },
        ConfiguredCliProbe {
            id: "claude-oss".into(),
            sources: vec![
                ConfiguredCliSource {
                    key: "default_cli".into(),
                    file: ".git-paw/config.toml".into(),
                },
                ConfiguredCliSource {
                    key: "[clis.claude-oss]".into(),
                    file: "/home/u/.config/git-paw/config.toml".into(),
                },
            ],
            resolved: None,
        },
    ]);

    let ok = named(&checks, "claude");
    assert_eq!(ok.status, CheckStatus::Ok);
    assert_eq!(ok.detail, "resolves to /usr/local/bin/claude");
    assert_eq!(ok.id, "clis.configured-claude");

    let absent = named(&checks, "claude-oss");
    assert_eq!(absent.status, CheckStatus::Warn);
    assert_eq!(
        absent.detail,
        "claude-oss (from default_cli in .git-paw/config.toml, [clis.claude-oss] in \
         /home/u/.config/git-paw/config.toml) does not resolve on this machine"
    );
    let remedy = absent.remedy.as_deref().unwrap_or_default();
    for part in ["install it", "[clis.claude-oss] command", "--cli"] {
        assert!(remedy.contains(part), "{part} missing from {remedy}");
    }
}

/// Ids that share a slug still get distinct row ids.
#[test]
fn configured_cli_ids_that_share_a_slug_get_distinct_row_ids() {
    let row = |id: &str| ConfiguredCliProbe {
        id: id.into(),
        sources: Vec::new(),
        resolved: Some("/bin/x".into()),
    };
    let checks = check_configured_clis(&[row("claude-oss"), row("claude_oss")]);
    let ids: Vec<&str> = checks.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(
        ids,
        ["clis.configured-claude-oss", "clis.configured-claude-oss-2"]
    );
}

#[test]
fn configured_cli_keys_cover_every_key_that_names_a_cli() {
    let config: PawConfig = r#"
version = 2
default_mode = "coordinated"
default_cli = "claude --model x"
default_spec_cli = "codex"

[orchestrator]
cli = "agy"

[presets.review]
branches = ["a"]
cli = "aider"

[profiles.fast]
kind = "worker"
description = "fast worker"
cli = "qwen"

[clis.mine]
command = "mine"
"#
    .parse()
    .expect("config parses");

    assert_eq!(
        configured_cli_keys(&config),
        [
            ("claude", "default_cli"),
            ("codex", "default_spec_cli"),
            ("agy", "[orchestrator].cli"),
            ("aider", "[presets.review].cli"),
            ("qwen", "[profiles.fast].cli"),
            ("mine", "[clis.mine]"),
        ]
        .map(|(id, key)| (id.to_string(), key.to_string()))
    );
}

#[test]
fn detected_clis_pass_and_are_listed() {
    let checks = check_clis(&[
        CliProbe {
            name: "claude".into(),
            custom: false,
        },
        CliProbe {
            name: "my-agent".into(),
            custom: true,
        },
    ]);
    let check = named(&checks, "detected CLIs");
    assert_eq!(check.status, CheckStatus::Ok);
    assert!(check.detail.contains("claude"), "detail: {}", check.detail);
    assert!(
        check.detail.contains("my-agent"),
        "detail: {}",
        check.detail
    );
}

// -- Config ---------------------------------------------------------------

#[test]
fn config_check_grades_presence_and_parseability() {
    let base = ConfigProbe {
        path: ".git-paw/config.toml".into(),
        present: true,
        parse_error: None,
        placement: WorktreePlacement::Child,
        ..ConfigProbe::default()
    };

    for (probe, expected) in [
        (base.clone(), CheckStatus::Ok),
        (
            ConfigProbe {
                present: false,
                ..base.clone()
            },
            CheckStatus::Warn,
        ),
        (
            ConfigProbe {
                parse_error: Some("expected `=`, found `:`".into()),
                ..base.clone()
            },
            CheckStatus::Fail,
        ),
    ] {
        let checks = check_config(&probe);
        assert_eq!(
            named(&checks, "config.toml").status,
            expected,
            "probe: {probe:?}"
        );
    }
}

#[test]
fn config_check_reports_the_resolved_worktree_placement() {
    for (placement, expected) in [
        (WorktreePlacement::Child, "child"),
        (WorktreePlacement::Sibling, "sibling"),
    ] {
        let checks = check_config(&ConfigProbe {
            path: ".git-paw/config.toml".into(),
            present: true,
            placement,
            ..ConfigProbe::default()
        });
        let check = named(&checks, "worktree placement");
        assert_eq!(check.status, CheckStatus::Ok);
        assert!(
            check.detail.contains(expected),
            "placement detail should name '{expected}'; got: {}",
            check.detail
        );
    }
}

/// preflight-diagnostics / Config check reports the schema version.
#[test]
fn config_check_grades_the_schema_version() {
    use crate::config::migrate::VersionError;
    for (version, version_error, expected, detail_has) in [
        (Some(1), None, CheckStatus::Ok, "version 1"),
        (None, None, CheckStatus::Ok, "implicit"),
        (
            None,
            Some(VersionError::Unsupported(2)),
            CheckStatus::Fail,
            "version 2",
        ),
        (
            None,
            Some(VersionError::Invalid("\"one\"".into())),
            CheckStatus::Fail,
            "\"one\"",
        ),
    ] {
        let checks = check_config(&ConfigProbe {
            path: ".git-paw/config.toml".into(),
            present: true,
            version,
            version_error: version_error.clone(),
            ..ConfigProbe::default()
        });
        let check = named(&checks, "schema version");
        assert_eq!(check.status, expected, "{version:?} / {version_error:?}");
        assert!(
            check.detail.contains(detail_has),
            "{version:?} / {version_error:?}: {}",
            check.detail
        );
        if let Some(VersionError::Unsupported(_)) = version_error {
            let remedy = check.remedy.as_deref().unwrap_or_default();
            assert!(remedy.contains("upgrade git-paw"), "remedy: {remedy}");
        }
    }
}

/// A [`ConfigFileProbe`] holding the shared validator's findings for `raw`.
fn config_file(kind: ConfigKind, path: &str, raw: &str) -> ConfigFileProbe {
    ConfigFileProbe {
        kind,
        path: path.into(),
        findings: crate::config::validate::validate_file(kind, std::path::Path::new(path), raw),
    }
}

/// preflight-diagnostics / Config check: unknown and deprecated fields warn,
/// named, with a pointer at `git paw config check` when there are several.
#[test]
fn config_warnings_name_each_field_and_point_at_config_check_when_several() {
    for (raw, named_in_detail, points_at_config_check) in [
        (
            "[broker]\nfrobnicate = 3\n",
            vec!["broker.frobnicate"],
            false,
        ),
        (
            "[supervisor.auto_approve]\nenabled = true\n",
            vec!["supervisor.auto_approve", "deprecated"],
            false,
        ),
        (
            "bogus = 1\n[supervisor.auto_approve]\nenabled = true\n",
            vec!["bogus", "supervisor.auto_approve"],
            true,
        ),
        // Scenario "Doctor flags a version-1 file".
        (
            "[supervisor]\nenabled = true\n",
            vec!["[supervisor] enabled", "default_mode"],
            false,
        ),
    ] {
        let checks = check_config(&ConfigProbe {
            path: ".git-paw/config.toml".into(),
            present: true,
            files: vec![config_file(ConfigKind::Repo, ".git-paw/config.toml", raw)],
            ..ConfigProbe::default()
        });
        let check = named(&checks, "config.toml fields");
        assert_eq!(check.status, CheckStatus::Warn, "{raw}");
        for needle in named_in_detail {
            assert!(
                check.detail.contains(needle),
                "{needle} in {}",
                check.detail
            );
        }
        let remedy = check.remedy.as_deref().unwrap_or_default();
        assert_eq!(
            remedy.contains("git paw config check"),
            points_at_config_check,
            "{raw}: {remedy}"
        );
        assert_eq!(
            remedy.contains("git paw config migrate"),
            raw.contains("[supervisor]\n"),
            "a version-1 key's remedy names the migrate command: {raw}: {remedy}"
        );
        assert_eq!(
            named(&checks, "config.toml").status,
            CheckStatus::Ok,
            "{raw}"
        );
    }
}

/// preflight-diagnostics / Config check: a broken global config is attributed
/// to the global file, not the repo file.
#[test]
fn a_broken_global_config_is_attributed_to_the_global_path() {
    let global = "/home/u/.config/git-paw/config.toml";
    let checks = check_config(&ConfigProbe {
        path: ".git-paw/config.toml".into(),
        present: true,
        parse_error: Some(format!("{global}: TOML parse error")),
        files: vec![
            config_file(ConfigKind::Global, global, "[broker\n"),
            config_file(ConfigKind::Repo, ".git-paw/config.toml", "mouse = true\n"),
        ],
        ..ConfigProbe::default()
    });
    let failing: Vec<_> = checks
        .iter()
        .filter(|c| c.status == CheckStatus::Fail)
        .collect();
    assert_eq!(failing.len(), 1, "{checks:#?}");
    assert!(failing[0].detail.contains(global), "{}", failing[0].detail);
    assert!(
        !failing[0].detail.contains(".git-paw/config.toml"),
        "{}",
        failing[0].detail
    );
    assert_eq!(named(&checks, "config.toml").status, CheckStatus::Ok);
}

/// A repo config the validator rejects is \u{2717} with the validator's message.
#[test]
fn a_repo_config_error_fails_with_the_validator_message() {
    let checks = check_config(&ConfigProbe {
        path: ".git-paw/config.toml".into(),
        present: true,
        parse_error: Some("load failed".into()),
        files: vec![config_file(
            ConfigKind::Repo,
            ".git-paw/config.toml",
            "[clis.x]\ncommand = \"x\"\napproval_args = { always = \"--yolo\" }\n",
        )],
        ..ConfigProbe::default()
    });
    let check = named(&checks, "config.toml");
    assert_eq!(check.status, CheckStatus::Fail);
    assert!(check.detail.contains("approval_args"), "{}", check.detail);
}

// -- Spec system ----------------------------------------------------------

#[test]
fn spec_system_check_grades_each_resolution_state() {
    let unconfigured = check_spec_system(&SpecSystemProbe::default());
    let check = named(&unconfigured, "spec system");
    assert_eq!(check.status, CheckStatus::Warn);
    let remedy = check.remedy.as_deref().unwrap_or_default();
    assert!(
        remedy.contains("[specs]") && remedy.contains("--specs-format"),
        "the remedy should offer both the config section and the flag; got: {remedy}"
    );

    let configured = check_spec_system(&SpecSystemProbe {
        resolved_type: Some("openspec".into()),
        spec_count: Some(12),
        scan_error: None,
    });
    let check = named(&configured, "spec system");
    assert_eq!(check.status, CheckStatus::Ok);
    assert!(
        check.detail.contains("openspec"),
        "detail: {}",
        check.detail
    );
    assert!(check.detail.contains("12"), "detail: {}", check.detail);

    let broken = check_spec_system(&SpecSystemProbe {
        resolved_type: Some("speckit".into()),
        spec_count: None,
        scan_error: Some("specs directory does not exist".into()),
    });
    assert_eq!(named(&broken, "spec system").status, CheckStatus::Warn);
}

#[test]
fn spec_cli_check_is_informational_without_a_configured_default_or_discovered_specs() {
    let no_default = check_spec_cli(&SpecCliProbe {
        configured_default_spec_cli: None,
        discovered_spec_count: 3,
        resolved_clis: vec!["claude".into()],
    });
    assert_eq!(no_default.status, CheckStatus::Ok);
    assert!(no_default.remedy.is_none());

    let no_specs = check_spec_cli(&SpecCliProbe {
        configured_default_spec_cli: Some("claude-oss".into()),
        discovered_spec_count: 0,
        resolved_clis: Vec::new(),
    });
    assert_eq!(no_specs.status, CheckStatus::Ok);
    assert!(no_specs.detail.contains("claude-oss"));
}

#[test]
fn spec_cli_check_passes_when_default_spec_cli_is_reachable() {
    // A spec without its own `paw_cli` resolves to `default_spec_cli`, so it
    // appears in `resolved_clis` whenever at least one spec relies on the
    // fallback — this is the common, healthy case.
    let check = check_spec_cli(&SpecCliProbe {
        configured_default_spec_cli: Some("claude-oss".into()),
        discovered_spec_count: 2,
        resolved_clis: vec!["claude-oss".into()],
    });
    assert_eq!(check.status, CheckStatus::Ok);
    assert!(check.remedy.is_none());
    assert!(check.detail.contains("claude-oss"));
}

#[test]
fn spec_cli_check_warns_when_default_spec_cli_is_never_reached() {
    // Every discovered spec pins its own `paw_cli` to something other than
    // `default_spec_cli` — the configured default is dead config (GP-10: this
    // is exactly the shape of the silent-divergence bug `--supervisor
    // --specs` used to hit).
    let check = check_spec_cli(&SpecCliProbe {
        configured_default_spec_cli: Some("claude-oss".into()),
        discovered_spec_count: 2,
        resolved_clis: vec!["claude".into()],
    });
    assert_eq!(check.status, CheckStatus::Warn);
    let remedy = check.remedy.as_deref().unwrap_or_default();
    assert!(!remedy.trim().is_empty());
    assert!(check.detail.contains("claude-oss"));
    assert!(check.detail.contains("claude"));
}

// -- Spec-workflow reachability (GP-30) -----------------------------------

/// The locations git-paw knows for `claude`'s `/opsx:apply` definitions, in the
/// `(present, committed)` state a test wants.
fn claude_opsx_locations(present: bool, committed: bool) -> Vec<WorkflowDefinitionProbe> {
    [
        ".claude/commands/opsx/apply.md",
        ".claude/skills/openspec-apply-change/SKILL.md",
    ]
    .iter()
    .map(|path| WorkflowDefinitionProbe {
        path: (*path).to_string(),
        present,
        committed,
    })
    .collect()
}

/// An `OpenSpec` probe whose only worker CLI is `claude` with the given
/// definition state.
fn openspec_workflow_probe(
    placement: WorktreePlacement,
    locations: Vec<WorkflowDefinitionProbe>,
) -> SpecWorkflowProbe {
    SpecWorkflowProbe {
        resolved_format: Some("openspec".into()),
        command: Some("/opsx:apply".into()),
        placement,
        clis: vec![WorkflowCliProbe {
            cli: "claude".into(),
            locations,
        }],
    }
}

#[test]
fn spec_workflow_check_warns_on_sibling_placement_with_an_uncommitted_definition() {
    // The GP-30 shape: the definitions exist at the root but are gitignored,
    // so a sibling worktree — populated from a commit — never carries them
    // and the agent silently invents its own workflow.
    let check = check_spec_workflow(&openspec_workflow_probe(
        WorktreePlacement::Sibling,
        claude_opsx_locations(true, false),
    ));

    assert_eq!(check.status, CheckStatus::Warn);
    assert!(check.detail.contains("/opsx:apply"), "{}", check.detail);
    assert!(
        check.detail.contains(".claude/commands/opsx/apply.md"),
        "the detail should name the locations checked: {}",
        check.detail
    );
    let remedy = check.remedy.as_deref().unwrap_or_default();
    assert!(remedy.contains("commit"), "{remedy}");
    assert!(
        remedy.contains("worktree_placement = \"child\""),
        "{remedy}"
    );
}

#[test]
fn spec_workflow_check_warns_on_sibling_placement_with_no_definition_at_all() {
    // Nothing at the root and nothing committed: the sibling worktree has no
    // way to reach the command, and both remedies still apply.
    let check = check_spec_workflow(&openspec_workflow_probe(
        WorktreePlacement::Sibling,
        claude_opsx_locations(false, false),
    ));

    assert_eq!(check.status, CheckStatus::Warn);
    assert!(
        check.detail.contains(".claude/commands/opsx/apply.md"),
        "the detail should name the locations checked: {}",
        check.detail
    );
    let remedy = check.remedy.as_deref().unwrap_or_default();
    assert!(
        remedy.contains("commit") && remedy.contains("worktree_placement = \"child\""),
        "{remedy}"
    );
}

#[test]
fn a_staged_but_uncommitted_definition_does_not_reach_a_sibling_worktree() {
    // `git worktree add` populates from a commit, so a definition that is
    // only staged (present, not committed) does not travel — the same
    // verdict as an ignored one.
    let check = check_spec_workflow(&openspec_workflow_probe(
        WorktreePlacement::Sibling,
        claude_opsx_locations(true, false),
    ));

    assert_eq!(check.status, CheckStatus::Warn);
}

#[test]
fn spec_workflow_check_passes_on_child_placement_with_a_root_definition() {
    // A child worktree sits under the repository root, so the CLI's ancestor
    // search still finds an uncommitted definition there.
    let check = check_spec_workflow(&openspec_workflow_probe(
        WorktreePlacement::Child,
        claude_opsx_locations(true, false),
    ));

    assert_eq!(check.status, CheckStatus::Ok);
    assert!(check.remedy.is_none());
}

#[test]
fn spec_workflow_check_passes_when_the_definition_is_committed() {
    // Committed means every new worktree checks it out, whatever the
    // placement.
    let check = check_spec_workflow(&openspec_workflow_probe(
        WorktreePlacement::Sibling,
        claude_opsx_locations(true, true),
    ));

    assert_eq!(check.status, CheckStatus::Ok);
    assert!(check.remedy.is_none());
    assert!(
        check
            .detail
            .contains("is reachable from every worktree for claude"),
        "{}",
        check.detail
    );
}

#[test]
fn spec_workflow_check_warns_when_no_definition_exists_anywhere() {
    let check = check_spec_workflow(&openspec_workflow_probe(
        WorktreePlacement::Child,
        claude_opsx_locations(false, false),
    ));

    assert_eq!(check.status, CheckStatus::Warn);
    assert!(
        check
            .detail
            .contains(".claude/skills/openspec-apply-change/SKILL.md"),
        "the detail should name the locations checked: {}",
        check.detail
    );
    let remedy = check.remedy.as_deref().unwrap_or_default();
    assert!(
        !remedy.contains("worktree_placement = \"child\""),
        "placement is already child — the remedy must not tell the user to set it: {remedy}"
    );
    assert!(
        remedy.contains("install") && remedy.contains("commit"),
        "{remedy}"
    );
}

#[test]
fn spec_workflow_check_is_not_applicable_for_a_format_without_a_workflow_command() {
    // Markdown, Spec Kit and Superpowers embed the assignment in the sidecar
    // instead of naming a command, so there is nothing to reach.
    for format in ["markdown", "speckit", "superpowers"] {
        let check = check_spec_workflow(&SpecWorkflowProbe {
            resolved_format: Some(format.into()),
            command: None,
            placement: WorktreePlacement::Sibling,
            clis: Vec::new(),
        });
        assert_eq!(check.status, CheckStatus::Ok, "{format}");
        assert!(
            check.detail.contains("no workflow entry point"),
            "{}",
            check.detail
        );
    }
}

#[test]
fn spec_workflow_check_is_not_applicable_without_a_resolved_worker_cli() {
    // No specs discovered → no CLI resolves → nothing to check.
    let check = check_spec_workflow(&SpecWorkflowProbe {
        resolved_format: Some("openspec".into()),
        command: Some("/opsx:apply".into()),
        placement: WorktreePlacement::Sibling,
        clis: Vec::new(),
    });

    assert_eq!(check.status, CheckStatus::Ok);
    assert!(
        check.detail.contains("no spec-driven worker CLI"),
        "{}",
        check.detail
    );
}

#[test]
fn spec_workflow_check_warns_naming_only_the_unreachable_cli() {
    // A mixed repository: one spec pins a second CLI whose definition is not
    // committed. Only that CLI is named; the reachable one passes silently.
    let check = check_spec_workflow(&SpecWorkflowProbe {
        resolved_format: Some("openspec".into()),
        command: Some("/opsx:apply".into()),
        placement: WorktreePlacement::Sibling,
        clis: vec![
            WorkflowCliProbe {
                cli: "claude".into(),
                locations: claude_opsx_locations(true, true),
            },
            WorkflowCliProbe {
                cli: "other-cli".into(),
                locations: vec![WorkflowDefinitionProbe {
                    path: ".other/commands/opsx/apply.md".into(),
                    present: true,
                    committed: false,
                }],
            },
        ],
    });

    assert_eq!(check.status, CheckStatus::Warn);
    assert!(check.detail.contains("other-cli"), "{}", check.detail);
    assert!(
        check.detail.contains(".other/commands/opsx/apply.md"),
        "{}",
        check.detail
    );
    assert!(
        !check.detail.contains("claude"),
        "a reachable CLI must not be named as unreachable: {}",
        check.detail
    );
}

#[test]
fn spec_workflow_check_warns_on_an_unknown_cli() {
    // git-paw does not know where this CLI keeps command definitions, so it
    // invents no path, but it does not show the row as passing either.
    let check = check_spec_workflow(&SpecWorkflowProbe {
        resolved_format: Some("openspec".into()),
        command: Some("/opsx:apply".into()),
        placement: WorktreePlacement::Sibling,
        clis: vec![WorkflowCliProbe {
            cli: "mystery-cli".into(),
            locations: Vec::new(),
        }],
    });

    assert_eq!(check.status, CheckStatus::Warn);
    assert!(
        check
            .remedy
            .as_deref()
            .is_some_and(|r| r.contains("[worktree.env] copy")),
        "the remedy should name [worktree.env] copy: {:?}",
        check.remedy
    );
    assert!(
        check.detail.contains("could not be verified") && check.detail.contains("mystery-cli"),
        "{}",
        check.detail
    );
}

#[test]
fn a_reachable_and_an_unknown_cli_each_scope_the_detail_to_themselves() {
    // "reachable from every worktree" next to "could not be verified" reads
    // as a contradiction unless the first clause names who it covers.
    let check = check_spec_workflow(&SpecWorkflowProbe {
        resolved_format: Some("openspec".into()),
        command: Some("/opsx:apply".into()),
        placement: WorktreePlacement::Sibling,
        clis: vec![
            WorkflowCliProbe {
                cli: "claude".into(),
                locations: claude_opsx_locations(true, true),
            },
            WorkflowCliProbe {
                cli: "mystery-cli".into(),
                locations: Vec::new(),
            },
        ],
    });

    assert_eq!(check.status, CheckStatus::Warn);
    assert!(
        check
            .detail
            .contains("is reachable from every worktree for claude"),
        "the reachability claim must name the CLI it covers: {}",
        check.detail
    );
    assert!(
        check
            .detail
            .contains("could not be verified for mystery-cli"),
        "{}",
        check.detail
    );
}

#[test]
fn spec_workflow_check_is_never_a_failure() {
    for probe in [
        openspec_workflow_probe(
            WorktreePlacement::Sibling,
            claude_opsx_locations(false, false),
        ),
        openspec_workflow_probe(
            WorktreePlacement::Sibling,
            claude_opsx_locations(true, false),
        ),
        SpecWorkflowProbe::default(),
    ] {
        assert_ne!(
            check_spec_workflow(&probe).status,
            CheckStatus::Fail,
            "an unreachable workflow degrades a launch, it never blocks one"
        );
    }
}

#[test]
fn only_the_openspec_format_instructs_a_workflow_command() {
    // OVERRIDE (launch-prompt-entry-point): this used to pin the probe
    // against the OpenSpec PROSE template, which embedded the command. The
    // command now lives in that backend's entry-point template, which the
    // launch submits as its own composer line — so the prose is pinned free
    // of it and the entry-point template is what the probe must mirror.
    use crate::specs::SpecBackendKind;
    let openspec_prompt = include_str!("../assets/boot-task-prompts/openspec.md");
    assert!(
        !openspec_prompt.contains("/opsx:apply"),
        "the OpenSpec prose must not embed the command; it is the declared entry point"
    );
    assert!(
        include_str!("../assets/boot-task-prompts/openspec.entry.md").contains("/opsx:apply"),
        "the entry-point template is the single source of the command the check names"
    );
    assert_eq!(
        instructed_workflow_command(SpecBackendKind::OpenSpec),
        Some("/opsx:apply")
    );
    for kind in [
        SpecBackendKind::Markdown,
        SpecBackendKind::SpecKit,
        SpecBackendKind::Superpowers,
    ] {
        assert_eq!(instructed_workflow_command(kind), None, "{kind:?}");
    }
}

// -- Bundled scripts ------------------------------------------------------

/// A probe with every kind of bundled-scripts finding: a stale root skill, a
/// missing helper and no Python 3.
fn failing_bundled_scripts() -> BundledScriptsProbe {
    let mut package = package_with(ScriptProbe {
        present: false,
        executable: false,
        matches_embedded: false,
        ..healthy_script()
    });
    package.stale = vec![".git-paw/skills/orchestrator/SKILL.md".into()];
    BundledScriptsProbe {
        python3: None,
        ..initialised(vec![package], Vec::new())
    }
}

fn healthy_script() -> ScriptProbe {
    ScriptProbe {
        name: "sweep.sh",
        path: ".git-paw/skills/orchestrator/scripts/sweep.sh".into(),
        present: true,
        executable: true,
        matches_embedded: true,
    }
}

fn package_with(script: ScriptProbe) -> PackageProbe {
    PackageProbe {
        name: "orchestrator",
        skill_md_present: true,
        stale: Vec::new(),
        scripts: vec![script],
    }
}

fn initialised(
    packages: Vec<PackageProbe>,
    compatibility: Vec<ScriptProbe>,
) -> BundledScriptsProbe {
    BundledScriptsProbe {
        initialised: true,
        packages,
        compatibility,
        python3: Some("Python 3.12.4 (python3)".into()),
        staleness_not_evaluated: false,
    }
}

// Scenarios: A bundled script is missing / A bundled script is stale.
#[test]
fn bundled_script_check_grades_each_on_disk_state() {
    let healthy = healthy_script();
    for (probe, expected) in [
        (healthy.clone(), CheckStatus::Ok),
        (
            ScriptProbe {
                present: false,
                executable: false,
                matches_embedded: false,
                ..healthy.clone()
            },
            CheckStatus::Fail,
        ),
        (
            ScriptProbe {
                executable: false,
                ..healthy.clone()
            },
            CheckStatus::Fail,
        ),
        (
            ScriptProbe {
                matches_embedded: false,
                ..healthy.clone()
            },
            CheckStatus::Warn,
        ),
    ] {
        let checks =
            check_bundled_scripts(&initialised(vec![package_with(probe.clone())], Vec::new()));
        let check = named(&checks, "sweep.sh");
        assert_eq!(check.status, expected, "probe: {probe:?}");
        if expected != CheckStatus::Ok {
            assert!(check.detail.contains(&probe.path), "{check:?}");
            let remedy = check.remedy.as_deref().unwrap_or_default();
            assert!(
                remedy.contains("git paw init"),
                "the remedy should point at `git paw init`; got: {remedy}"
            );
        }
    }
}

// Scenario: A package's SKILL.md is missing.
#[test]
fn a_missing_package_skill_md_fails_naming_the_package() {
    let mut package = package_with(healthy_script());
    package.name = "coordination";
    package.skill_md_present = false;
    let checks = check_bundled_scripts(&initialised(vec![package], Vec::new()));
    let check = named(&checks, "coordination");
    assert_eq!(check.status, CheckStatus::Fail);
    assert!(
        check
            .detail
            .contains(".git-paw/skills/coordination/SKILL.md")
    );
    assert!(
        check
            .remedy
            .as_deref()
            .unwrap_or_default()
            .contains("git paw init")
    );
}

// Scenario: A missing compatibility copy is a warning.
#[test]
fn a_missing_compatibility_copy_is_a_warning() {
    let compat = ScriptProbe {
        name: "broker.sh",
        path: ".git-paw/scripts/broker.sh".into(),
        present: false,
        executable: false,
        matches_embedded: false,
    };
    let checks = check_bundled_scripts(&initialised(
        vec![package_with(healthy_script())],
        vec![compat],
    ));
    let check = named(&checks, "broker.sh (compatibility copy)");
    assert_eq!(check.status, CheckStatus::Warn);
    assert!(
        checks.iter().all(|c| c.status != CheckStatus::Fail),
        "{checks:?}"
    );
}

// Scenario: A root skill rendered before a config change is stale.
#[test]
fn a_stale_rendered_root_skill_warns_naming_start_or_init() {
    let mut package = package_with(healthy_script());
    package.stale = vec![".git-paw/skills/orchestrator/SKILL.md".into()];
    let checks = check_bundled_scripts(&initialised(vec![package], Vec::new()));
    let check = named(&checks, "orchestrator");
    assert_eq!(check.status, CheckStatus::Warn);
    assert!(check.detail.contains("stale"), "{check:?}");
    let remedy = check.remedy.as_deref().unwrap_or_default();
    assert!(
        remedy.contains("git paw start") && remedy.contains("git paw init"),
        "{remedy}"
    );
}

// Scenario: An uninitialised repository is reported once (PK-07).
#[test]
fn an_uninitialised_repository_is_reported_once() {
    let mut probe = initialised(
        vec![PackageProbe {
            skill_md_present: false,
            ..package_with(ScriptProbe {
                present: false,
                ..healthy_script()
            })
        }],
        Vec::new(),
    );
    probe.initialised = false;
    let checks = check_bundled_scripts(&probe);
    let lines: Vec<&CheckResult> = checks.iter().filter(|c| c.name != "python3").collect();
    assert_eq!(lines.len(), 1, "{checks:?}");
    assert_eq!(lines[0].status, CheckStatus::Warn);
    assert!(
        lines[0].detail.contains("not initialised"),
        "{:?}",
        lines[0]
    );
    assert!(
        lines[0]
            .remedy
            .as_deref()
            .unwrap_or_default()
            .contains("git paw init")
    );
    assert!(checks.iter().all(|c| c.status != CheckStatus::Fail));
    assert!(
        checks.iter().any(|c| c.name == "python3"),
        "the python3 line is kept"
    );
}

#[test]
fn missing_python3_warns_rather_than_fails() {
    let checks = check_bundled_scripts(&BundledScriptsProbe {
        python3: None,
        ..BundledScriptsProbe::default()
    });
    let check = named(&checks, "python3");
    assert_eq!(
        check.status,
        CheckStatus::Warn,
        "core start/add/remove needs no Python, so a missing interpreter is ⚠ not ✗"
    );
    let remedy = check.remedy.as_deref().unwrap_or_default();
    assert!(
        remedy.contains("Python 3"),
        "the remedy should say to install Python 3; got: {remedy}"
    );
}

#[test]
fn present_python3_passes() {
    let checks = check_bundled_scripts(&BundledScriptsProbe {
        python3: Some("Python 3.12.4 (python3)".into()),
        ..BundledScriptsProbe::default()
    });
    assert_eq!(named(&checks, "python3").status, CheckStatus::Ok);
}

// -- Broker ---------------------------------------------------------------

#[test]
fn broker_check_grades_each_port_state() {
    for (state, expected) in [
        (PortState::Free, CheckStatus::Ok),
        (PortState::LiveBroker, CheckStatus::Ok),
        (PortState::OtherRepo, CheckStatus::Warn),
        (PortState::Foreign, CheckStatus::Warn),
        (PortState::Unknown, CheckStatus::Warn),
    ] {
        let checks = check_broker(&BrokerProbe {
            enabled: true,
            bind: "127.0.0.1".into(),
            port: 9119,
            port_source: crate::config::PortSource::Pinned,
            port_state: state,
        });
        assert_eq!(
            named(&checks, "broker").status,
            expected,
            "state: {state:?}"
        );
    }
}

/// `preflight-diagnostics` "Broker check reports how the port was chosen":
/// the row names the probed port and whether it is pinned, recorded by the
/// session or derived.
#[test]
fn broker_check_names_the_port_and_its_source() {
    use crate::config::PortSource;
    for (source, word) in [
        (PortSource::Pinned, "pinned"),
        (PortSource::Session, "session"),
        (PortSource::Derived, "derived"),
    ] {
        let checks = check_broker(&BrokerProbe {
            enabled: true,
            bind: "127.0.0.1".into(),
            port: 9321,
            port_source: source,
            port_state: PortState::Free,
        });
        let detail = &named(&checks, "broker").detail;
        assert!(
            detail.contains(&format!("127.0.0.1:9321 ({word} port)")),
            "{detail}"
        );
    }
}

/// A held derived port is not a clash that refuses `start`: the remedy says
/// the launch steps past it.
#[test]
fn a_held_derived_port_says_start_steps_past_it() {
    for state in [PortState::OtherRepo, PortState::Foreign] {
        let checks = check_broker(&BrokerProbe {
            enabled: true,
            bind: "127.0.0.1".into(),
            port: 9321,
            port_source: crate::config::PortSource::Derived,
            port_state: state,
        });
        let remedy = named(&checks, "broker").remedy.clone().unwrap_or_default();
        assert!(
            remedy.contains("steps to the next free port"),
            "{state:?}: {remedy}"
        );
    }
}

#[test]
fn another_repositorys_broker_is_distinguished_from_a_foreign_service() {
    let probe_for = |state| {
        check_broker(&BrokerProbe {
            enabled: true,
            bind: "127.0.0.1".into(),
            port: 9119,
            port_source: crate::config::PortSource::Pinned,
            port_state: state,
        })
    };

    let other_repo = probe_for(PortState::OtherRepo);
    let other_repo = named(&other_repo, "broker");
    assert!(
        other_repo.detail.contains("another repository"),
        "the detail must name the real cause; got: {}",
        other_repo.detail
    );
    assert!(
        other_repo
            .remedy
            .as_deref()
            .is_some_and(|r| r.contains("[broker] port")),
        "the remedy must be the config fix; got: {:?}",
        other_repo.remedy
    );

    // A non-git-paw service on the port has a different cause and a
    // different fix, so the two verdicts must not collapse into one.
    let foreign = probe_for(PortState::Foreign);
    let foreign = named(&foreign, "broker");
    assert_ne!(foreign.detail, other_repo.detail);
    assert!(
        !foreign.detail.contains("another repository"),
        "a foreign service is not another repository's broker; got: {}",
        foreign.detail
    );
}

#[test]
fn disabled_broker_is_an_informational_pass() {
    let checks = check_broker(&BrokerProbe {
        enabled: false,
        ..BrokerProbe::default()
    });
    let check = named(&checks, "broker");
    assert_eq!(check.status, CheckStatus::Ok);
    assert!(
        check.detail.contains("manual"),
        "the detail should note the pure-manual baseline; got: {}",
        check.detail
    );
}

// -- Supervisor -----------------------------------------------------------

#[test]
fn missing_gate_binary_fails_with_a_remedy() {
    let checks = check_supervisor(&SupervisorProbe {
        enabled: true,
        gates: vec![GateCommandProbe {
            label: "test_command",
            command: "nope check".into(),
            binary: "nope".into(),
            on_path: false,
        }],
        sweep_installed: true,
        unenforceable_cost_cap: false,
    });
    let check = named(&checks, "test_command");
    assert_eq!(check.status, CheckStatus::Fail);
    assert_eq!(check.group, GROUP_COORDINATION);
    let remedy = check.remedy.as_deref().unwrap_or_default();
    assert!(
        remedy.contains("nope"),
        "the remedy should name the missing binary; got: {remedy}"
    );
    assert!(
        remedy.contains("[orchestrator.gates] test_command"),
        "the remedy names the gate's version-2 key; got: {remedy}"
    );
}

/// Scenario "Supervisor disabled": bare by default, in either spelling, is
/// an informational pass.
#[test]
fn a_bare_default_is_an_informational_pass_in_either_spelling() {
    let repo = tempfile::TempDir::new().unwrap();
    for raw in [
        "default_mode = \"bare\"\n",
        "[supervisor]\nenabled = false\n",
    ] {
        let config: PawConfig = raw.parse().unwrap();
        let checks = check_supervisor(&probe_supervisor(&config, repo.path()));
        let check = named(&checks, "coordinated mode");
        assert_eq!(check.status, CheckStatus::Ok, "{raw}");
        assert_eq!(check.group, GROUP_COORDINATION, "{raw}");
    }
}

/// Scenario "Check ids carry the new group name".
#[test]
fn coordination_check_ids_never_say_supervisor() {
    let checks = check_supervisor(&SupervisorProbe {
        enabled: true,
        gates: vec![GateCommandProbe {
            label: "lint_command",
            command: "nope".into(),
            binary: "nope".into(),
            on_path: false,
        }],
        sweep_installed: false,
        unenforceable_cost_cap: true,
    });
    for check in &checks {
        let id = &check.id;
        assert!(id.starts_with("coordination."), "{id}");
        assert!(
            !check.group.to_lowercase().contains("supervisor"),
            "{check:?}"
        );
    }
}

/// Scenario "Doctor warns about a cost cap no worker CLI can satisfy", from
/// the config: a Claude fleet reports no cost.
#[test]
fn the_probe_flags_a_cost_cap_over_a_claude_fleet() {
    let repo = tempfile::tempdir().unwrap();
    let probe = |src: &str| {
        let config: crate::config::PawConfig =
            crate::config::wire::test_support::parse_config(src).unwrap();
        probe_supervisor(&config, repo.path()).unenforceable_cost_cap
    };
    assert!(probe(
        "default_cli = \"claude\"\n[supervisor]\nenabled = true\nbudget_max_cost = 25.0\n"
    ));
    assert!(!probe(
        "default_cli = \"claude\"\n[supervisor]\nenabled = true\nbudget_max_tokens = 1000\n"
    ));
}

/// Scenario "No worker CLI configured raises no cost-cap warning".
#[test]
fn no_worker_cli_configured_raises_no_cost_cap_warning() {
    let repo = tempfile::tempdir().unwrap();
    let config: crate::config::PawConfig = crate::config::wire::test_support::parse_config(
        "[supervisor]\nenabled = true\nbudget_max_cost = 25.0\n",
    )
    .unwrap();
    let probe = probe_supervisor(&config, repo.path());
    assert!(!probe.unenforceable_cost_cap);
    assert!(
        check_supervisor(&probe)
            .iter()
            .all(|c| c.name != "budget_max_cost"),
        "no budget_max_cost check without a configured worker CLI"
    );
}

/// Scenario "Doctor warns about a cost cap no worker CLI can satisfy".
#[test]
fn a_cost_cap_no_worker_cli_reports_is_a_warning_not_a_failure() {
    let probe = SupervisorProbe {
        enabled: true,
        gates: Vec::new(),
        sweep_installed: true,
        unenforceable_cost_cap: true,
    };
    let checks = check_supervisor(&probe);
    let check = named(&checks, "budget_max_cost");
    assert_eq!(check.status, CheckStatus::Warn);
    assert!(check.detail.contains("reports cost"), "{}", check.detail);

    let fine = check_supervisor(&SupervisorProbe {
        unenforceable_cost_cap: false,
        ..probe
    });
    assert!(fine.iter().all(|c| c.name != "budget_max_cost"));
}

#[test]
fn disabled_supervisor_is_an_informational_pass() {
    let checks = check_supervisor(&SupervisorProbe::default());
    assert_eq!(named(&checks, "coordinated mode").status, CheckStatus::Ok);
}

#[test]
fn missing_sweep_script_fails_the_supervisor_group() {
    let checks = check_supervisor(&SupervisorProbe {
        enabled: true,
        gates: Vec::new(),
        sweep_installed: false,
        unenforceable_cost_cap: false,
    });
    let check = named(&checks, "sweep.sh");
    assert_eq!(check.status, CheckStatus::Fail);
    assert!(
        check
            .remedy
            .as_deref()
            .unwrap_or_default()
            .contains("git paw init"),
        "remedy: {:?}",
        check.remedy
    );
}

#[test]
fn supervisor_check_reports_only_the_configured_stack_verbs() {
    // Export-agnosticism (design D7): the verbs probed come from the resolved
    // stack preset, so a Node project's report names `npm` — never git-paw's
    // own cargo/just toolchain.
    let checks = check_supervisor(&SupervisorProbe {
        enabled: true,
        gates: vec![
            GateCommandProbe {
                label: "test_command",
                command: "npm test".into(),
                binary: "npm".into(),
                on_path: true,
            },
            GateCommandProbe {
                label: "lint_command",
                command: "npm run lint".into(),
                binary: "npm".into(),
                on_path: true,
            },
        ],
        sweep_installed: true,
        unenforceable_cost_cap: false,
    });

    let rendered = render_human(&checks);
    assert!(rendered.contains("npm"), "rendered: {rendered}");
    for baked_in in ["cargo", "just ", "mdbook", "openspec"] {
        assert!(
            !rendered.contains(baked_in),
            "the supervisor check must not hard-code git-paw's '{baked_in}' toolchain; \
             rendered: {rendered}"
        );
    }
}

// -- Hygiene --------------------------------------------------------------

#[test]
fn missing_gitignore_entry_warns_and_names_the_entry() {
    let checks = check_hygiene(
        &HygieneProbe {
            missing_gitignore_entries: vec![".git-paw/worktrees/".into()],
            ..HygieneProbe::default()
        },
        0,
    );
    let check = named(&checks, ".gitignore");
    assert_eq!(check.status, CheckStatus::Warn);
    assert!(
        check.detail.contains(".git-paw/worktrees/"),
        "detail: {}",
        check.detail
    );
    assert!(check.remedy.is_some(), "a ⚠ needs a remedy");
}

/// One drift of every kind, for the remedy-contract test and the Session
/// group tests.
fn every_drift() -> Vec<crate::session::reconcile::Drift> {
    use crate::session::SessionStatus;
    use crate::session::reconcile::Drift;
    // No wildcard arm, so a new variant breaks the build here; add it to the
    // list below too, or it escapes the remedy test.
    fn every_variant_listed(drift: &Drift) {
        match drift {
            Drift::NewerSchema { .. }
            | Drift::SessionGone { .. }
            | Drift::AgentsExited { .. }
            | Drift::WorktreeMissing { .. }
            | Drift::RegistrationStale { .. }
            | Drift::SurfaceMissing { .. }
            | Drift::UntrackedWorktree { .. }
            | Drift::BrokerUnreachable { .. }
            | Drift::BrokerForeign { .. }
            | Drift::DiscoveryStale { .. }
            | Drift::TempLeftover { .. } => {}
        }
    }
    let drifts = vec![
        Drift::NewerSchema { declared: 2 },
        Drift::SessionGone {
            session: "paw-demo".into(),
            status: SessionStatus::Active,
        },
        Drift::AgentsExited {
            session: "paw-demo".into(),
        },
        Drift::WorktreeMissing {
            branch: "feat/x".into(),
            path: "/repo/.git-paw/worktrees/x".into(),
            session_gone: true,
        },
        Drift::RegistrationStale {
            path: "/repo/.git-paw/worktrees/x".into(),
        },
        Drift::SurfaceMissing {
            branch: "feat/b".into(),
            path: "/repo/.git-paw/worktrees/b".into(),
        },
        Drift::UntrackedWorktree {
            path: "/repo/.git-paw/worktrees/stray".into(),
        },
        Drift::BrokerUnreachable {
            url: "http://127.0.0.1:9119".into(),
        },
        Drift::BrokerForeign {
            url: "http://127.0.0.1:9119".into(),
            repo_root: Some("/elsewhere".into()),
        },
        Drift::DiscoveryStale {
            reason: "the discovery file is missing".into(),
        },
        Drift::TempLeftover {
            path: "/s/paw-demo.json.1.0.tmp".into(),
        },
    ];
    drifts.iter().for_each(every_variant_listed);
    drifts
}

fn reconciled(drifts: Vec<crate::session::reconcile::Drift>) -> Vec<CheckResult> {
    check_session(&SessionProbe::Reconciled {
        session: "paw-demo".into(),
        drifts,
        unobserved: Vec::new(),
    })
}

fn session_check_by_id<'a>(checks: &'a [CheckResult], id: &str) -> &'a CheckResult {
    checks
        .iter()
        .find(|c| c.id == id)
        .unwrap_or_else(|| panic!("no check {id} in {checks:?}"))
}

#[test]
fn gone_session_warns_in_the_session_group_with_recovery_remedies() {
    use crate::session::SessionStatus;
    use crate::session::reconcile::Drift;
    let checks = reconciled(vec![Drift::SessionGone {
        session: "paw-demo".into(),
        status: SessionStatus::Active,
    }]);
    let check = session_check_by_id(&checks, "session.gone");
    assert_eq!(
        (check.group, check.status),
        (GROUP_SESSION, CheckStatus::Warn)
    );
    let remedy = check.remedy.as_deref().unwrap_or_default();
    for needle in [
        "git paw doctor --fix",
        "git paw start",
        "git paw purge --stale",
    ] {
        assert!(remedy.contains(needle), "remedy lacks {needle}: {remedy}");
    }
    assert!(
        check_hygiene(&HygieneProbe::default(), 0)
            .iter()
            .all(|c| !c.name.contains("session")),
        "Hygiene no longer reports session state"
    );
}

/// Remedies are start and stop, never gone or `purge --stale`.
#[test]
fn exited_agents_warn_with_the_start_and_stop_remedies() {
    use crate::session::reconcile::Drift;
    let checks = reconciled(vec![Drift::AgentsExited {
        session: "paw-demo".into(),
    }]);
    let check = session_check_by_id(&checks, "session.agents-exited");
    assert_eq!(check.status, CheckStatus::Warn);
    let detail = check.detail.as_str();
    assert!(detail.contains("paw-demo"), "detail: {detail}");
    assert!(detail.contains("agent panes exited"), "detail: {detail}");
    assert!(!detail.contains("gone"), "detail: {detail}");
    let remedy = check.remedy.as_deref().unwrap_or_default();
    assert!(remedy.contains("git paw start"), "remedy: {remedy}");
    assert!(remedy.contains("git paw stop"), "remedy: {remedy}");
    assert!(!remedy.contains("purge --stale"), "remedy: {remedy}");
    assert_eq!(
        session_check_by_id(&checks, "session.gone").status,
        CheckStatus::Ok,
        "an exited-agents session is not reported gone"
    );
}

#[test]
fn missing_worktree_names_the_branch_and_path_with_a_liveness_aware_remedy() {
    use crate::session::reconcile::Drift;
    for (session_gone, remedy_needle) in [(true, "git paw doctor --fix"), (false, "git paw stop")] {
        let checks = reconciled(vec![Drift::WorktreeMissing {
            branch: "feat/x".into(),
            path: "/repo/.git-paw/worktrees/x".into(),
            session_gone,
        }]);
        let check = session_check_by_id(&checks, "session.worktree-missing");
        assert_eq!(check.status, CheckStatus::Warn);
        assert!(check.detail.contains("feat/x"), "detail: {}", check.detail);
        assert!(
            check.detail.contains("/repo/.git-paw/worktrees/x"),
            "detail: {}",
            check.detail
        );
        let remedy = check.remedy.as_deref().unwrap_or_default();
        assert!(
            remedy.contains(remedy_needle),
            "gone={session_gone}: {remedy}"
        );
        assert!(
            remedy.contains("doctor --fix"),
            "gone={session_gone}: {remedy}"
        );
    }
}

#[test]
fn foreign_broker_and_newer_schema_fail_every_other_drift_warns() {
    let checks = reconciled(every_drift());
    for check in &checks {
        assert_eq!(check.group, GROUP_SESSION, "{check:?}");
        let expected =
            if ["session.broker-foreign", "session.newer-schema"].contains(&check.id.as_str()) {
                CheckStatus::Fail
            } else {
                CheckStatus::Warn
            };
        assert_eq!(check.status, expected, "{check:?}");
    }
    let foreign = session_check_by_id(&checks, "session.broker-foreign");
    assert!(
        foreign
            .remedy
            .as_deref()
            .unwrap_or_default()
            .contains("[broker] port"),
        "{foreign:?}"
    );
    assert_ne!(exit_code(&checks), 0, "a ✗ Session check exits non-zero");
}

#[test]
fn session_group_lists_every_kind_and_one_ok_without_a_session() {
    use crate::session::reconcile::DriftKind;
    let clean = reconciled(Vec::new());
    assert_eq!(clean.len(), DriftKind::ALL.len());
    for (check, kind) in clean.iter().zip(DriftKind::ALL) {
        assert_eq!(check.id, format!("session.{}", kind.slug()));
        assert_eq!(check.status, CheckStatus::Ok, "{check:?}");
    }

    let none = check_session(&SessionProbe::NoSession);
    assert_eq!(none.len(), 1);
    assert_eq!(none[0].status, CheckStatus::Ok);
    assert!(none[0].detail.contains("no session"), "{:?}", none[0]);
}

#[test]
fn repairs_render_as_fixed_skipped_and_failed_lines() {
    let report = |outcome, action: &str| RepairReport {
        id: "session.gone".into(),
        action: action.into(),
        target: "paw-demo".into(),
        outcome,
        detail: "why".into(),
    };
    let rendered = render_repairs(&[
        report(RepairOutcome::Applied, "mark-stopped"),
        report(RepairOutcome::Skipped, "prune-registrations"),
        report(RepairOutcome::Failed, "rewrite-discovery"),
    ]);
    for line in [
        "fixed: mark-stopped paw-demo",
        "skipped: prune-registrations paw-demo",
        "failed: rewrite-discovery paw-demo",
    ] {
        assert!(rendered.contains(line), "missing {line:?} in {rendered}");
    }
}

/// preflight-diagnostics scenario "An out-of-date pointer section warns".
#[test]
fn an_out_of_date_orchestrator_pointer_warns_with_the_init_remedy() {
    let checks = check_hygiene(
        &HygieneProbe {
            stale_orchestrator_pointer: true,
            ..HygieneProbe::default()
        },
        0,
    );
    let check = named(&checks, "orchestrator pointer");
    assert_eq!(check.status, CheckStatus::Warn);
    assert!(
        check
            .remedy
            .as_deref()
            .is_some_and(|r| r.contains("git paw init")),
        "remedy: {:?}",
        check.remedy
    );
}

#[test]
fn a_clean_repository_passes_every_hygiene_check() {
    for check in check_hygiene(
        &HygieneProbe {
            tracked_generated: Some(Vec::new()),
            ..HygieneProbe::default()
        },
        0,
    ) {
        assert_eq!(check.status, CheckStatus::Ok, "check: {check:?}");
    }
}

/// preflight-diagnostics / Scenario: Committed helper copies are flagged.
#[test]
fn tracked_generated_files_warn_with_the_untrack_command() {
    let checks = check_hygiene(
        &HygieneProbe {
            tracked_generated: Some(vec![crate::init::TrackedGenerated {
                entry: ".git-paw/scripts/",
                files: vec![
                    ".git-paw/scripts/broker.sh".into(),
                    ".git-paw/scripts/sweep.sh".into(),
                ],
            }]),
            ..HygieneProbe::default()
        },
        0,
    );
    let check = named(&checks, "tracked generated files");
    assert_eq!(check.status, CheckStatus::Warn);
    for file in [".git-paw/scripts/broker.sh", ".git-paw/scripts/sweep.sh"] {
        assert!(check.detail.contains(file), "detail: {}", check.detail);
    }
    let remedy = check.remedy.as_deref().unwrap_or_default();
    assert!(
        remedy.contains("git rm -r --cached .git-paw/scripts/") && remedy.contains("commit"),
        "remedy: {remedy}"
    );
}

/// preflight-diagnostics / Scenario: A tracked config is not flagged.
#[test]
fn no_tracked_generated_file_passes() {
    let checks = check_hygiene(
        &HygieneProbe {
            tracked_generated: Some(Vec::new()),
            ..HygieneProbe::default()
        },
        0,
    );
    assert_eq!(
        named(&checks, "tracked generated files").status,
        CheckStatus::Ok
    );
}

#[test]
fn a_failed_index_query_is_not_evaluated() {
    let checks = check_hygiene(&HygieneProbe::default(), 0);
    assert_eq!(
        named(&checks, "tracked generated files").status,
        CheckStatus::Skipped
    );
}

/// preflight-diagnostics / Scenario: A repository set up by an older release.
#[test]
fn an_older_setup_adds_one_init_summary_row_and_keeps_the_findings() {
    let gitignore: Vec<String> = [
        ".git-paw/skills/",
        ".git-paw/scripts/",
        ".git-paw/sessions/",
        ".git-paw/AGENTS.local.md",
        ".git-paw/.add-remove.lock",
    ]
    .map(String::from)
    .to_vec();
    let hygiene = HygieneProbe {
        missing_gitignore_entries: gitignore,
        tracked_generated: Some(Vec::new()),
        ..HygieneProbe::default()
    };
    let stale_copy = ScriptProbe {
        path: ".git-paw/scripts/sweep.sh".into(),
        matches_embedded: false,
        ..healthy_script()
    };
    let bundled = initialised(vec![package_with(healthy_script())], vec![stale_copy]);
    let probes = Probes {
        bundled_scripts: bundled.clone(),
        hygiene: hygiene.clone(),
        ..Probes::default()
    };

    assert_eq!(init_repairable_count(&bundled, &hygiene), 6);
    let checks = run_checks(&probes);
    let summaries: Vec<_> = checks
        .iter()
        .filter(|c| c.name == "repository setup")
        .collect();
    assert_eq!(summaries.len(), 1, "checks: {checks:?}");
    assert_eq!(summaries[0].group, GROUP_HYGIENE);
    assert_eq!(summaries[0].status, CheckStatus::Warn);
    assert!(summaries[0].detail.contains('6'), "{}", summaries[0].detail);
    assert_eq!(summaries[0].remedy.as_deref(), Some("run `git paw init`"));
    assert_eq!(named(&checks, ".gitignore").status, CheckStatus::Warn);
    assert_eq!(
        named(&checks, "sweep.sh (compatibility copy)").status,
        CheckStatus::Warn
    );
}

/// preflight-diagnostics / Scenario: An up-to-date repository has no upgrade
/// row.
#[test]
fn an_up_to_date_setup_has_no_summary_row() {
    let bundled = initialised(vec![package_with(healthy_script())], vec![healthy_script()]);
    let hygiene = HygieneProbe::default();
    assert_eq!(init_repairable_count(&bundled, &hygiene), 0);
    assert!(
        check_hygiene(&hygiene, 0)
            .iter()
            .all(|c| c.name != "repository setup")
    );
}

#[test]
fn the_summary_counts_a_stale_pointer_and_skips_an_uninitialised_repository() {
    let hygiene = HygieneProbe {
        stale_orchestrator_pointer: true,
        ..HygieneProbe::default()
    };
    let missing = ScriptProbe {
        present: false,
        ..healthy_script()
    };
    let uninitialised = BundledScriptsProbe {
        initialised: false,
        ..initialised(vec![package_with(missing)], Vec::new())
    };
    // The Bundled-scripts group already says "not initialised — run
    // `git paw init`" once; its per-helper state is not counted.
    assert_eq!(init_repairable_count(&uninitialised, &hygiene), 1);
}

// -- Live smoke -----------------------------------------------------------

#[test]
fn live_smoke_check_grades_each_lifecycle_verdict() {
    for (probe, expected) in [
        (LiveSmokeProbe::Passed, CheckStatus::Ok),
        (
            // A skip is ⚠, not ✗: the Environment group already reports the
            // missing prerequisite as the hard failure.
            LiveSmokeProbe::Skipped("tmux not available".into()),
            CheckStatus::Warn,
        ),
        (
            LiveSmokeProbe::Failed("Session error: selftest step 'add' failed".into()),
            CheckStatus::Fail,
        ),
    ] {
        let checks = check_live_smoke(&probe);
        let check = named(&checks, "session lifecycle");
        assert_eq!(check.group, GROUP_LIVE_SMOKE);
        assert_eq!(check.status, expected, "probe: {probe:?}");
        if expected == CheckStatus::Ok {
            assert!(check.remedy.is_none());
        } else {
            assert!(
                !check
                    .remedy
                    .as_deref()
                    .unwrap_or_default()
                    .trim()
                    .is_empty(),
                "a non-✓ live-smoke check needs a remedy: {check:?}"
            );
        }
    }
}

#[test]
fn a_failed_live_smoke_names_the_failing_step() {
    let checks = check_live_smoke(&LiveSmokeProbe::Failed(
        "Session error: selftest step 'roster-after-add' failed".into(),
    ));
    let check = named(&checks, "session lifecycle");
    assert!(
        check.detail.contains("roster-after-add"),
        "the detail should carry the failing step; got: {}",
        check.detail
    );
}

#[test]
fn the_live_group_is_absent_from_a_static_report() {
    let checks = run_checks(&Probes {
        environment: healthy_environment(),
        ..Probes::default()
    });
    assert!(
        !checks.iter().any(|c| c.group == GROUP_LIVE_SMOKE),
        "the live-smoke group should only appear under --live"
    );
}

// -- Verdict + exit code --------------------------------------------------

#[test]
fn exit_code_reflects_the_worst_check() {
    let ok = CheckResult::ok(GROUP_ENVIRONMENT, "a", "fine");
    let warn = CheckResult::warn(GROUP_ENVIRONMENT, "b", "iffy", "fix it");
    let fail = CheckResult::fail(GROUP_ENVIRONMENT, "c", "broken", "fix it");

    for (checks, expected_status, expected_code) in [
        (vec![ok.clone()], CheckStatus::Ok, 0),
        (
            vec![ok.clone(), warn.clone()],
            CheckStatus::Warn,
            0, // a ⚠ alone never fails the process
        ),
        (
            vec![ok.clone(), warn.clone(), fail.clone()],
            CheckStatus::Fail,
            1,
        ),
        (vec![fail.clone()], CheckStatus::Fail, 1),
        (Vec::new(), CheckStatus::Ok, 0),
    ] {
        assert_eq!(worst_status(&checks), expected_status);
        assert_eq!(exit_code(&checks), expected_code, "checks: {checks:?}");
    }
}

#[test]
fn a_skipped_check_never_decides_the_verdict_or_the_exit_code() {
    let ok = CheckResult::ok(GROUP_CONFIG, "a", "fine");
    let warn = CheckResult::warn(GROUP_CONFIG, "b", "iffy", "fix it");
    let skipped = CheckResult::skipped(GROUP_CONFIG, "c", "not evaluated", "fix the config");

    for (checks, expected_status, expected_code) in [
        (
            vec![ok.clone(), warn.clone(), skipped.clone()],
            CheckStatus::Warn,
            0,
        ),
        (vec![ok.clone(), skipped.clone()], CheckStatus::Ok, 0),
        (vec![skipped.clone()], CheckStatus::Ok, 0),
    ] {
        assert_eq!(worst_status(&checks), expected_status, "checks: {checks:?}");
        assert_eq!(exit_code(&checks), expected_code, "checks: {checks:?}");
    }

    let rendered = render_json(&[warn, skipped], None, &[]).expect("serialise");
    let parsed: serde_json::Value = serde_json::from_str(&rendered).expect("parse");
    assert_eq!(
        parsed["status"], "warn",
        "the overall status is never skipped"
    );
    assert_eq!(parsed["checks"][1]["status"], "skipped");
    assert_eq!(parsed["checks"][1]["remedy"], "fix the config");
}

/// preflight-diagnostics / A skipped check is shown with its own glyph and
/// count.
#[test]
fn a_skipped_check_has_its_own_glyph_and_summary_count() {
    let checks = [
        CheckResult::ok(GROUP_CONFIG, "a", "fine"),
        CheckResult::fail(GROUP_CONFIG, "b", "broken", "fix it"),
        CheckResult::not_evaluated(GROUP_BROKER, "broker", "broker.enabled"),
    ];
    let human = render_human(&checks);
    assert!(
        human.contains("\u{25cb} broker  not evaluated"),
        "the skipped row: {human}"
    );
    assert!(
        human.contains("1 \u{2713} \u{00b7} 0 \u{26a0} \u{00b7} 1 \u{2717} \u{00b7} 1 \u{25cb}"),
        "the summary counts \u{25cb} after \u{2717}: {human}"
    );
}

/// Probes for a repository whose config failed to load: the config-derived
/// probes are left at their defaults, as `collect_probes` leaves them.
fn config_load_error_probes() -> Probes {
    Probes {
        environment: healthy_environment(),
        config: ConfigProbe {
            path: ".git-paw/config.toml".into(),
            present: true,
            parse_error: Some(".git-paw/config.toml: TOML parse error at line 2".into()),
            files: vec![config_file(
                ConfigKind::Repo,
                ".git-paw/config.toml",
                "[broker]\nenabled = \n",
            )],
            ..ConfigProbe::default()
        },
        bundled_scripts: BundledScriptsProbe {
            staleness_not_evaluated: true,
            ..initialised(vec![package_with(healthy_script())], Vec::new())
        },
        hygiene: HygieneProbe {
            missing_gitignore_entries: vec![".git-paw/tmp/".into()],
            ..HygieneProbe::default()
        },
        ..Probes::default()
    }
}

/// preflight-diagnostics / Doctor does not report fallback defaults after a
/// config load error: one \u{25cb} check per config-derived group.
#[test]
fn a_config_load_error_skips_each_config_derived_group_once() {
    let checks = run_checks(&config_load_error_probes());
    for (group, name) in [
        (GROUP_CLIS, "configured CLIs"),
        (GROUP_SPEC_SYSTEM, "spec system"),
        (GROUP_BUNDLED_SCRIPTS, "rendered skills"),
        (GROUP_BROKER, "broker"),
        (GROUP_COORDINATION, "coordinated mode"),
    ] {
        let skipped: Vec<_> = checks
            .iter()
            .filter(|c| c.group == group && c.status == CheckStatus::Skipped)
            .collect();
        assert_eq!(skipped.len(), 1, "{group}: {checks:#?}");
        assert_eq!(skipped[0].name, name);
        assert!(
            skipped[0].detail.starts_with("not evaluated"),
            "{:?}",
            skipped[0]
        );
        let remedy = skipped[0].remedy.as_deref().unwrap_or_default();
        assert!(remedy.contains("Config"), "{remedy}");
    }
    for group in [GROUP_SPEC_SYSTEM, GROUP_BROKER, GROUP_COORDINATION] {
        assert_eq!(
            checks.iter().filter(|c| c.group == group).count(),
            1,
            "{group} reports only its not-evaluated check"
        );
    }
    let text = render_human(&checks);
    for defaulted in [
        "disabled",
        "no spec system",
        "rendered from the current config",
    ] {
        assert!(!text.contains(defaulted), "{defaulted:?} in:\n{text}");
    }
    assert_eq!(
        worst_status(&checks),
        CheckStatus::Fail,
        "from the Config \u{2717}"
    );
    assert_ne!(exit_code(&checks), 0);
}

/// preflight-diagnostics / Configuration-independent checks run despite a
/// config load error.
#[test]
fn a_config_load_error_still_reports_environment_and_hygiene() {
    let checks = run_checks(&config_load_error_probes());
    assert!(
        checks
            .iter()
            .any(|c| c.group == GROUP_ENVIRONMENT && c.name == "git")
    );
    assert!(
        checks
            .iter()
            .any(|c| c.group == GROUP_ENVIRONMENT && c.name == "tmux")
    );
    assert!(
        checks
            .iter()
            .any(|c| c.group == GROUP_HYGIENE && c.status == CheckStatus::Warn),
        "{checks:#?}"
    );
    let mut ids: Vec<_> = checks.iter().map(|c| c.id.clone()).collect();
    let total = ids.len();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), total, "ids stay unique: {checks:#?}");
}

/// Every check a report can produce, so every declared id is seen.
fn every_check() -> Vec<CheckResult> {
    let mut checks = run_checks(&Probes {
        environment: healthy_environment(),
        sandbox_mode: mixed_workers(true),
        cli_identities: vec![
            CliIdentityProbe {
                id: "fast".into(),
                ambiguity: None,
            },
            CliIdentityProbe {
                id: "slow".into(),
                ambiguity: Some("ambiguous".into()),
            },
        ],
        bundled_scripts: failing_bundled_scripts(),
        supervisor: SupervisorProbe {
            enabled: true,
            gates: vec![
                GateCommandProbe {
                    label: "test_command",
                    command: "cargo test".into(),
                    binary: "cargo".into(),
                    on_path: true,
                },
                GateCommandProbe {
                    label: "lint_command",
                    command: "nope".into(),
                    binary: "nope".into(),
                    on_path: false,
                },
            ],
            sweep_installed: true,
            unenforceable_cost_cap: true,
        },
        ..Probes::default()
    });
    checks.extend(check_live_smoke(&LiveSmokeProbe::Passed));
    checks
}

#[test]
fn every_check_id_is_well_formed_and_unique() {
    let checks = every_check();
    let well_formed = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    };
    let mut seen = std::collections::BTreeSet::new();
    for check in &checks {
        let (group, name) = check
            .id
            .split_once('.')
            .unwrap_or_else(|| panic!("id without a group: {check:?}"));
        assert!(
            well_formed(group) && well_formed(name),
            "malformed id: {check:?}"
        );
        assert!(seen.insert(check.id.clone()), "duplicate id: {check:?}");
    }
}

#[test]
fn json_report_carries_the_schema_version_and_check_ids() {
    let rendered = render_json(&every_check(), None, &[]).expect("serialise");
    let parsed: serde_json::Value = serde_json::from_str(&rendered).expect("parse");
    assert_eq!(parsed["schema_version"], 1);
    for entry in parsed["checks"].as_array().expect("checks") {
        assert!(
            entry["id"].as_str().is_some_and(|id| !id.is_empty()),
            "{entry}"
        );
    }
}

#[test]
fn id_slug_keeps_lowercase_letters_digits_and_single_hyphens() {
    for (value, slug) in [
        ("test_command", "test-command"),
        ("Claude Code", "claude-code"),
        ("[clis.fast]", "clis-fast"),
        ("a--b", "a-b"),
        ("x2", "x2"),
    ] {
        assert_eq!(id_slug(value), slug, "{value}");
    }
}

// -- Rendering ------------------------------------------------------------

#[test]
fn human_report_groups_checks_and_indents_remedies() {
    let checks = vec![
        CheckResult::ok(GROUP_ENVIRONMENT, "git", "git version 2.39.3"),
        CheckResult::fail(
            GROUP_ENVIRONMENT,
            "tmux",
            "tmux is not on PATH",
            "install tmux",
        ),
        CheckResult::ok(GROUP_BROKER, "broker", "disabled"),
    ];

    let rendered = render_human(&checks);
    assert!(rendered.contains(GROUP_ENVIRONMENT), "{rendered}");
    assert!(rendered.contains(GROUP_BROKER), "{rendered}");
    assert!(rendered.contains(CheckStatus::Ok.glyph()), "{rendered}");
    assert!(rendered.contains(CheckStatus::Fail.glyph()), "{rendered}");
    assert!(
        rendered.contains("install tmux"),
        "the remedy should be rendered; {rendered}"
    );
    assert!(
        rendered
            .lines()
            .any(|l| l.trim_start().starts_with('\u{21b3}')),
        "the remedy should be on its own indented line; {rendered}"
    );
}

#[test]
fn json_report_carries_every_required_field() {
    let checks = vec![
        CheckResult::ok(GROUP_ENVIRONMENT, "git", "git version 2.39.3"),
        CheckResult::warn(GROUP_CLIS, "detected CLIs", "none", "install one"),
    ];

    let rendered = render_json(&checks, None, &[]).expect("the report should serialise");
    let parsed: serde_json::Value =
        serde_json::from_str(&rendered).expect("--json output should parse");

    assert_eq!(parsed["status"], "warn", "the document carries the verdict");
    let entries = parsed["checks"].as_array().expect("checks array");
    assert_eq!(entries.len(), 2);
    for entry in entries {
        for field in ["group", "name", "status", "detail", "remedy"] {
            assert!(
                entry.get(field).is_some(),
                "every entry needs a '{field}' field; entry: {entry}"
            );
        }
    }
    assert_eq!(entries[0]["status"], "ok");
    assert!(entries[0]["remedy"].is_null(), "a ✓ carries no remedy");
    assert_eq!(entries[1]["remedy"], "install one");
}

// --- Sandbox-availability check (preflight-diagnostics delta) -----------------

#[test]
fn sandbox_backend_present_reports_ok() {
    let check = check_sandbox(&SandboxProbe {
        backend: "sandbox-exec",
        available: true,
    });
    assert_eq!(check.status, CheckStatus::Ok);
    assert_eq!(check.group, GROUP_ENVIRONMENT);
    assert_eq!(check.name, "sandbox");
    assert!(check.remedy.is_none(), "a ✓ check carries no remedy");
}

#[test]
fn sandbox_backend_absent_warns_with_a_remedy_never_fails() {
    let check = check_sandbox(&SandboxProbe {
        backend: "bwrap",
        available: false,
    });
    // Absence of an OPTIONAL hardening is a ⚠, never a ✗ that blocks a launch.
    assert_eq!(check.status, CheckStatus::Warn);
    let remedy = check.remedy.as_deref().unwrap_or("");
    assert!(
        !remedy.trim().is_empty(),
        "a ⚠ check needs an actionable remedy"
    );
    assert!(
        remedy.contains("bwrap"),
        "the remedy should name the missing backend: {remedy}"
    );
    // Spec: "Doctor points at the posture" — the remedy references the docs so a
    // user knows where to configure the sandbox. Asserted on the check's output
    // (behavioral), not by grepping the source.
    assert!(
        remedy.contains("posture"),
        "the remedy should point at the security-posture docs: {remedy}"
    );
}

#[test]
fn sandbox_unknown_platform_warns_not_fails() {
    let check = check_sandbox(&SandboxProbe {
        backend: "",
        available: false,
    });
    assert_eq!(
        check.status,
        CheckStatus::Warn,
        "a platform with no known backend is ⚠, not ✗"
    );
    assert!(!check.remedy.as_deref().unwrap_or("").trim().is_empty());
}

#[test]
fn report_includes_the_sandbox_check_and_never_fails_on_it() {
    let checks = run_checks(&Probes {
        environment: healthy_environment(),
        ..Probes::default()
    });
    let sandbox = named(&checks, "sandbox");
    assert_eq!(sandbox.group, GROUP_ENVIRONMENT);
    assert_ne!(
        sandbox.status,
        CheckStatus::Fail,
        "a missing optional sandbox must never be a hard ✗ failure"
    );
}

// ---------------------------------------------------------------------------
// preflight-diagnostics: "Doctor reports where each bundled skill resolves
// from".
// ---------------------------------------------------------------------------

fn all_embedded() -> Vec<(String, SkillSource)> {
    crate::skills::bundled_packages()
        .iter()
        .map(|p| (p.name.to_string(), SkillSource::Embedded))
        .collect()
}

#[test]
fn skill_sources_check_table() {
    let user_path =
        std::path::PathBuf::from("/home/u/.config/git-paw/agent-skills/coordination/SKILL.md");
    let repo_path = std::path::PathBuf::from("/repo/.agents/skills/coordination/SKILL.md");
    let cli_setup_dir = std::path::PathBuf::from("/repo/.agents/skills/cli-setup");
    let with = |name: &str, source: SkillSource| {
        let mut skills = all_embedded();
        for (n, s) in &mut skills {
            if n == name {
                *s = source.clone();
            }
        }
        skills
    };

    // All bundled skills embedded: ✓, naming every registered package.
    let check = check_skill_sources(&SkillSourcesProbe {
        skills: all_embedded(),
        ignored_overrides: Vec::new(),
    });
    assert_eq!(check.status, CheckStatus::Ok);
    assert_eq!(check.name, "skill sources");
    assert_eq!(check.group, GROUP_BUNDLED_SCRIPTS);
    for package in crate::skills::bundled_packages() {
        assert!(
            check
                .detail
                .contains(&format!("{}: embedded", package.name)),
            "{}",
            check.detail
        );
    }

    // A user override is named with its path: ✓.
    let check = check_skill_sources(&SkillSourcesProbe {
        skills: with("coordination", SkillSource::User(user_path.clone())),
        ignored_overrides: Vec::new(),
    });
    assert_eq!(check.status, CheckStatus::Ok);
    assert!(
        check
            .detail
            .contains(&format!("coordination: user {}", user_path.display())),
        "{}",
        check.detail
    );

    // An ignored cli-setup override: ⚠, cli-setup still embedded, the
    // directory named as ignored.
    let check = check_skill_sources(&SkillSourcesProbe {
        skills: all_embedded(),
        ignored_overrides: vec![cli_setup_dir.clone()],
    });
    assert_eq!(check.status, CheckStatus::Warn);
    assert!(
        check.detail.contains("cli-setup: embedded"),
        "{}",
        check.detail
    );
    assert!(
        check.detail.contains(&cli_setup_dir.display().to_string())
            && check.detail.contains("ignored"),
        "{}",
        check.detail
    );

    // A broken override: ✗ naming the package, the path, and the remedy.
    let check = check_skill_sources(&SkillSourcesProbe {
        skills: with(
            "coordination",
            SkillSource::Broken {
                path: Some(repo_path.clone()),
                error: "skill 'coordination' validation failed".into(),
            },
        ),
        ignored_overrides: Vec::new(),
    });
    assert_eq!(check.status, CheckStatus::Fail);
    assert!(check.detail.contains("coordination"), "{}", check.detail);
    assert!(
        check.detail.contains(&repo_path.display().to_string()),
        "{}",
        check.detail
    );
    let remedy = check.remedy.expect("a ✗ carries a remedy");
    assert!(remedy.contains("fix or remove"), "{remedy}");
    assert!(
        remedy.contains(&repo_path.display().to_string()),
        "{remedy}"
    );
}

// -- Agent profiles in the sandbox-mode and spec-CLI checks --------------

fn profile_entry(
    cli: &str,
    approval: Option<crate::config::ApprovalLevel>,
) -> crate::config::ProfileEntry {
    crate::config::ProfileEntry {
        kind: crate::config::ProfileKind::Worker,
        description: "d".into(),
        cli: cli.into(),
        args: None,
        skill: None,
        approval,
        timeout_seconds: None,
    }
}

/// Scenario "A full-auto worker profile on an unsandboxed CLI warns": the
/// session level is `manual`, so only the profile's own level warns — never ✗.
#[test]
fn a_full_auto_worker_profile_on_an_unsandboxed_cli_warns() {
    let mut config = PawConfig::default();
    config.supervisor = Some(crate::config::SupervisorConfig {
        agent_approval: Some(crate::config::ApprovalLevel::Manual),
        ..crate::config::SupervisorConfig::default()
    });
    config.profiles.insert(
        crate::config::ProfileName::new("trusted").unwrap(),
        profile_entry("claude", Some(crate::config::ApprovalLevel::FullAuto)),
    );
    let probe = probe_sandbox_mode(&config, &SpecCliProbe::default());
    assert!(!probe.full_auto);
    let checks = check_sandbox_mode(&probe);
    let row = named(&checks, "sandbox mode: claude (profile trusted)");
    assert_eq!(row.status, CheckStatus::Warn, "{row:?}");
    assert!(row.detail.contains("claude"), "{row:?}");
    assert!(
        row.remedy
            .as_deref()
            .is_some_and(|r| r.contains("sandbox guide")),
        "{row:?}"
    );
    assert!(checks.iter().all(|c| c.status != CheckStatus::Fail));
}

/// A worker profile below full-auto on the same CLI passes at its own level
/// even when the session-wide level is full-auto.
#[test]
fn a_manual_worker_profile_is_evaluated_at_its_own_level() {
    let checks = check_sandbox_mode(&SandboxModeProbe {
        full_auto: true,
        workers: vec![WorkerSandboxProbe {
            profile: Some("careful".into()),
            full_auto: Some(false),
            ..worker("claude", None)
        }],
    });
    assert_eq!(checks[0].status, CheckStatus::Ok, "{checks:?}");
}

/// Scenario "A spec's profile resolves to its CLI": the spec-worker row
/// reports the profile's CLI, not `default_spec_cli`.
#[test]
fn a_specs_profile_resolves_to_its_cli() {
    let tmp = tempfile::TempDir::new().unwrap();
    let specs = tmp.path().join("specs");
    std::fs::create_dir_all(&specs).unwrap();
    std::fs::write(
        specs.join("add-x.md"),
        "---\npaw_status: pending\npaw_profile: routine\n---\nbody\n",
    )
    .unwrap();
    let mut config = PawConfig::default();
    config.default_spec_cli = Some("alpha".into());
    config.specs = Some(crate::config::SpecsConfig {
        wave: None,
        spec_type: Some("markdown".into()),
        dir: Some("specs".into()),
    });
    config.profiles.insert(
        crate::config::ProfileName::new("routine").unwrap(),
        profile_entry("beta", None),
    );
    let probe = probe_spec_cli(&config, tmp.path());
    assert_eq!(probe.resolved_clis, vec!["beta".to_string()]);
    let row = check_spec_cli(&probe);
    assert!(row.detail.contains("beta"), "{row:?}");
}

/// `--fix` re-probes the terminal under the session lock: a session observed
/// gone that is alive again by the time the repair runs is neither marked
/// stopped nor stripped of a missing worktree entry.
#[test]
fn fix_rechecks_liveness_under_the_lock_before_writing() {
    use crate::session::SessionStatus;
    use crate::session::reconcile::{BrokerObs, Observations, TerminalObs};
    use crate::terminal::SessionLiveness;

    for (now, expect_stopped) in [
        (SessionLiveness::Stale, true),
        (SessionLiveness::Alive, false),
        (SessionLiveness::Indeterminate, false),
    ] {
        let dir = tempfile::TempDir::new().unwrap();
        let repo = tempfile::TempDir::new().unwrap();
        let missing = repo.path().join(".git-paw/worktrees/gone");
        let record: crate::session::Session =
            crate::session::wire::decode_value(serde_json::json!({
                "session_name": "paw-recheck",
                "repo_path": repo.path(),
                "project_name": "recheck",
                "created_at": "2024-03-23T13:20:00Z",
                "status": "active",
                "worktrees": [{"branch": "feat/gone", "worktree_path": missing, "cli": "cat"}],
            }))
            .unwrap();
        crate::session::save_session_in(&record, dir.path()).unwrap();
        let store = crate::session::store::SessionStore::in_dir(dir.path());
        let backend = crate::terminal::fake::FakeBackend::new();
        backend.script_session("paw-recheck", now == SessionLiveness::Alive, now);
        let seen = ObservedSession {
            record: record.clone(),
            discovery: None,
            obs: Observations {
                repo_root: repo.path().to_path_buf(),
                canonical_paths: std::collections::BTreeMap::new(),
                terminal: TerminalObs::Gone,
                surfaces: Some(Vec::new()),
                existing_dirs: std::collections::BTreeSet::new(),
                missing_dirs: [missing.clone()].into_iter().collect(),
                registrations: None,
                prune_dry_run: None,
                broker: BrokerObs::NotRecorded,
                worktree_dir_entries: Vec::new(),
                temp_files: Vec::new(),
                session_schema: None,
            },
        };

        let reports = apply_repairs(repo.path(), &store, &backend, &seen);

        let after = crate::session::load_session_from(
            &crate::domain::SessionName::from_recorded("paw-recheck".to_string()),
            dir.path(),
        )
        .unwrap()
        .unwrap();
        let outcome = |action: &str| {
            reports
                .iter()
                .find(|r| r.action == action)
                .map_or_else(|| panic!("no {action} in {reports:?}"), |r| r.outcome)
        };
        if expect_stopped {
            assert_eq!(after.status, SessionStatus::Stopped, "{now:?}");
            assert!(after.worktrees.is_empty(), "{now:?}");
            assert_eq!(outcome("mark-stopped"), RepairOutcome::Applied);
        } else {
            assert_eq!(after.status, SessionStatus::Active, "{now:?}: {reports:?}");
            assert_eq!(after.worktrees.len(), 1, "{now:?}: {reports:?}");
            assert_eq!(outcome("mark-stopped"), RepairOutcome::Skipped);
            assert_eq!(outcome("drop-worktree-entry"), RepairOutcome::Skipped);
        }
    }
}

/// Spec rule "An observation that could not be made SHALL produce no drift":
/// such a kind is reported as skipped, never as a clean ✓.
#[test]
fn unobserved_session_kinds_are_skipped_not_ok() {
    use crate::session::reconcile::DriftKind;
    let checks = check_session(&SessionProbe::Reconciled {
        session: "paw-demo".into(),
        drifts: Vec::new(),
        unobserved: vec![DriftKind::SessionGone, DriftKind::BrokerForeign],
    });
    for check in &checks {
        let expected = if ["session.gone", "session.broker-foreign"].contains(&check.id.as_str()) {
            CheckStatus::Skipped
        } else {
            CheckStatus::Ok
        };
        assert_eq!(check.status, expected, "{check:?}");
    }
}

// --- approval levels (`approval-level-truth`) ---

fn approval_cli(
    cli: &str,
    family: crate::agent_cli::CliFamily,
    rows: &[(ApprovalLevel, &str, bool, &[&str])],
) -> ApprovalCliProbe {
    ApprovalCliProbe {
        cli: cli.into(),
        family,
        levels: rows
            .iter()
            .map(|(level, flags, overridden, who)| ApprovalLevelRow {
                level: *level,
                flags: (*flags).into(),
                overridden: *overridden,
                in_effect: who.iter().map(|w| (*w).to_string()).collect(),
            })
            .collect(),
    }
}

use crate::config::ApprovalLevel;

/// Scenario "A level in effect with no flags warns": ⚠ naming the CLI and
/// level with the `approval_args` remedy, and the warning exit code (0), not
/// the failure one.
#[test]
fn an_unflagged_level_in_effect_warns_and_never_fails() {
    let probe = ApprovalLevelsProbe {
        clis: vec![approval_cli(
            "qwen",
            crate::agent_cli::CliFamily::Qwen,
            &[
                (ApprovalLevel::Manual, "", false, &[]),
                (ApprovalLevel::AcceptEdits, "", false, &[]),
                (ApprovalLevel::Auto, "", false, &["workers"]),
                (ApprovalLevel::FullAuto, "--yolo", false, &[]),
            ],
        )],
    };
    let check = check_approval_levels(&probe);
    assert_eq!(check.status, CheckStatus::Warn);
    assert!(check.detail.contains("qwen at auto"), "{}", check.detail);
    assert!(
        check
            .remedy
            .as_deref()
            .is_some_and(|r| r.contains("[clis.qwen].approval_args")),
        "{check:?}"
    );
    assert_eq!(exit_code(&[check]), 0);
}

/// A `manual` level in effect with no flags is the CLI's own default and is
/// ✓, and the Claude auto hint appears only for an `accept-edits` worker.
#[test]
fn manual_with_no_flags_is_ok_and_the_hint_needs_accept_edits() {
    let claude = |who_accept: &'static [&'static str], who_manual: &'static [&'static str]| {
        ApprovalLevelsProbe {
            clis: vec![approval_cli(
                "claude",
                crate::agent_cli::CliFamily::Claude,
                &[
                    (ApprovalLevel::Manual, "", false, who_manual),
                    (
                        ApprovalLevel::AcceptEdits,
                        "--permission-mode acceptEdits",
                        false,
                        who_accept,
                    ),
                    (ApprovalLevel::Auto, "--permission-mode auto", false, &[]),
                    (
                        ApprovalLevel::FullAuto,
                        "--dangerously-skip-permissions",
                        false,
                        &[],
                    ),
                ],
            )],
        }
    };
    let manual = check_approval_levels(&claude(&[], &["workers"]));
    assert_eq!(manual.status, CheckStatus::Ok);
    assert!(
        !manual.detail.contains("own auto mode"),
        "{}",
        manual.detail
    );
    let accept = check_approval_levels(&claude(&["workers"], &[]));
    assert_eq!(accept.status, CheckStatus::Ok);
    assert!(
        accept
            .detail
            .contains("`auto` launches the CLI's own auto mode (--permission-mode auto)"),
        "{}",
        accept.detail
    );
}

/// With no coordination tables, the headless hand-off still runs on
/// `default_cli` at the inherited level, so the approval-levels probe marks
/// the orchestrator there; with escalation off it does not.
#[test]
fn the_orchestrator_is_marked_without_coordination_tables() {
    let in_effect = |text: &str| -> Vec<String> {
        let config: PawConfig = crate::config::wire::test_support::parse_config(text).unwrap();
        let probe = probe_approval_levels(&config, &SpecCliProbe::default());
        let claude = probe
            .clis
            .iter()
            .find(|c| c.cli == "claude")
            .expect("claude row");
        claude
            .levels
            .iter()
            .find(|r| r.level == ApprovalLevel::Auto)
            .expect("auto row")
            .in_effect
            .clone()
    };
    assert_eq!(
        in_effect("version = 2\ndefault_cli = \"claude\"\n"),
        ["workers", "orchestrator"]
    );
    assert_eq!(
        in_effect(
            "version = 2\ndefault_cli = \"claude\"\n[orchestrator.escalation]\nenabled = false\n"
        ),
        ["workers"]
    );
}

// -- Worker user settings -------------------------------------------------

fn user_settings_cli(
    cli: &str,
    family: crate::agent_cli::CliFamily,
    inherit_operator_config: bool,
) -> WorkerUserSettingsCli {
    WorkerUserSettingsCli {
        cli: cli.into(),
        family,
        inherit_operator_config,
    }
}

/// One row per spec scenario, plus the empty-variable and mixed-CLI rows.
#[test]
fn worker_user_settings_check_covers_every_scenario() {
    use crate::agent_cli::CliFamily::{Claude, Codex};
    const DIR: &str = "/home/u/.claude-worker";
    let isolated = || vec![user_settings_cli("claude", Claude, false)];
    let inheriting = || vec![user_settings_cli("claude-worker", Claude, true)];
    let non_claude = || vec![user_settings_cli("codex", Codex, false)];
    let mixed = || {
        vec![
            user_settings_cli("claude-worker", Claude, true),
            user_settings_cli("claude", Claude, false),
        ]
    };
    for (label, config_dir, settings_exists, clis, expected) in [
        (
            "folder that workers ignore",
            Some(DIR),
            true,
            isolated(),
            CheckStatus::Warn,
        ),
        (
            "one CLI of two without the key",
            Some(DIR),
            true,
            mixed(),
            CheckStatus::Warn,
        ),
        (
            "wrapper entry that inherits",
            Some(DIR),
            true,
            inheriting(),
            CheckStatus::Ok,
        ),
        (
            "no separate config folder",
            None,
            false,
            isolated(),
            CheckStatus::Ok,
        ),
        (
            "empty config folder variable",
            Some(""),
            false,
            isolated(),
            CheckStatus::Ok,
        ),
        (
            "folder without a settings file",
            Some(DIR),
            false,
            isolated(),
            CheckStatus::Ok,
        ),
        (
            "no claude-family worker CLI",
            Some(DIR),
            true,
            non_claude(),
            CheckStatus::Skipped,
        ),
        (
            "no worker CLI at all",
            Some(DIR),
            true,
            Vec::new(),
            CheckStatus::Skipped,
        ),
    ] {
        let check = check_worker_user_settings(&WorkerUserSettingsProbe {
            config_dir: config_dir.map(Into::into),
            settings_exists,
            clis,
        });
        assert_eq!(check.id, "clis.worker-user-settings", "{label}");
        assert_eq!(check.group, GROUP_CLIS, "{label}");
        assert_eq!(check.status, expected, "{label}: {check:?}");
    }

    // The mixed case must blame the CLI that skips the folder, not the
    // wrapper entry that inherits it.
    let check = check_worker_user_settings(&WorkerUserSettingsProbe {
        config_dir: Some(DIR.into()),
        settings_exists: true,
        clis: mixed(),
    });
    let named = check.detail.split(" launch").next().unwrap_or_default();
    assert_eq!(named, "workers on claude", "{}", check.detail);
}

/// Scenario "A worker config folder that workers ignore is flagged": the
/// detail names the file, each isolated CLI id and the launch flag; the
/// remedy names the opt-out and the Customising Workers page.
#[test]
fn a_worker_config_folder_that_workers_ignore_is_flagged() {
    use crate::agent_cli::CliFamily::Claude;
    let check = check_worker_user_settings(&WorkerUserSettingsProbe {
        config_dir: Some("/home/u/.claude-worker".into()),
        settings_exists: true,
        clis: vec![
            user_settings_cli("claude", Claude, false),
            user_settings_cli("claude-worker", Claude, true),
        ],
    });
    assert_eq!(check.status, CheckStatus::Warn);
    for needle in [
        "/home/u/.claude-worker/settings.json",
        "--setting-sources project,local",
    ] {
        assert!(check.detail.contains(needle), "{needle}: {}", check.detail);
    }
    assert!(
        check.detail.contains("workers on claude launch"),
        "only the CLI without the opt-out is named: {}",
        check.detail
    );
    let remedy = check.remedy.as_deref().expect("a ⚠ has a remedy");
    for needle in [
        "[clis.<name>]",
        "inherit_operator_config = true",
        "Customising Workers",
        "/user-guide/customising-workers.html",
    ] {
        assert!(remedy.contains(needle), "{needle}: {remedy}");
    }
}

/// A ⚠ from this check alone leaves the process exit code at 0.
#[test]
fn a_worker_user_settings_warning_alone_exits_zero() {
    let probes = Probes {
        environment: healthy_environment(),
        worker_user_settings: WorkerUserSettingsProbe {
            config_dir: Some("/home/u/.claude-worker".into()),
            settings_exists: true,
            clis: vec![user_settings_cli(
                "claude",
                crate::agent_cli::CliFamily::Claude,
                false,
            )],
        },
        ..Probes::default()
    };
    let checks = run_checks(&probes);
    let check = checks
        .iter()
        .find(|c| c.id == "clis.worker-user-settings")
        .expect("the check is in the report");
    assert_eq!(check.status, CheckStatus::Warn);
    let ok = CheckResult::ok(GROUP_CLIS, "detected", "claude available");
    assert_eq!(exit_code(&[ok, check.clone()]), 0);
}

/// The considered CLIs come from `default_cli`, `default_spec_cli`, presets
/// and worker profiles, with each entry's family and opt-out; the built-in
/// `claude` stands in only when none is configured and it resolves on PATH.
#[test]
fn worker_user_settings_considers_presets_profiles_and_the_claude_fallback() {
    use crate::agent_cli::CliFamily::{Claude, Codex};
    let config: PawConfig = r#"
version = 2
default_cli = "claude --model x"

[presets.review]
branches = ["a"]
cli = "codex"

[profiles.fast]
kind = "worker"
description = "fast worker"
cli = "claude-worker"

[clis.claude-worker]
command = "/home/u/bin/claude-worker"
family = "claude"
inherit_operator_config = true
"#
    .parse()
    .expect("config parses");
    assert_eq!(
        worker_user_settings_clis(&config, || panic!("PATH is not consulted")),
        [
            user_settings_cli("claude", Claude, false),
            user_settings_cli("codex", Codex, false),
            user_settings_cli("claude-worker", Claude, true),
        ]
    );

    let empty = PawConfig::default();
    assert_eq!(
        worker_user_settings_clis(&empty, || true),
        [user_settings_cli("claude", Claude, false)]
    );
    assert!(worker_user_settings_clis(&empty, || false).is_empty());
}

// -- Probes over real files: the probe layer feeding each check -------------
//
// These run a probe against a throwaway repository and feed its result to the
// check, so a probe that reads the wrong file or path fails here too. Inputs
// are passed in (config parsed from text, an explicit sessions directory, a
// fake terminal), so nothing depends on this machine's own config or sessions.

/// Runs `git` in `dir`, panicking with its stderr when it fails.
fn git(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap_or_else(|e| panic!("git {args:?}: {e}"));
    assert!(
        out.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// A git repository with one commit, at a canonical path.
fn git_repo() -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::TempDir::new().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["config", "user.email", "t@e.st"],
        &["config", "user.name", "Test"],
        &["config", "commit.gpgsign", "false"],
    ] {
        git(&root, args);
    }
    std::fs::write(root.join("README.md"), "# test").unwrap();
    git(&root, &["add", "README.md"]);
    git(&root, &["commit", "-q", "-m", "initial"]);
    (tmp, root)
}

/// Writes `.git-paw/config.toml` and installs the bundled packages the way
/// `git paw init` does, returning the configuration they were rendered from.
fn provision(root: &Path) -> PawConfig {
    std::fs::create_dir_all(root.join(".git-paw")).unwrap();
    std::fs::write(root.join(".git-paw/config.toml"), "").unwrap();
    let config = PawConfig::default();
    crate::init::refresh_root_scripts(root, &config).unwrap();
    config
}

// -- Sandbox mode, from the config a user writes --------------------------

/// The sandbox-mode rows doctor reports for repository config `text`.
fn sandbox_rows_for(text: &str) -> Vec<CheckResult> {
    let config: PawConfig = text.parse().expect("config parses");
    check_sandbox_mode(&probe_sandbox_mode(&config, &SpecCliProbe::default()))
}

/// Scenario "A declared sandbox is reported".
#[test]
fn a_declared_wrapper_sandbox_in_config_is_reported_as_declared() {
    let rows = sandbox_rows_for(
        "default_cli = \"sbx\"\n\n[clis.sbx]\ncommand = \"/bin/sh\"\nsandbox = \"wrapper\"\n",
    );
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].status, CheckStatus::Ok, "{rows:?}");
    assert!(rows[0].detail.contains("wrapper (declared)"), "{rows:?}");
    let human = render_human(&rows);
    assert!(human.contains("sbx: wrapper (declared)"), "{human}");
}

/// Scenario "Unsandboxed full-auto warns".
#[test]
fn unsandboxed_full_auto_in_config_warns_naming_the_cli_and_does_not_fail() {
    let rows = sandbox_rows_for(
        "default_cli = \"claude\"\n\n[supervisor]\nagent_approval = \"full-auto\"\n",
    );
    assert_eq!(rows.len(), 1, "{rows:?}");
    let row = &rows[0];
    assert_eq!(row.status, CheckStatus::Warn, "{row:?}");
    assert!(row.detail.contains("claude"), "{row:?}");
    assert!(
        row.remedy
            .as_deref()
            .is_some_and(|r| r.contains("sandbox guide")),
        "the remedy must point at the sandbox documentation: {row:?}"
    );
}

/// Scenario "A declared sandbox at full-auto is not shown as verified".
#[test]
fn a_declared_sandbox_at_full_auto_in_config_warns_declared_not_verified() {
    let rows = sandbox_rows_for(
        "default_cli = \"sbx\"\n\n[supervisor]\nagent_approval = \"full-auto\"\n\n\
         [clis.sbx]\ncommand = \"/bin/sh\"\nsandbox = \"wrapper\"\n",
    );
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].status, CheckStatus::Warn, "{rows:?}");
    assert!(
        rows[0].detail.contains("declared, not verified"),
        "{rows:?}"
    );
}

/// Scenario "A wrapper that is the agent CLI itself warns".
#[test]
fn a_wrapper_declared_in_config_on_the_agent_cli_itself_warns() {
    let rows = sandbox_rows_for(
        "default_cli = \"sbx\"\n\n[clis.sbx]\ncommand = \"claude\"\nfamily = \"claude\"\n\
         sandbox = \"wrapper\"\n",
    );
    assert_eq!(rows[0].status, CheckStatus::Warn, "{rows:?}");
    assert!(rows[0].detail.contains("`claude`"), "{rows:?}");
}

/// Scenario "Doctor reports a launch the sandbox rule would refuse".
#[test]
fn a_native_sandbox_full_auto_would_disable_fails_doctor() {
    let config: PawConfig =
        "default_cli = \"codex\"\n\n[supervisor]\nagent_approval = \"full-auto\"\n\n\
         [clis.codex]\ncommand = \"codex\"\nsandbox = \"native\"\n"
            .parse()
            .expect("config parses");
    let checks = run_checks(&Probes {
        environment: healthy_environment(),
        sandbox_mode: probe_sandbox_mode(&config, &SpecCliProbe::default()),
        ..Probes::default()
    });
    let row = row_for(&checks, "codex");
    assert_eq!(row.status, CheckStatus::Fail, "{row:?}");
    assert!(row.detail.contains("[clis.codex].approval_args"), "{row:?}");
    assert_ne!(exit_code(&checks), 0, "a ✗ fails doctor");
}

// -- Spec-workflow reachability over a real repository ---------------------

/// The repo-relative path of the `/opsx:apply` definition doctor looks for.
const OPSX_APPLY_DEFINITION: &str = ".claude/commands/opsx/apply.md";

/// Provisions an `OpenSpec` repository with one discoverable change and the
/// `/opsx:apply` definition at its root, either committed or left ignored, and
/// returns `config` parsed.
fn openspec_repo(root: &Path, config: &str, committed: bool) -> PawConfig {
    std::fs::create_dir_all(root.join(".git-paw")).unwrap();
    std::fs::write(root.join(".git-paw/config.toml"), config).unwrap();
    let change = root.join("openspec/changes/demo-change");
    std::fs::create_dir_all(&change).unwrap();
    std::fs::write(change.join("tasks.md"), "## 1. Work\n\n- [ ] 1.1 do it\n").unwrap();
    let definition = root.join(OPSX_APPLY_DEFINITION);
    std::fs::create_dir_all(definition.parent().unwrap()).unwrap();
    std::fs::write(&definition, "# /opsx:apply\n").unwrap();
    if committed {
        git(root, &["add", "--", OPSX_APPLY_DEFINITION]);
        git(root, &["commit", "-q", "-m", "add the workflow definition"]);
    } else {
        // The GP-30 condition: the spec tool's directory is ignored, so the
        // definition never travels into a worktree.
        std::fs::write(root.join(".gitignore"), ".claude/\n").unwrap();
    }
    config.parse().expect("config parses")
}

/// An `OpenSpec` config whose only worker CLI is `claude`, under `placement`.
fn claude_openspec_config(placement: &str) -> String {
    format!(
        "default_spec_cli = \"claude\"\nworktree_placement = \"{placement}\"\n\n\
         [specs]\ntype = \"openspec\"\ndir = \"openspec/changes\"\n"
    )
}

/// The spec-workflow check doctor reports when run from `root`.
fn spec_workflow_from(config: &PawConfig, root: &Path) -> CheckResult {
    let spec_cli = probe_spec_cli(config, root);
    check_spec_workflow(&probe_spec_workflow(
        config,
        root,
        config.worktree_placement(),
        &spec_cli,
    ))
}

/// Scenario "A family variant uses its family's locations": a `[clis.<name>]`
/// entry declaring `family = "claude"` keeps its definitions where Claude
/// Code does.
#[test]
fn a_family_variant_finds_its_familys_workflow_definitions() {
    let (_tmp, root) = git_repo();
    let config = openspec_repo(
        &root,
        "default_spec_cli = \"claude-opus\"\nworktree_placement = \"sibling\"\n\n\
         [clis.claude-opus]\ncommand = \"claude\"\nfamily = \"claude\"\n\n\
         [specs]\ntype = \"openspec\"\ndir = \"openspec/changes\"\n",
        true,
    );
    let check = spec_workflow_from(&config, &root);
    assert_eq!(check.status, CheckStatus::Ok, "{check:?}");
    assert!(
        check
            .detail
            .contains("is reachable from every worktree for claude-opus"),
        "{check:?}"
    );
}

/// `git worktree add` populates from a commit, so an index entry alone does
/// not make the command reachable.
#[test]
fn a_staged_but_uncommitted_definition_warns_under_sibling_placement() {
    let (_tmp, root) = git_repo();
    let config = openspec_repo(&root, &claude_openspec_config("sibling"), false);
    git(&root, &["add", "-f", "--", OPSX_APPLY_DEFINITION]);
    let check = spec_workflow_from(&config, &root);
    assert_eq!(check.status, CheckStatus::Warn, "{check:?}");
}

/// Agents run their gates from inside their own worktree, whose root never
/// carries the ignored definition: presence is read at the main checkout.
#[test]
fn child_placement_still_passes_when_doctor_runs_inside_the_worktree() {
    let (_tmp, root) = git_repo();
    let config = openspec_repo(&root, &claude_openspec_config("child"), false);
    git(&root, &["add", "-A"]);
    git(&root, &["commit", "-q", "-m", "provision"]);
    git(
        &root,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "agent",
            ".git-paw/worktrees/agent",
        ],
    );
    let worktree = root.join(".git-paw/worktrees/agent");
    assert!(
        !worktree.join(OPSX_APPLY_DEFINITION).exists(),
        "the ignored definition must not be in the worktree"
    );

    let check = spec_workflow_from(&config, &worktree);
    assert_eq!(check.status, CheckStatus::Ok, "{check:?}");
    assert!(
        check.detail.contains("is reachable from every worktree"),
        "{check:?}"
    );
}

// -- Bundled scripts over an installed repository --------------------------

/// The bundled-scripts checks doctor reports for `root`.
fn bundled_checks(root: &Path, config: &PawConfig) -> Vec<CheckResult> {
    check_bundled_scripts(&probe_bundled_scripts(root, Some(config)))
}

/// skill-packages: *A registered helper is installed by init and checked by
/// doctor*, and provisioning leaves no bundled-script ✗ (a ⚠ alone exits 0).
#[test]
fn provisioning_installs_and_reports_every_registered_helper_with_no_failure() {
    let (_tmp, root) = git_repo();
    let config = provision(&root);
    let checks = bundled_checks(&root, &config);

    for check in &checks {
        assert_ne!(
            check.status,
            CheckStatus::Fail,
            "provisioning should resolve every bundled-script ✗: {check:?}"
        );
    }
    assert_eq!(exit_code(&checks), 0, "⚠-only reports exit 0: {checks:#?}");

    let helpers: Vec<&str> = crate::skills::bundled_packages()
        .iter()
        .flat_map(|p| p.scripts)
        .map(crate::skills::BundledFile::file_name)
        .collect();
    assert!(!helpers.is_empty(), "the registry lists helper scripts");
    for name in helpers {
        assert!(
            root.join(crate::init::COMPAT_SCRIPTS_DIR)
                .join(name)
                .is_file(),
            "the compatibility copy of {name} should be installed"
        );
        assert!(
            crate::skills::bundled_packages().iter().any(|p| root
                .join(p.install_dir())
                .join("scripts")
                .join(name)
                .is_file()),
            "{name} should be installed in its package"
        );
        assert!(
            checks.iter().any(|c| c.name == name),
            "doctor should report {name}: {checks:#?}"
        );
    }
}

/// preflight-diagnostics / Scenario: A bundled script is missing — in an
/// initialised repository, a missing package helper is ✗ naming `git paw init`.
#[test]
fn a_missing_package_helper_fails_naming_init() {
    let (_tmp, root) = git_repo();
    let config = provision(&root);
    std::fs::remove_file(root.join(".git-paw/skills/orchestrator/scripts/sweep.sh")).unwrap();

    let checks = bundled_checks(&root, &config);
    let sweep = checks
        .iter()
        .find(|c| {
            c.name == "sweep.sh"
                && c.detail
                    .contains(".git-paw/skills/orchestrator/scripts/sweep.sh")
        })
        .unwrap_or_else(|| panic!("sweep.sh should be checked: {checks:#?}"));
    assert_eq!(sweep.status, CheckStatus::Fail, "{sweep:?}");
    assert!(
        sweep
            .remedy
            .as_deref()
            .is_some_and(|r| r.contains("git paw init")),
        "the remedy should point at `git paw init`: {sweep:?}"
    );
    assert_ne!(exit_code(&checks), 0);
}

/// The main checkout's `.claude/settings.local.json`.
fn local_settings(root: &Path) -> PathBuf {
    root.join(".claude/settings.local.json")
}

/// preflight-diagnostics: a durable broad grant already in the project's
/// settings is listed; a specific one is not.
#[test]
fn doctor_lists_a_broad_grant_the_user_already_had() {
    let (_tmp, root) = git_repo();
    std::fs::create_dir_all(root.join(".claude")).unwrap();
    std::fs::write(
        local_settings(&root),
        r#"{"permissions":{"allow":["Bash(git push:*)","Bash(npm run test:*)"]}}"#,
    )
    .unwrap();

    let checks = crate::cli_setup::doctor::check_broad_grants(&probe_broad_grants(&root));
    let advisory = named(&checks, "project CLI grants");
    assert_eq!(advisory.status, CheckStatus::Warn, "{advisory:?}");
    assert!(advisory.detail.contains("Bash(git push:*)"), "{advisory:?}");
    assert!(!advisory.detail.contains("npm run test"), "{advisory:?}");
}

/// preflight-diagnostics: grant residue is reported per file across both
/// settings files, with a by-hand remedy, and never as a failure.
#[test]
fn doctor_warns_about_grant_residue_in_both_settings_files() {
    let (_tmp, root) = git_repo();
    let claude = root.join(".claude");
    std::fs::create_dir_all(&claude).unwrap();
    // The shared file carries the inert seed earlier versions wrote; the local
    // one two durable grants from before the per-subcommand table.
    std::fs::write(
        claude.join("settings.json"),
        r#"{"allowed_bash_prefixes":["git "]}"#,
    )
    .unwrap();
    std::fs::write(
        claude.join("settings.local.json"),
        r#"{"permissions":{"allow":["Bash(curl *)","Bash(.git-paw/scripts/sweep.sh approve *)","Bash(.git-paw/scripts/broker.sh *)"]}}"#,
    )
    .unwrap();

    let checks = crate::cli_setup::doctor::check_grant_residue(&probe_grant_residue(&root));
    let residue = named(&checks, "project CLI grant residue");
    assert_eq!(residue.status, CheckStatus::Warn, "{residue:?}");
    let detail = &residue.detail;
    assert!(detail.contains(".claude/settings.json"), "{detail}");
    assert!(detail.contains(".claude/settings.local.json"), "{detail}");
    assert!(detail.contains("allowed_bash_prefixes"), "{detail}");
    assert!(detail.contains("Bash(curl *)"), "{detail}");
    assert!(detail.contains("sweep.sh approve"), "{detail}");
    assert!(
        !detail.contains("broker.sh"),
        "a helper the grant table grants whole is not residue: {detail}"
    );
    let remedy = residue.remedy.as_deref().unwrap_or_default();
    assert!(remedy.contains("by hand"), "{remedy}");
}

// -- The Session group and `--fix` over a recorded session -----------------

/// A repository with a recorded session: its own sessions directory, so
/// nothing reads or writes this machine's session store.
struct SessionRepo {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    sessions: tempfile::TempDir,
    name: crate::domain::SessionName,
}

impl SessionRepo {
    fn new() -> Self {
        let (tmp, root) = git_repo();
        std::fs::write(root.join(".gitignore"), ".git-paw/\n").unwrap();
        git(&root, &["add", ".gitignore"]);
        git(&root, &["commit", "-q", "-m", "ignore"]);
        Self {
            _tmp: tmp,
            root,
            sessions: tempfile::TempDir::new().unwrap(),
            name: crate::domain::SessionName::from_recorded("paw-doctor-fix".to_string()),
        }
    }

    fn sessions_dir(&self) -> &Path {
        self.sessions.path()
    }

    /// `git worktree add .git-paw/worktrees/<dir> -b <branch>`.
    fn add_worktree(&self, branch: &str, dir: &str) -> PathBuf {
        let path = self.root.join(".git-paw/worktrees").join(dir);
        git(
            &self.root,
            &[
                "worktree",
                "add",
                "-q",
                &path.to_string_lossy(),
                "-b",
                branch,
            ],
        );
        path.canonicalize().unwrap()
    }

    /// Saves a record of `worktrees` with `status`, and a matching discovery
    /// file.
    fn write_receipt(
        &self,
        status: crate::session::SessionStatus,
        worktrees: &[(&str, &Path)],
        broker_port: Option<u16>,
    ) {
        use crate::session::test_support;
        let session = crate::session::Session {
            session_name: self.name.clone(),
            repo_path: self.root.clone(),
            project_name: "doctor-fix".to_string(),
            created_at: std::time::SystemTime::now() - std::time::Duration::from_secs(600),
            status,
            worktrees: worktrees
                .iter()
                .map(|(branch, path)| crate::session::WorktreeEntry {
                    branch: (*branch).to_string(),
                    worktree_path: crate::domain::WorktreePath::new(path.to_path_buf()),
                    cli: "cat".to_string(),
                    branch_created: true,
                    ..test_support::worktree_entry()
                })
                .collect(),
            broker_port,
            broker_bind: broker_port.map(|_| "127.0.0.1".to_string()),
            ..test_support::session()
        };
        crate::session::save_session_in(&session, self.sessions_dir()).unwrap();
        let file = crate::session::RepoSessionFile {
            schema_version: crate::session::REPO_SESSION_SCHEMA_VERSION,
            session_name: self.name.to_string(),
            agents: worktrees
                .iter()
                .enumerate()
                .map(|(i, (branch, path))| crate::session::RepoAgentEntry {
                    branch_id: crate::broker::messages::slugify_branch(branch),
                    worktree_path: path.to_path_buf(),
                    cli: "cat".to_string(),
                    pane_index: i,
                    ..test_support::repo_agent_entry()
                })
                .collect(),
            ..test_support::repo_session_file()
        };
        crate::session::write_repo_session_file(&self.root, &file).unwrap();
    }

    fn receipt(&self) -> crate::session::Session {
        crate::session::load_session_from(&self.name, self.sessions_dir())
            .unwrap()
            .unwrap()
    }

    fn discovery_file(&self) -> PathBuf {
        crate::session::repo_session_path(&self.root, &self.name)
    }

    /// A temp file of this session's record in the sessions directory,
    /// `age` old.
    fn temp_file(&self, tag: &str, age: std::time::Duration) -> PathBuf {
        let path = self
            .sessions_dir()
            .join(format!("{}.json.{tag}.tmp", self.name));
        std::fs::write(&path, "{}").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(std::time::SystemTime::now() - age)
            .unwrap();
        path
    }

    /// The Session group a plain `git paw doctor` reports.
    fn session_checks(&self, backend: &crate::terminal::fake::FakeBackend) -> Vec<CheckResult> {
        check_session(&session_probe_of(&observe_session(
            &self.root,
            self.sessions_dir(),
            backend,
        )))
    }
}

/// The parsed `--json` document of `checks` and `repairs`.
fn json_document(checks: &[CheckResult], repairs: Option<&[RepairReport]>) -> serde_json::Value {
    serde_json::from_str(&render_json(checks, repairs, &[]).unwrap()).unwrap()
}

/// Every file and directory under `root`, with its bytes.
fn tree_bytes(root: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
    let mut out = std::collections::BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                out.insert(path.clone(), Vec::new());
                stack.push(path);
            } else {
                out.insert(path.clone(), std::fs::read(&path).unwrap_or_default());
            }
        }
    }
    out
}

/// A port nothing listens on.
fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// Spec scenarios "JSON lists repairs" and "A dead active record becomes
/// stopped" (record-level), plus the leftover temp file repair.
#[test]
fn fix_json_lists_each_repair_with_the_five_keys() {
    use crate::session::SessionStatus;
    let fx = SessionRepo::new();
    let wt = fx.add_worktree("feat/one", "one");
    fx.write_receipt(SessionStatus::Active, &[("feat/one", &wt)], None);
    let old = fx.temp_file("999.0", std::time::Duration::from_secs(3600));
    let young = fx.temp_file("999.1", std::time::Duration::ZERO);
    // No terminal session of that name: the session is gone.
    let backend = crate::terminal::fake::FakeBackend::new();

    let (repairs, recheck) = fix_session(&fx.root, fx.sessions_dir(), &backend);
    let doc = json_document(&recheck, Some(&repairs));

    let listed = doc["repairs"].as_array().expect("a repairs array");
    let repair = |action: &str| {
        listed
            .iter()
            .find(|r| r["action"] == action)
            .unwrap_or_else(|| panic!("no {action} repair in {doc}"))
    };
    for entry in listed {
        for key in ["id", "action", "target", "outcome", "detail"] {
            assert!(entry.get(key).is_some(), "repair lacks {key}: {entry}");
        }
    }
    assert_eq!(repair("mark-stopped")["outcome"], "applied", "{doc}");
    assert_eq!(repair("mark-stopped")["id"], "session.gone");
    assert_eq!(repair("delete-temp-file")["outcome"], "applied", "{doc}");
    let status = |id: &str| {
        recheck
            .iter()
            .find(|c| c.id == id)
            .unwrap_or_else(|| panic!("no {id} in {recheck:?}"))
            .status
    };
    assert_eq!(status("session.gone"), CheckStatus::Ok, "re-check: {doc}");
    assert_eq!(status("session.temp-leftover"), CheckStatus::Ok);
    assert_eq!(fx.receipt().status, SessionStatus::Stopped);
    assert!(!old.exists(), "the old temp file is deleted");
    assert!(young.exists(), "a temp file younger than 60 s is kept");
    assert!(wt.is_dir());
}

/// Spec scenario "A stale discovery file is rewritten for a live session":
/// each agent's pane index comes from the surface its worktree owns.
#[test]
fn a_live_sessions_deleted_discovery_file_is_rewritten() {
    use crate::session::SessionStatus;
    let fx = SessionRepo::new();
    let a = fx.add_worktree("feat/a", "a");
    let b = fx.add_worktree("feat/b", "b");
    fx.write_receipt(
        SessionStatus::Active,
        &[("feat/a", &a), ("feat/b", &b)],
        None,
    );
    std::fs::remove_file(fx.discovery_file()).unwrap();
    // Positions swapped from record order, so an index taken from the record
    // instead of the surfaces is caught.
    let backend = crate::terminal::fake::FakeBackend::new()
        .with_surface(fx.name.as_str(), 0, Some(&b))
        .with_surface(fx.name.as_str(), 1, Some(&a));
    backend.script_session(
        fx.name.as_str(),
        true,
        crate::terminal::SessionLiveness::Alive,
    );

    let before = fx.session_checks(&backend);
    assert_eq!(
        session_check_by_id(&before, "session.discovery-stale").status,
        CheckStatus::Warn,
        "{before:?}"
    );

    let (repairs, recheck) = fix_session(&fx.root, fx.sessions_dir(), &backend);
    let rewrite = repairs
        .iter()
        .find(|r| r.action == "rewrite-discovery")
        .unwrap_or_else(|| panic!("no rewrite-discovery repair in {repairs:?}"));
    assert_eq!(rewrite.outcome, RepairOutcome::Applied, "{rewrite:?}");
    let discovery: crate::session::RepoSessionFile =
        serde_json::from_str(&std::fs::read_to_string(fx.discovery_file()).unwrap()).unwrap();
    let receipt = fx.receipt();
    assert_eq!(discovery.agents.len(), receipt.worktrees.len());
    for agent in &discovery.agents {
        assert!(
            receipt
                .worktrees
                .iter()
                .any(|w| w.worktree_path.as_path() == agent.worktree_path),
            "{agent:?}"
        );
    }
    let index_of = |path: &Path| {
        discovery
            .agents
            .iter()
            .find(|agent| agent.worktree_path == path)
            .unwrap_or_else(|| panic!("no agent for {} in {discovery:?}", path.display()))
            .pane_index
    };
    assert_eq!(index_of(&a), 1, "{discovery:?}");
    assert_eq!(index_of(&b), 0, "{discovery:?}");
    assert_eq!(
        session_check_by_id(&recheck, "session.discovery-stale").status,
        CheckStatus::Ok
    );
}

/// Spec scenario "No process is started or stopped": an unreachable broker
/// is reported only; `--fix` touches no surface and starts no broker.
#[test]
fn fix_starts_and_signals_nothing_for_an_unreachable_broker() {
    use crate::session::SessionStatus;
    let fx = SessionRepo::new();
    let a = fx.add_worktree("feat/a", "a");
    let port = free_port();
    fx.write_receipt(SessionStatus::Active, &[("feat/a", &a)], Some(port));
    let backend =
        crate::terminal::fake::FakeBackend::new().with_surface(fx.name.as_str(), 0, Some(&a));
    backend.script_session(
        fx.name.as_str(),
        true,
        crate::terminal::SessionLiveness::Alive,
    );

    let (repairs, recheck) = fix_session(&fx.root, fx.sessions_dir(), &backend);

    let ops = backend.operations();
    assert!(
        ops.iter()
            .all(|op| matches!(op, crate::terminal::fake::Operation::ListSurfaces(_))),
        "--fix only reads the surfaces: {ops:?}"
    );
    assert!(
        std::net::TcpStream::connect(("127.0.0.1", port)).is_err(),
        "no broker was started on the recorded port"
    );
    assert_eq!(fx.receipt().status, SessionStatus::Active);
    let unreachable = session_check_by_id(&recheck, "session.broker-unreachable");
    assert_eq!(unreachable.status, CheckStatus::Warn, "{recheck:?}");
    let remedy = unreachable.remedy.as_deref().unwrap_or_default();
    assert!(
        remedy.contains("git paw pause") && remedy.contains("git paw start"),
        "{remedy}"
    );
    assert!(
        repairs.iter().all(|r| r.id != "session.broker-unreachable"),
        "the broker drift is report-only: {repairs:?}"
    );
}

/// Serves `GET /status` claiming to be another repository's broker, with a
/// control sequence in the reported root, for as long as the test runs.
fn foreign_broker() -> u16 {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut buf = [0u8; 1024];
            let _ = stream.read(&mut buf);
            let body = r#"{"git_paw":true,"repo_root":"/some/other/repository\u001b[2Kspoof"}"#;
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
                 Connection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    port
}

/// Spec scenarios "A broker serving another repository fails the check" and
/// "No session is informational".
#[test]
fn a_foreign_broker_fails_and_no_session_is_informational() {
    use crate::session::SessionStatus;
    let fx = SessionRepo::new();
    let backend = crate::terminal::fake::FakeBackend::new();

    let none = fx.session_checks(&backend);
    assert_eq!(none.len(), 1, "{none:?}");
    assert_eq!(none[0].status, CheckStatus::Ok);
    assert!(none[0].detail.contains("no session"), "{none:?}");

    let wt = fx.add_worktree("feat/f", "f");
    fx.write_receipt(
        SessionStatus::Stopped,
        &[("feat/f", &wt)],
        Some(foreign_broker()),
    );
    let checks = fx.session_checks(&backend);
    let foreign = session_check_by_id(&checks, "session.broker-foreign");
    assert_eq!(foreign.status, CheckStatus::Fail, "{checks:?}");
    assert!(
        foreign
            .remedy
            .as_deref()
            .is_some_and(|r| r.contains("[broker] port")),
        "{foreign:?}"
    );
    assert!(
        foreign.detail.contains("/some/other/repository") && !foreign.detail.contains('\u{1b}'),
        "the reported repository is shown without control characters: {:?}",
        foreign.detail
    );
    assert_ne!(exit_code(&checks), 0, "a ✗ exits non-zero");
}

/// Spec scenario "Doctor does not mutate state": observing a drifted session
/// changes nothing under `.git-paw/`, no session file and no worktree
/// registration, and the report carries no repairs.
#[test]
fn doctor_without_fix_is_read_only_over_a_drifted_session() {
    use crate::session::SessionStatus;
    let fx = SessionRepo::new();
    let gone = fx.add_worktree("feat/x", "x");
    fx.write_receipt(SessionStatus::Active, &[("feat/x", &gone)], None);
    std::fs::remove_dir_all(&gone).unwrap();
    fx.temp_file("1.0", std::time::Duration::from_secs(3600));
    std::fs::remove_file(fx.discovery_file()).unwrap();

    let paw_before = tree_bytes(&fx.root.join(".git-paw"));
    let sessions_before = tree_bytes(fx.sessions_dir());
    let worktrees_before = git(&fx.root, &["worktree", "list", "--porcelain"]);

    let checks = fx.session_checks(&crate::terminal::fake::FakeBackend::new());
    assert_eq!(
        session_check_by_id(&checks, "session.gone").status,
        CheckStatus::Warn,
        "drift is present: {checks:?}"
    );
    let doc = json_document(&checks, None);
    assert!(
        doc.get("repairs") == Some(&serde_json::Value::Null),
        "repairs is null without --fix: {doc}"
    );

    assert_eq!(tree_bytes(&fx.root.join(".git-paw")), paw_before);
    assert_eq!(tree_bytes(fx.sessions_dir()), sessions_before);
    assert_eq!(
        git(&fx.root, &["worktree", "list", "--porcelain"]),
        worktrees_before
    );
}

/// Spec scenario "A detected matrix CLI shows its tier and version", over a
/// synthetic row: ✓ naming the tier, version and date; a custom CLI is not
/// in the matrix; an unaudited roster CLI says so.
#[test]
fn support_checks_name_tier_and_version() {
    use crate::agent_cli::{LifecycleStep, StepStatus, SupportRow};
    let mut row = SupportRow {
        verified_version: Some("1.4.0"),
        verified_on: Some("2026-12-01"),
        steps: [StepStatus::Verified; 12],
        ..SupportRow::UNAUDITED
    };
    row.steps[LifecycleStep::Usage.index()] = StepStatus::Gap("no usage source");
    let clis = [
        CliProbe {
            name: "tool".to_string(),
            custom: false,
        },
        CliProbe {
            name: "my-agent".to_string(),
            custom: true,
        },
        CliProbe {
            name: "fresh".to_string(),
            custom: false,
        },
    ];
    let entries = support_entries_with(&clis, |n| (n == "tool").then_some(row));
    assert_eq!(entries[0].tier, Some("supported"));
    assert_eq!(entries[1].tier, None);
    assert!(entries[1].custom);
    let checks = check_support_entries(entries);
    assert_eq!(checks[0].id, "clis.support-tool");
    assert_eq!(checks[0].status, CheckStatus::Ok);
    assert!(checks[0].detail.contains("supported") && checks[0].detail.contains("1.4.0"));
    assert!(checks[1].detail.contains("not in the support matrix"));
    assert!(checks[2].detail.contains("not yet audited"));
}
