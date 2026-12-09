use super::*;
use tempfile::TempDir;

fn write_file(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, content).unwrap();
}

#[test]
#[allow(clippy::too_many_lines)] // one row per folded backward-compat fixture
fn absent_optional_config_resolves_to_defaults() {
    // Backward-compat contract: a config that omits an optional section or
    // field loads without error and the missing piece resolves to its
    // documented default / None. One row per (formerly per-era) fixture;
    // each closure asserts exactly what its original fixture asserted. A
    // new optional section adds a row, not a fixture.
    type Check = fn(&PawConfig);
    let cases: &[(&str, &str, Check)] = &[
        (
            "no [supervisor] section (with [broker] + [logging]) → supervisor None; default_cli + broker.enabled parse",
            "default_cli = \"claude\"\n\
                 mouse = true\n\
                 [broker]\n\
                 enabled = true\n\
                 [logging]\n\
                 enabled = false\n",
            |c| {
                assert_eq!(c.default_cli.as_deref(), Some("claude"));
                assert!(c.broker.enabled);
                assert!(c.supervisor.is_none());
            },
        ),
        (
            "no [supervisor] / [supervisor.auto_approve] (with [broker]) → supervisor None; broker.enabled",
            "default_cli = \"claude\"\nmouse = true\n[broker]\nenabled = true\n",
            |c| {
                assert!(c.supervisor.is_none());
                assert!(c.broker.enabled);
            },
        ),
        (
            "[supervisor] without approval key → supervisor.approval None",
            "[supervisor]\n\
                 enabled = true\n\
                 cli = \"claude\"\n\
                 test_command = \"just check\"\n\
                 agent_approval = \"full-auto\"\n",
            |c| {
                let supervisor = c.supervisor.as_ref().unwrap();
                assert_eq!(supervisor.approval, None);
            },
        ),
        (
            "[supervisor] without learnings field → learnings false; learnings_config.flush_interval_seconds default 60",
            "default_cli = \"claude\"\n\
                 [supervisor]\n\
                 enabled = true\n\
                 agent_approval = \"auto\"\n",
            |c| {
                let supervisor = c.supervisor.as_ref().unwrap();
                assert!(!supervisor.learnings);
                assert_eq!(supervisor.learnings_config.flush_interval_seconds, 60);
            },
        ),
        (
            "[supervisor] without [supervisor.common_dev_allowlist] → table undeclared",
            "[supervisor]\n\
                 enabled = true\n\
                 cli = \"claude\"\n\
                 test_command = \"just check\"\n\
                 agent_approval = \"auto\"\n\
                 [supervisor.conflict]\n\
                 window_seconds = 60\n",
            |c| {
                assert!(c.supervisor.is_some());
                assert!(!c.to_toml().unwrap().contains("common_dev_allowlist"));
            },
        ),
        (
            "no [governance] section → governance == default; all path fields None",
            "default_cli = \"claude\"\n\
                 mouse = true\n\
                 [broker]\n\
                 enabled = true\n\
                 [supervisor]\n\
                 enabled = true\n\
                 [specs]\n\
                 dir = \"specs\"\n\
                 type = \"openspec\"\n\
                 [clis.foo]\n\
                 command = \"/bin/foo\"\n",
            |c| {
                assert_eq!(c.governance, GovernanceConfig::default());
                assert!(c.governance.adr.is_none());
                assert!(c.governance.test_strategy.is_none());
                assert!(c.governance.security.is_none());
                assert!(c.governance.dod.is_none());
                assert!(c.governance.constitution.is_none());
                assert!(c.governance.readme.is_none());
                assert!(c.governance.docs.is_none());
            },
        ),
        (
            "[dashboard] without broker_log table → show_message_log true, broker_log == default",
            "[dashboard]\nshow_message_log = true\n",
            |c| {
                let dashboard = c.dashboard.as_ref().unwrap();
                assert!(dashboard.show_message_log);
                assert_eq!(dashboard.broker_log, BrokerLogConfig::default());
            },
        ),
        (
            "no [layout] section → layout None; border affordances enabled",
            "default_cli = \"claude\"\nmouse = true\n\n[broker]\nenabled = true\nport = 9119\n\n[supervisor]\nenabled = true\n",
            |c| {
                assert!(c.layout.is_none());
                assert!(c.border_affordances_enabled());
            },
        ),
        (
            "no worktree_placement field → resolves to Sibling",
            "default_cli = \"claude\"\nmouse = true\n[broker]\nenabled = true\n",
            |c| {
                assert_eq!(c.worktree_placement(), WorktreePlacement::Sibling);
            },
        ),
    ];

    for (label, toml, check) in cases {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("config.toml");
        write_file(&path, toml);
        let config = load_config_file(&path)
            .unwrap_or_else(|e| panic!("{label}: load failed: {e}"))
            .unwrap_or_else(|| panic!("{label}: config was None"))
            .config;
        check(&config);
    }
}

// --- Parsing behavior ---

#[test]
fn parses_config_with_all_fields() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(
        &path,
        r#"
default_cli = "claude"
mouse = false
default_spec_cli = "gemini"
branch_prefix = "spec/"

[clis.my-agent]
command = "/usr/local/bin/my-agent"
display_name = "My Agent"

[clis.local-llm]
command = "ollama-code"

[presets.backend]
branches = ["feature/api", "fix/db"]
cli = "claude"

[specs]
dir = "my-specs"
type = "openspec"

[logging]
enabled = true
"#,
    );

    let config = load_config_file(&path).unwrap().unwrap().config;
    assert_eq!(config.default_cli.as_deref(), Some("claude"));
    assert_eq!(config.mouse, Some(false));
    assert_eq!(config.default_spec_cli.as_deref(), Some("gemini"));
    assert_eq!(config.branch_prefix.as_deref(), Some("spec/"));
    assert_eq!(config.clis.len(), 2);
    assert_eq!(
        config.clis["my-agent"].display_name.as_deref(),
        Some("My Agent")
    );
    assert_eq!(config.clis["local-llm"].command, "ollama-code");
    assert_eq!(config.presets["backend"].cli, "claude");
    assert_eq!(
        config.presets["backend"].branches,
        vec!["feature/api", "fix/db"]
    );
    let specs = config.specs.unwrap();
    assert_eq!(specs.dir.as_deref(), Some("my-specs"));
    assert_eq!(specs.spec_type.as_deref(), Some("openspec"));
    let logging = config.logging.unwrap();
    assert!(logging.enabled);
}

#[test]
fn all_fields_are_optional() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(&path, "default_cli = \"gemini\"\n");

    let config = load_config_file(&path).unwrap().unwrap().config;
    assert_eq!(config.default_cli.as_deref(), Some("gemini"));
    assert_eq!(config.mouse, None);
    assert!(config.clis.is_empty());
    assert!(config.presets.is_empty());
}

#[test]
fn returns_defaults_when_no_files_exist() {
    let tmp = TempDir::new().unwrap();
    let global_path = tmp.path().join("nonexistent").join("config.toml");
    let repo_root = tmp.path().join("repo");
    fs::create_dir_all(&repo_root).unwrap();

    let config = load_config_from(&global_path, &repo_root).unwrap().config;
    assert_eq!(config.default_cli, None);
    assert_eq!(config.mouse, None);
    assert!(config.clis.is_empty());
    assert!(config.presets.is_empty());
}

#[test]
fn reports_error_for_invalid_toml() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("bad.toml");
    write_file(&path, "this is not [valid toml");

    let err = load_config_file(&path).unwrap_err();
    assert!(err.to_string().contains("bad.toml"));
}

// --- Merge behavior (through file I/O) ---

#[test]
fn repo_config_overrides_global_scalars() {
    let tmp = TempDir::new().unwrap();
    let global_path = tmp.path().join("global").join("config.toml");
    let repo_root = tmp.path().join("repo");
    fs::create_dir_all(&repo_root).unwrap();

    write_file(&global_path, "default_cli = \"claude\"\nmouse = true\n");
    write_file(
        &repo_config_path(&repo_root),
        "default_cli = \"gemini\"\n", // mouse intentionally absent
    );

    let config = load_config_from(&global_path, &repo_root).unwrap().config;
    assert_eq!(config.default_cli.as_deref(), Some("gemini")); // repo wins
    assert_eq!(config.mouse, Some(true)); // global preserved when repo absent
}

#[test]
fn repo_config_merges_cli_maps() {
    let tmp = TempDir::new().unwrap();
    let global_path = tmp.path().join("global").join("config.toml");
    let repo_root = tmp.path().join("repo");
    fs::create_dir_all(&repo_root).unwrap();

    write_file(&global_path, "[clis.agent-a]\ncommand = \"/bin/a\"\n");
    write_file(
        &repo_config_path(&repo_root),
        "[clis.agent-b]\ncommand = \"/bin/b\"\n",
    );

    let config = load_config_from(&global_path, &repo_root).unwrap().config;
    assert_eq!(config.clis.len(), 2);
    assert!(config.clis.contains_key("agent-a"));
    assert!(config.clis.contains_key("agent-b"));
}

#[test]
fn repo_cli_overrides_global_cli_with_same_name() {
    let tmp = TempDir::new().unwrap();
    let global_path = tmp.path().join("global").join("config.toml");
    let repo_root = tmp.path().join("repo");
    fs::create_dir_all(&repo_root).unwrap();

    write_file(&global_path, "[clis.my-agent]\ncommand = \"/old/path\"\n");
    write_file(
        &repo_config_path(&repo_root),
        "[clis.my-agent]\ncommand = \"/new/path\"\ndisplay_name = \"Overridden\"\n",
    );

    let config = load_config_from(&global_path, &repo_root).unwrap().config;
    assert_eq!(config.clis["my-agent"].command, "/new/path");
    assert_eq!(
        config.clis["my-agent"].display_name.as_deref(),
        Some("Overridden")
    );
}

#[test]
fn load_config_from_reads_global_file_when_no_repo() {
    let tmp = TempDir::new().unwrap();
    let global_path = tmp.path().join("global").join("config.toml");
    let repo_root = tmp.path().join("repo");
    fs::create_dir_all(&repo_root).unwrap();

    write_file(&global_path, "default_cli = \"claude\"\nmouse = false\n");
    // No .git-paw/config.toml in repo_root

    let config = load_config_from(&global_path, &repo_root).unwrap().config;
    assert_eq!(config.default_cli.as_deref(), Some("claude"));
    assert_eq!(config.mouse, Some(false));
}

#[test]
fn load_config_from_reads_repo_file_when_no_global() {
    let tmp = TempDir::new().unwrap();
    let global_path = tmp.path().join("nonexistent").join("config.toml");
    let repo_root = tmp.path().join("repo");
    fs::create_dir_all(&repo_root).unwrap();

    write_file(&repo_config_path(&repo_root), "default_cli = \"codex\"\n");

    let config = load_config_from(&global_path, &repo_root).unwrap().config;
    assert_eq!(config.default_cli.as_deref(), Some("codex"));
}

// --- Preset behavior ---

#[test]
fn preset_accessible_by_name() {
    let tmp = TempDir::new().unwrap();
    let global_path = tmp.path().join("global").join("config.toml");
    let repo_root = tmp.path().join("repo");
    fs::create_dir_all(&repo_root).unwrap();

    write_file(
        &repo_config_path(&repo_root),
        "[presets.backend]\nbranches = [\"feat/api\", \"fix/db\"]\ncli = \"claude\"\n",
    );

    let config = load_config_from(&global_path, &repo_root).unwrap().config;
    let preset = config.get_preset("backend").unwrap();
    assert_eq!(preset.cli, "claude");
    assert_eq!(preset.branches, vec!["feat/api", "fix/db"]);
}

#[test]
fn preset_returns_none_when_not_in_config() {
    let tmp = TempDir::new().unwrap();
    let global_path = tmp.path().join("config.toml");
    write_file(&global_path, "default_cli = \"claude\"\n");

    let config = load_config_file(&global_path).unwrap().unwrap().config;
    assert!(config.get_preset("nonexistent").is_none());
}

// --- add_custom_cli behavior ---

#[test]
fn add_cli_writes_to_config_file() {
    let tmp = TempDir::new().unwrap();
    let config_path = tmp.path().join("git-paw").join("config.toml");

    // Add a CLI with an absolute path (no PATH resolution needed)
    add_custom_cli_to(
        &config_path,
        "my-agent",
        "/usr/local/bin/my-agent",
        Some("My Agent"),
    )
    .unwrap();

    // Verify by loading the file back
    let config = load_config_file(&config_path).unwrap().unwrap().config;
    assert_eq!(config.clis.len(), 1);
    assert_eq!(config.clis["my-agent"].command, "/usr/local/bin/my-agent");
    assert_eq!(
        config.clis["my-agent"].display_name.as_deref(),
        Some("My Agent")
    );
}

#[test]
fn add_cli_preserves_existing_entries() {
    let tmp = TempDir::new().unwrap();
    let config_path = tmp.path().join("git-paw").join("config.toml");

    add_custom_cli_to(&config_path, "first", "/bin/first", None).unwrap();
    add_custom_cli_to(&config_path, "second", "/bin/second", None).unwrap();

    let config = load_config_file(&config_path).unwrap().unwrap().config;
    assert_eq!(config.clis.len(), 2);
    assert!(config.clis.contains_key("first"));
    assert!(config.clis.contains_key("second"));
}

#[test]
fn add_cli_errors_when_command_not_on_path() {
    let tmp = TempDir::new().unwrap();
    let config_path = tmp.path().join("config.toml");

    let err =
        add_custom_cli_to(&config_path, "bad", "surely-nonexistent-binary-xyz", None).unwrap_err();
    assert!(err.to_string().contains("not found on PATH"));
}

// --- remove_custom_cli behavior ---

#[test]
fn remove_cli_deletes_entry_from_config_file() {
    let tmp = TempDir::new().unwrap();
    let config_path = tmp.path().join("git-paw").join("config.toml");

    // Set up: add two CLIs
    add_custom_cli_to(&config_path, "keep-me", "/bin/keep", None).unwrap();
    add_custom_cli_to(&config_path, "remove-me", "/bin/remove", None).unwrap();

    // Act: remove one
    remove_custom_cli_from(&config_path, "remove-me").unwrap();

    // Verify: only the kept CLI remains
    let config = load_config_file(&config_path).unwrap().unwrap().config;
    assert_eq!(config.clis.len(), 1);
    assert!(config.clis.contains_key("keep-me"));
    assert!(!config.clis.contains_key("remove-me"));
}

#[test]
fn remove_nonexistent_cli_returns_cli_not_found_error() {
    let tmp = TempDir::new().unwrap();
    let config_path = tmp.path().join("config.toml");
    // Empty config file
    write_file(&config_path, "");

    let err = remove_custom_cli_from(&config_path, "nonexistent").unwrap_err();
    match err {
        PawError::CliNotFound(name) => assert_eq!(name, "nonexistent"),
        other => panic!("expected CliNotFound, got: {other}"),
    }
}

#[test]
fn remove_cli_from_empty_config_returns_error() {
    let tmp = TempDir::new().unwrap();
    let config_path = tmp.path().join("config.toml");
    // No file at all

    let err = remove_custom_cli_from(&config_path, "ghost").unwrap_err();
    match err {
        PawError::CliNotFound(name) => assert_eq!(name, "ghost"),
        other => panic!("expected CliNotFound, got: {other}"),
    }
}

// --- Round-trip: config survives write + read ---

// --- default_spec_cli behavior ---

#[test]
fn parses_default_spec_cli_when_present() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(&path, "default_spec_cli = \"claude\"\n");

    let config = load_config_file(&path).unwrap().unwrap().config;
    assert_eq!(config.default_spec_cli.as_deref(), Some("claude"));
}

#[test]
fn default_spec_cli_defaults_to_none() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(&path, "default_cli = \"claude\"\n");

    let config = load_config_file(&path).unwrap().unwrap().config;
    assert_eq!(config.default_spec_cli, None);
}

#[test]
fn repo_overrides_global_default_spec_cli() {
    let tmp = TempDir::new().unwrap();
    let global_path = tmp.path().join("global").join("config.toml");
    let repo_root = tmp.path().join("repo");
    fs::create_dir_all(&repo_root).unwrap();

    write_file(&global_path, "default_spec_cli = \"claude\"\n");
    write_file(
        &repo_config_path(&repo_root),
        "default_spec_cli = \"gemini\"\n",
    );

    let config = load_config_from(&global_path, &repo_root).unwrap().config;
    assert_eq!(config.default_spec_cli.as_deref(), Some("gemini"));
}

#[test]
fn global_default_spec_cli_preserved_when_repo_absent() {
    let tmp = TempDir::new().unwrap();
    let global_path = tmp.path().join("global").join("config.toml");
    let repo_root = tmp.path().join("repo");
    fs::create_dir_all(&repo_root).unwrap();

    write_file(&global_path, "default_spec_cli = \"claude\"\n");

    let config = load_config_from(&global_path, &repo_root).unwrap().config;
    assert_eq!(config.default_spec_cli.as_deref(), Some("claude"));
}

// --- Round-trip: config survives write + read ---

#[test]
fn config_survives_save_and_load() {
    let tmp = TempDir::new().unwrap();
    let config_path = tmp.path().join("config.toml");

    let original = PawConfig {
        default_cli: Some("claude".into()),
        default_spec_cli: None,
        default_mode: Some(crate::config::DefaultMode::Coordinated),
        default_profile: None,
        branch_prefix: None,
        mouse: Some(true),
        clis: HashMap::from([(
            "test".into(),
            CustomCli {
                command: "/bin/test".into(),
                display_name: Some("Test CLI".into()),
                submit_delay_ms: None,
                settings_path: None,
                approval_args: HashMap::new(),
                prompt_profile: None,
                session_id_args: None,
                resume_args: None,
                mcp: None,
                headless_args: None,
                family: None,
                args: None,
                sandbox: None,
                sandbox_args: None,
                inherit_operator_config: false,
            },
        )]),
        presets: HashMap::from([(
            "dev".into(),
            Preset {
                branches: vec!["main".into()],
                cli: "claude".into(),
            },
        )]),
        profiles: std::collections::BTreeMap::new(),
        specs: None,
        logging: None,
        dashboard: None,
        broker: BrokerConfig::default(),
        supervisor: None,
        governance: GovernanceConfig::default(),
        layout: None,
        opsx: None,
        mcp: McpConfig::default(),
        worktree_placement: Some(WorktreePlacement::Child),
        docs_base_url: Some("https://docs.example.test".into()),
        finish: Some(FinishConfig {
            strategy: Some(FinishStrategy::MergeCommit),
        }),
        worktree: None,
    };

    save_config_to(&config_path, &original).unwrap();
    let loaded = load_config_file(&config_path).unwrap().unwrap().config;
    assert_eq!(original, loaded);
}

// --- CustomCli approval_args (supervisor-native-auto-mode) ---

#[test]
fn custom_cli_approval_args_parses_and_round_trips() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(
        &path,
        "[clis.mycli]\n\
             command = \"mycli\"\n\
             approval_args = { \"full-auto\" = \"--yolo\" }\n",
    );

    let config = load_config_file(&path).unwrap().unwrap().config;
    let cli = config.clis.get("mycli").expect("mycli entry");
    assert_eq!(
        cli.approval_args.get("full-auto").map(String::as_str),
        Some("--yolo")
    );

    let round_trip_path = tmp.path().join("round-trip.toml");
    save_config_to(&round_trip_path, &config).unwrap();
    let reloaded = load_config_file(&round_trip_path).unwrap().unwrap().config;
    assert_eq!(reloaded.clis, config.clis);
}

// --- CustomCli settings_path (remove-inert-permission-seeding D5:
// `core-memory-isolation` keys off this field's parent directory, so it
// must keep parsing and round-tripping independent of the removed
// seeding). ---

#[test]
fn custom_cli_settings_path_parses_and_round_trips() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(
        &path,
        "[clis.claude-oss]\n\
             command = \"claude-oss\"\n\
             settings_path = \"~/.claude-oss/settings.json\"\n",
    );

    let config = load_config_file(&path).unwrap().unwrap().config;
    let cli = config.clis.get("claude-oss").expect("claude-oss entry");
    assert_eq!(
        cli.settings_path.as_deref(),
        Some("~/.claude-oss/settings.json")
    );

    let round_trip_path = tmp.path().join("round-trip.toml");
    save_config_to(&round_trip_path, &config).unwrap();
    let reloaded = load_config_file(&round_trip_path).unwrap().unwrap().config;
    assert_eq!(reloaded.clis, config.clis);
}

/// `cli-provider` scenario "An existing config round-trips without the key".
#[test]
fn an_existing_config_round_trips_without_the_inherit_operator_config_key() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(
        &path,
        "[clis.opus]\n\
             command = \"claude\"\n\
             family = \"claude\"\n\
             args = \"--model opus\"\n",
    );

    let config = load_config_file(&path).unwrap().unwrap().config;
    assert!(!config.clis["opus"].inherit_operator_config);

    let round_trip_path = tmp.path().join("round-trip.toml");
    save_config_to(&round_trip_path, &config).unwrap();
    let written = std::fs::read_to_string(&round_trip_path).unwrap();
    assert!(
        !written.contains("inherit_operator_config"),
        "an unset opt-out must not be written, got:\n{written}"
    );
}

#[test]
fn inherit_operator_config_parses_and_round_trips() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(
        &path,
        "[clis.claude]\ncommand = \"claude\"\ninherit_operator_config = true\n",
    );

    let config = load_config_file(&path).unwrap().unwrap().config;
    assert!(config.clis["claude"].inherit_operator_config);
    let round_trip_path = tmp.path().join("round-trip.toml");
    save_config_to(&round_trip_path, &config).unwrap();
    let reloaded = load_config_file(&round_trip_path).unwrap().unwrap().config;
    assert_eq!(reloaded.clis, config.clis);
}

#[test]
fn custom_cli_without_approval_args_parses_unchanged() {
    // A pre-v0.11.0 [clis.<name>] entry — no approval_args key — must
    // load without error and leave the map empty.
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(&path, "[clis.mycli]\ncommand = \"mycli\"\n");

    let config = load_config_file(&path).unwrap().unwrap().config;
    let cli = config.clis.get("mycli").expect("mycli entry");
    assert!(cli.approval_args.is_empty());
}

#[test]
fn custom_cli_empty_approval_args_omitted_on_serialize() {
    let cli = CustomCli {
        command: "mycli".into(),
        display_name: None,
        submit_delay_ms: None,
        settings_path: None,
        approval_args: HashMap::new(),
        prompt_profile: None,
        session_id_args: None,
        resume_args: None,
        mcp: None,
        headless_args: None,
        family: None,
        args: None,
        sandbox: None,
        sandbox_args: None,
        inherit_operator_config: false,
    };
    let serialized = crate::config::wire::test_support::to_toml_pretty(&cli).unwrap();
    assert!(
        !serialized.contains("approval_args"),
        "empty approval_args must not serialize, got:\n{serialized}"
    );
}

#[test]
fn custom_cli_invalid_approval_args_key_rejected() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(
        &path,
        "[clis.mycli]\n\
             command = \"mycli\"\n\
             approval_args = { \"yolo-mode\" = \"--x\" }\n",
    );

    let err = load_config_file(&path).unwrap_err();
    assert!(
        err.to_string().contains("yolo-mode"),
        "error should name the invalid key, got: {err}"
    );
}

#[test]
fn custom_cli_empty_command_rejected_naming_the_entry() {
    // `command` is what the pane launches; a blank one would quote to an
    // empty shell word and fail with a "command not found" naming nothing.
    for blank in ["", "   "] {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("config.toml");
        write_file(&path, &format!("[clis.mycli]\ncommand = \"{blank}\"\n"));

        let err = load_config_file(&path).unwrap_err();
        assert!(
            err.to_string().contains("mycli"),
            "error should name the offending entry, got: {err}"
        );
    }
}

#[test]
fn custom_cli_non_empty_command_still_loads() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(&path, "[clis.mycli]\ncommand = \"mycli\"\n");

    let config = load_config_file(&path).unwrap().unwrap().config;
    assert_eq!(
        config.clis.get("mycli").map(|c| c.command.as_str()),
        Some("mycli")
    );
}

// --- Gap #1: Parse [specs] section with populated fields ---

#[test]
fn parses_specs_section_with_populated_fields() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(&path, "[specs]\ndir = \"my-specs\"\ntype = \"openspec\"\n");

    let config = load_config_file(&path).unwrap().unwrap().config;
    let specs = config.specs.unwrap();
    assert_eq!(specs.dir.as_deref(), Some("my-specs"));
    assert_eq!(specs.spec_type.as_deref(), Some("openspec"));
}

// --- [logging] section: fields, defaults, rejected and ignored keys ---

#[test]
fn logging_section_resolves_each_field() {
    // (case, toml, expected (enabled, captures_terminal, retain_sessions); None = no section)
    for (case, toml, expected) in [
        (
            "all fields",
            "[logging]\nenabled = true\ncapture_terminal = false\nretain_sessions = 5\n",
            Some((true, false, Some(5))),
        ),
        (
            "only enabled",
            "[logging]\nenabled = true\n",
            Some((true, true, None)),
        ),
        (
            "legacy log_dir key is ignored",
            "[logging]\nenabled = true\nlog_dir = \".git-paw/logs\"\n",
            Some((true, true, None)),
        ),
        ("no section", "default_cli = \"claude\"\n", None),
    ] {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("config.toml");
        write_file(&path, toml);

        let config = load_config_file(&path).unwrap().unwrap().config;
        let resolved = config.logging.map(|l| {
            (
                l.enabled,
                l.captures_terminal(),
                l.retain_sessions.map(std::num::NonZeroU32::get),
            )
        });
        assert_eq!(resolved, expected, "{case}");
    }
}

#[test]
fn zero_retention_is_rejected_naming_the_field() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(&path, "[logging]\nenabled = true\nretain_sessions = 0\n");

    let err = load_config_file(&path).unwrap_err().to_string();
    assert!(err.contains("retain_sessions"), "{err}");
}

// --- Gap #3: Round-trip with specs and logging populated ---

#[test]
fn round_trip_with_specs_and_logging() {
    let tmp = TempDir::new().unwrap();
    let config_path = tmp.path().join("config.toml");

    let original = PawConfig {
        specs: Some(SpecsConfig {
            wave: None,
            dir: Some("specs".into()),
            spec_type: Some("openspec".into()),
        }),
        logging: Some(LoggingConfig {
            enabled: true,
            capture_terminal: Some(false),
            retain_sessions: std::num::NonZeroU32::new(3),
        }),
        ..Default::default()
    };

    save_config_to(&config_path, &original).unwrap();
    let loaded = load_config_file(&config_path).unwrap().unwrap().config;
    assert_eq!(original, loaded);
    assert_eq!(loaded.specs.unwrap().dir.as_deref(), Some("specs"));
    assert!(loaded.logging.unwrap().enabled);
}

// --- Gap #4: Generated config is valid TOML ---

#[test]
fn generated_default_config_is_valid_toml() {
    let raw = generate_default_config();
    let stripped: String = raw
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .collect::<Vec<&str>>()
        .join("\n");

    let parsed: Result<PawConfig, _> = crate::config::wire::test_support::parse_config(&stripped);
    assert!(
        parsed.is_ok(),
        "generated config with comments stripped should be valid TOML, got: {:?}",
        parsed.unwrap_err()
    );
}

// --- Gap #5: branch_prefix merge ---

#[test]
fn branch_prefix_repo_overrides_global() {
    let tmp = TempDir::new().unwrap();
    let global_path = tmp.path().join("global").join("config.toml");
    let repo_root = tmp.path().join("repo");
    fs::create_dir_all(&repo_root).unwrap();

    write_file(&global_path, "branch_prefix = \"feat/\"\n");
    write_file(&repo_config_path(&repo_root), "branch_prefix = \"spec/\"\n");

    let config = load_config_from(&global_path, &repo_root).unwrap().config;
    assert_eq!(config.branch_prefix.as_deref(), Some("spec/"));
}

#[test]
fn generated_default_config_contains_commented_examples() {
    let output = generate_default_config();
    assert!(
        output.contains("default_spec_cli"),
        "should contain default_spec_cli"
    );
    assert!(
        output.contains("branch_prefix"),
        "should contain branch_prefix"
    );
    assert!(output.contains("[specs]"), "should contain [specs]");
    assert!(output.contains("[logging]"), "should contain [logging]");
    assert!(output.contains("[broker]"), "should contain [broker]");
    // `cli-provider-record` task 2.4: the new [clis] fields are documented,
    // commented out.
    assert!(output.contains("\n# family = \"claude\""), "{output}");
    assert!(output.contains("\n# args = \"--model sonnet\""), "{output}");
    assert!(!output.lines().any(|l| l.starts_with("family")));
    assert!(!output.lines().any(|l| l.starts_with("args")));
}

#[test]
fn generated_default_config_contains_child_worktree_placement() {
    let output = generate_default_config();
    assert!(
        output.contains("worktree_placement = \"child\""),
        "generated config must set child worktree placement for new repos"
    );
    // The line must be active (not commented) so it actually takes effect.
    let parsed: PawConfig =
        crate::config::wire::test_support::parse_config(&output).expect("generated config parses");
    assert_eq!(
        parsed.worktree_placement(),
        WorktreePlacement::Child,
        "generated config must resolve to child placement"
    );
}

// --- Template completeness (init-config-template-completeness) ---

/// Normalize a TOML table path to its section "family": parameterized
/// tables (`clis.<name>`, `presets.<name>`) collapse to their prefix,
/// while every other path (including sub-tables like `broker.watcher`) is
/// kept verbatim.
fn section_family(path: &str) -> String {
    for family in ["clis", "presets"] {
        if path == family || path.starts_with(&format!("{family}.")) {
            return family.to_string();
        }
    }
    path.to_string()
}

/// Return the TOML table path on a line when the line is a table header,
/// tolerating an optional leading `#` so commented template stanzas and
/// bare TOML examples are both recognized. Non-header lines return `None`.
fn table_header(line: &str) -> Option<String> {
    let trimmed = line.trim();
    let body = trimmed.strip_prefix('#').map_or(trimmed, str::trim_start);
    let inner = body.strip_prefix('[')?.strip_suffix(']')?;
    if inner.starts_with('[')
        || inner.is_empty()
        || inner.contains(' ')
        || inner.contains('=')
        || inner.contains('"')
    {
        return None;
    }
    Some(inner.to_string())
}

/// Section families that appear (commented) in the generated init template.
fn template_section_families() -> std::collections::BTreeSet<String> {
    generate_default_config()
        .lines()
        .filter_map(table_header)
        .map(|path| section_family(&path))
        .collect()
}

#[test]
fn generated_template_documents_the_added_sections() {
    let template = generate_default_config();
    // `[supervisor.auto_approve]` was in this list until the classifier was
    // retired. It is deliberately absent now — see
    // `default_template_omits_the_deprecated_auto_approval_tables`.
    for header in [
        "# [mcp]",
        "# [layout]",
        "# [broker.watcher]",
        "# [drive.learnings]",
        "# [governance]",
    ] {
        assert!(
            template.contains(header),
            "generated template should contain a commented stanza for {header}",
        );
    }
}

/// `orchestrator-skill-export` task 2.10: the `[supervisor.tell]` routing
/// comment places `/tell` and `/agents` in the orchestrator's own session,
/// not a supervisor pane the session no longer has.
#[test]
fn generated_template_routes_directives_through_the_orchestrators_session() {
    let template = generate_default_config();
    assert!(
        !template.contains("supervisor pane"),
        "the init config must not tell the user to type in a supervisor pane"
    );
    assert!(
        template.contains("types them in the orchestrator's own agent session"),
        "the routing comment must name the orchestrator's own session"
    );
}

#[test]
fn generated_template_covers_every_documented_config_section() {
    // Parity guard: every TOML table documented in the configuration
    // reference must have a corresponding commented stanza in the init
    // template, so the two cannot silently drift apart.
    //
    // DEPRECATED tables are the one exception, and must be: the reference
    // documents them precisely to tell users they have no effect and should
    // be removed, while the template must not seed a table that would then
    // warn on every load. Documenting a deprecation is the opposite of
    // offering it as a setting.
    // Version-1 tables, documented in the migration section and read
    // through migration, never written by the template.
    const DEPRECATED_SECTIONS: &[&str] = &["supervisor"];
    let reference = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("docs/src/configuration/README.md"),
    )
    .expect("configuration reference should be readable");

    let mut documented = std::collections::BTreeSet::new();
    let mut in_toml_fence = false;
    for line in reference.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            in_toml_fence = trimmed.starts_with("```toml");
            continue;
        }
        if in_toml_fence && let Some(path) = table_header(line) {
            documented.insert(section_family(&path));
        }
    }
    assert!(
        !documented.is_empty(),
        "expected to extract documented config sections from the reference",
    );

    let template = template_section_families();
    let missing: Vec<_> = documented
        .difference(&template)
        .filter(|s| {
            !DEPRECATED_SECTIONS
                .iter()
                .any(|d| s == d || s.starts_with(&format!("{d}.")))
        })
        .cloned()
        .collect();
    assert!(
        missing.is_empty(),
        "config sections documented in the reference but missing a commented stanza \
             in the init template: {missing:?}",
    );
}

#[test]
fn untouched_generated_template_resolves_to_unchanged_defaults() {
    // Every added stanza is commented, so parsing the generated template
    // must yield exactly the same effective config as its sole active
    // line (worktree_placement) on its own — no new behavior is activated.
    let generated: PawConfig =
        crate::config::wire::test_support::parse_config(&generate_default_config())
            .expect("generated template parses");
    let baseline: PawConfig =
        crate::config::wire::test_support::parse_config("worktree_placement = \"child\"\n")
            .expect("baseline parses");
    assert_eq!(
        generated, baseline,
        "commented stanzas must not change the effective configuration",
    );
}

// --- Struct Default impls (one assertion block per sub-struct) ---

#[test]
fn struct_defaults_match_spec() {
    // BrokerConfig: disabled, loopback host, canonical port.
    let broker = BrokerConfig::default();
    assert!(!broker.enabled, "broker disabled by default");
    assert_eq!(broker.port, None, "broker default port is unpinned");
    assert_eq!(broker.bind, "127.0.0.1", "broker default bind");

    // ConflictConfig: 120s window, both reactions on.
    let conflict = ConflictConfig::default();
    assert_eq!(conflict.window_seconds, 120, "conflict window");
    assert!(conflict.warn_on_intent_overlap, "conflict warn default");
    assert!(conflict.escalate_on_violation, "conflict escalate default");

    // DashboardConfig: message log hidden; broker_log carries BrokerLogConfig defaults.
    let dashboard = DashboardConfig::default();
    assert!(!dashboard.show_message_log, "dashboard message log hidden");
    assert_eq!(
        dashboard.broker_log.max_messages, 500,
        "dashboard broker_log max_messages default"
    );
    assert!(
        dashboard.broker_log.default_visible,
        "dashboard broker_log visible default"
    );
    assert!(
        dashboard.broker_log.height_lines > 12,
        "dashboard broker_log height_lines must exceed the v0.6.0 fixed 12"
    );

    // BrokerLogConfig: cap 500, visible, height strictly greater than the v0.6.0 fixed 12.
    let broker_log = BrokerLogConfig::default();
    assert_eq!(
        broker_log.max_messages, 500,
        "broker_log max_messages default"
    );
    assert!(broker_log.default_visible, "broker_log visible default");
    assert!(
        broker_log.height_lines > 12,
        "default height_lines must be strictly greater than the v0.6.0 fixed 12, got {}",
        broker_log.height_lines,
    );

    // LearningsConfig: 60s flush interval.
    assert_eq!(
        LearningsConfig::default().flush_interval_seconds,
        60,
        "learnings flush interval default"
    );
}

// --- BrokerConfig ---

#[test]
fn broker_config_url() {
    let config = BrokerConfig::default();
    assert_eq!(config.url(), "http://127.0.0.1:9119");

    let custom = BrokerConfig {
        enabled: true,
        port: Some(8080),
        bind: "0.0.0.0".to_string(),
        ..Default::default()
    };
    // A client addresses an unspecified bind on loopback.
    assert_eq!(custom.url(), "http://127.0.0.1:8080");
}

#[test]
fn empty_config_gets_broker_defaults() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(&path, "");

    let config = load_config_file(&path).unwrap().unwrap().config;
    assert!(!config.broker.enabled);
    assert_eq!(config.broker.port, None);
    assert_eq!(config.broker.bind, "127.0.0.1");
}

#[test]
fn parses_full_broker_section() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(
        &path,
        "[broker]\nenabled = true\nport = 8080\nbind = \"0.0.0.0\"\n",
    );

    let config = load_config_file(&path).unwrap().unwrap().config;
    assert!(config.broker.enabled);
    assert_eq!(config.broker.port, Some(8080));
    assert_eq!(config.broker.bind, "0.0.0.0");
}

#[test]
fn parses_partial_broker_section() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(&path, "[broker]\nenabled = true\n");

    let config = load_config_file(&path).unwrap().unwrap().config;
    assert!(config.broker.enabled);
    assert_eq!(config.broker.port, None);
    assert_eq!(config.broker.bind, "127.0.0.1");
}

// --- Section-absent defaults (one row per optional section) ---

#[test]
fn absent_section_resolves_to_none_or_default() {
    // Each row: a TOML document that omits the named section, plus a check
    // that the corresponding field resolves to its None/default state.
    type Check = fn(&PawConfig) -> bool;
    for (section, fixture, check) in [
        (
            "supervisor",
            "default_cli = \"claude\"\n",
            (|c: &PawConfig| c.supervisor.is_none()) as Check,
        ),
        (
            "dashboard",
            "default_cli = \"claude\"\n",
            |c: &PawConfig| c.dashboard.is_none(),
        ),
        ("mcp", "default_cli = \"claude\"\n", |c: &PawConfig| {
            c.mcp == McpConfig::default()
                && c.mcp.name.is_none()
                && c.mcp_server_name() == "git-paw"
        }),
        (
            "governance",
            "default_cli = \"claude\"\n",
            |c: &PawConfig| {
                let g = &c.governance;
                g.adr.is_none()
                    && g.test_strategy.is_none()
                    && g.security.is_none()
                    && g.dod.is_none()
                    && g.constitution.is_none()
            },
        ),
        ("opsx", "default_cli = \"claude\"\n", |c: &PawConfig| {
            c.opsx.is_none() && c.role_gating_mode() == RoleGatingMode::Warn
        }),
    ] {
        let config: PawConfig = crate::config::wire::test_support::parse_config(fixture)
            .unwrap_or_else(|e| panic!("[{section}] fixture must parse: {e}"));
        assert!(
            check(&config),
            "with [{section}] absent, its field must resolve to None/default"
        );
    }
}

// --- SupervisorConfig ---

#[test]
fn parses_full_supervisor_section() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(
        &path,
        "[supervisor]\n\
             enabled = true\n\
             cli = \"claude\"\n\
             test_command = \"just check\"\n\
             agent_approval = \"full-auto\"\n",
    );

    let config = load_config_file(&path).unwrap().unwrap().config;
    assert!(config.coordinated_by_default());
    let supervisor = config.supervisor.unwrap();
    assert_eq!(supervisor.cli.as_deref(), Some("claude"));
    assert_eq!(supervisor.test_command.as_deref(), Some("just check"));
    assert_eq!(supervisor.agent_approval, Some(ApprovalLevel::FullAuto));
}

#[test]
fn parses_partial_supervisor_section() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(&path, "[supervisor]\nenabled = true\n");

    let config = load_config_file(&path).unwrap().unwrap().config;
    assert!(config.coordinated_by_default());
    let supervisor = config.supervisor.unwrap();
    assert_eq!(supervisor.cli, None);
    assert_eq!(supervisor.test_command, None);
    assert_eq!(supervisor.worker_approval(), ApprovalLevel::Auto);
    assert_eq!(supervisor.approval, None);
}

// --- verify_on_commit_nudge (per-commit-verification-v0-6-x) ---

#[test]
fn verify_on_commit_nudge_defaults_true_when_absent() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(&path, "[supervisor]\nenabled = true\n");

    let config = load_config_file(&path).unwrap().unwrap().config;
    let supervisor = config.supervisor.unwrap();
    assert_eq!(
        supervisor.verify_on_commit_nudge, None,
        "an omitted field must deserialise as None"
    );
    assert!(
        supervisor.verify_on_commit_nudge_enabled(),
        "an unset verify_on_commit_nudge must resolve to true (default on)"
    );
}

#[test]
fn verify_on_commit_nudge_explicit_false_disables() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(
        &path,
        "[supervisor]\nenabled = true\nverify_on_commit_nudge = false\n",
    );

    let config = load_config_file(&path).unwrap().unwrap().config;
    let supervisor = config.supervisor.unwrap();
    assert_eq!(supervisor.verify_on_commit_nudge, Some(false));
    assert!(
        !supervisor.verify_on_commit_nudge_enabled(),
        "an explicit `false` must disable the nudge"
    );
}

#[test]
fn verify_on_commit_nudge_explicit_true_enables() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(
        &path,
        "[supervisor]\nenabled = true\nverify_on_commit_nudge = true\n",
    );

    let config = load_config_file(&path).unwrap().unwrap().config;
    let supervisor = config.supervisor.unwrap();
    assert_eq!(supervisor.verify_on_commit_nudge, Some(true));
    assert!(supervisor.verify_on_commit_nudge_enabled());
}

#[test]
fn rejects_invalid_approval_level() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(&path, "[supervisor]\nagent_approval = \"yolo\"\n");

    let err = load_config_file(&path).unwrap_err();
    assert!(
        err.to_string().contains("yolo"),
        "error should mention invalid value, got: {err}"
    );
}

// --- supervisor approval (supervisor-native-auto-mode) ---

#[test]
fn supervisor_approval_parses_all_three_levels() {
    let tmp = TempDir::new().unwrap();
    // A version-1 file: its `"auto"` loads as `accept-edits`.
    for (value, expected) in [
        ("manual", ApprovalLevel::Manual),
        ("auto", ApprovalLevel::AcceptEdits),
        ("full-auto", ApprovalLevel::FullAuto),
    ] {
        let path = tmp.path().join(format!("config-{value}.toml"));
        write_file(&path, &format!("[supervisor]\napproval = \"{value}\"\n"));

        let config = load_config_file(&path).unwrap().unwrap().config;
        let supervisor = config.supervisor.unwrap();
        assert_eq!(
            supervisor.approval,
            Some(expected),
            "approval = \"{value}\" should parse"
        );
    }
}

#[test]
fn rejects_invalid_supervisor_approval_value() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(&path, "[supervisor]\napproval = \"yolo\"\n");

    let err = load_config_file(&path).unwrap_err();
    assert!(
        err.to_string().contains("yolo"),
        "error should mention invalid value, got: {err}"
    );
}

#[test]
fn unset_supervisor_approval_omitted_on_round_trip() {
    let supervisor = SupervisorConfig {
        ..Default::default()
    };
    let serialized = PawConfig {
        supervisor: Some(supervisor),
        ..PawConfig::default()
    }
    .to_toml()
    .unwrap();
    assert!(
        !serialized
            .lines()
            .any(|l| l.trim_start().starts_with("approval =")),
        "unset approval must not serialize, got:\n{serialized}"
    );
}

#[test]
fn supervisor_round_trips_through_save_and_load() {
    let tmp = TempDir::new().unwrap();
    let config_path = tmp.path().join("config.toml");

    let original = PawConfig {
        supervisor: Some(SupervisorConfig {
            cli: Some("claude".into()),
            test_command: Some("just check".into()),
            lint_command: None,
            build_command: None,
            doc_build_command: None,
            doc_tool_command: None,
            spec_validate_command: None,
            fmt_check_command: None,
            security_audit_command: None,
            agent_approval: Some(ApprovalLevel::FullAuto),
            approval: Some(ApprovalLevel::FullAuto),
            conflict: ConflictConfig::default(),
            learnings: false,
            learnings_config: LearningsConfig::default(),
            verify_on_commit_nudge: None,
            strict_branch_guard: None,
            auto_revert: None,
            manual_approvals_log: None,
            no_progress_window_seconds: None,
            context_bloat_threshold_k: None,
            blocked_on_supervisor_window_seconds: None,
            tell: TellConfig::default(),
            correction: CorrectionConfig::default(),
            branch_refresh: None,
            escalation: EscalationConfig::default(),
            budget_max_tokens: None,
            budget_max_cost: None,
            budget_on_exhausted: None,
            resume_nudge: Some(false),
            resume_message: Some("carry on".to_string()),
            wake_gap_seconds: Some(0),
            ..Default::default()
        }),
        ..Default::default()
    };

    save_config_to(&config_path, &original).unwrap();
    let loaded = load_config_file(&config_path).unwrap().unwrap().config;
    assert_eq!(loaded.supervisor, original.supervisor);
}

// --- resume_nudge, resume_message, wake_gap_seconds (worker-resume-recovery) ---

#[test]
fn recovery_and_wake_keys_resolve_from_workers_and_drive() {
    for (toml, nudge, message, gap) in [
        ("[orchestrator]\n", true, None, Some(120)),
        (
            "[workers]\nresume_nudge = false\nresume_message = \"carry on\"\n",
            false,
            Some("carry on"),
            Some(120),
        ),
        ("[drive]\nwake_gap_seconds = 300\n", true, None, Some(300)),
        ("[drive]\nwake_gap_seconds = 0\n", true, None, None),
    ] {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("config.toml");
        write_file(&path, toml);
        let sup = load_config_file(&path)
            .unwrap()
            .unwrap()
            .config
            .supervisor
            .unwrap();
        assert_eq!(sup.resume_nudge_enabled(), nudge, "{toml}");
        assert_eq!(sup.resume_message.as_deref(), message, "{toml}");
        assert_eq!(
            sup.wake_gap(),
            gap.map(std::time::Duration::from_secs),
            "{toml}"
        );
    }
}

/// `supervisor-unattended-operation` "An invalid window fails validation".
#[test]
fn committed_idle_seconds_rejects_negative() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(&path, "[drive]\ncommitted_idle_seconds = -5\n");
    let err = load_config_file(&path).unwrap_err().to_string();
    assert!(err.contains("committed_idle_seconds"), "{err}");

    for (toml, window) in [
        ("[orchestrator]\n", Some(300)),
        ("[drive]\ncommitted_idle_seconds = 60\n", Some(60)),
        ("[drive]\ncommitted_idle_seconds = 0\n", None),
    ] {
        write_file(&path, toml);
        let sup = load_config_file(&path)
            .unwrap()
            .unwrap()
            .config
            .supervisor
            .unwrap();
        assert_eq!(
            sup.committed_idle_window(),
            window.map(std::time::Duration::from_secs),
            "{toml}"
        );
    }
}

// --- manual_approvals_log (approval-pattern-surfacing) ---

#[test]
fn manual_approvals_log_defaults_to_true_when_absent() {
    // [supervisor] present without the field → recording on by default.
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(&path, "[supervisor]\nenabled = true\n");
    let cfg = load_config_file(&path).unwrap().unwrap().config;
    let sup = cfg.supervisor.unwrap();
    assert_eq!(sup.manual_approvals_log, None);
    assert!(
        sup.manual_approvals_log_enabled(),
        "absent field must resolve to true"
    );
}

#[test]
fn manual_approvals_log_explicit_false_opts_out() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(
        &path,
        "[supervisor]\nenabled = true\nmanual_approvals_log = false\n",
    );
    let cfg = load_config_file(&path).unwrap().unwrap().config;
    let sup = cfg.supervisor.unwrap();
    assert_eq!(sup.manual_approvals_log, Some(false));
    assert!(!sup.manual_approvals_log_enabled());
}

#[test]
fn pre_v050_config_parses_with_manual_approvals_log_absent() {
    // A config produced before this change (no `manual_approvals_log`
    // field) parses cleanly and the resolver still yields true.
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(
        &path,
        "[supervisor]\nenabled = true\ncli = \"claude\"\nlearnings = true\n",
    );
    let cfg = load_config_file(&path).unwrap().unwrap().config;
    let sup = cfg.supervisor.unwrap();
    assert_eq!(sup.manual_approvals_log, None);
    assert!(sup.manual_approvals_log_enabled());
}

// --- Gate-command fields (supervisor-gate-templating-v0-5-x) ---

#[test]
fn strict_branch_guard_defaults_to_true_and_honours_opt_out() {
    // Absent field → enforcement on by default.
    let on = TempDir::new().unwrap();
    let on_path = on.path().join("config.toml");
    write_file(&on_path, "[supervisor]\nenabled = true\n");
    let cfg = load_config_file(&on_path).unwrap().unwrap().config;
    let sup = cfg.supervisor.unwrap();
    assert_eq!(sup.strict_branch_guard, None);
    assert!(sup.strict_branch_guard(), "default must resolve to true");

    // Explicit opt-out → enforcement off (detection still applies).
    let off = TempDir::new().unwrap();
    let off_path = off.path().join("config.toml");
    write_file(
        &off_path,
        "[supervisor]\nenabled = true\nstrict_branch_guard = false\n",
    );
    let cfg = load_config_file(&off_path).unwrap().unwrap().config;
    let sup = cfg.supervisor.unwrap();
    assert_eq!(sup.strict_branch_guard, Some(false));
    assert!(!sup.strict_branch_guard());
}

#[test]
fn gate_command_fields_default_to_none() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(&path, "[supervisor]\nenabled = true\n");

    let config = load_config_file(&path).unwrap().unwrap().config;
    let supervisor = config.supervisor.unwrap();
    assert_eq!(supervisor.test_command, None);
    assert_eq!(supervisor.lint_command, None);
    assert_eq!(supervisor.build_command, None);
    assert_eq!(supervisor.doc_build_command, None);
    assert_eq!(supervisor.doc_tool_command, None);
    assert_eq!(supervisor.spec_validate_command, None);
    assert_eq!(supervisor.fmt_check_command, None);
    assert_eq!(supervisor.security_audit_command, None);
}

#[test]
fn gate_command_fields_round_trip() {
    let tmp = TempDir::new().unwrap();
    let config_path = tmp.path().join("config.toml");

    let original = PawConfig {
        supervisor: Some(SupervisorConfig {
            cli: Some("claude".into()),
            test_command: Some("just check".into()),
            lint_command: Some("cargo clippy -- -D warnings".into()),
            build_command: Some("cargo build".into()),
            doc_build_command: Some("mdbook build docs/".into()),
            doc_tool_command: Some("cargo doc --no-deps".into()),
            spec_validate_command: Some("openspec validate {{CHANGE_ID}} --strict".into()),
            fmt_check_command: Some("cargo fmt --check".into()),
            security_audit_command: Some("cargo audit".into()),
            ..Default::default()
        }),
        ..Default::default()
    };

    save_config_to(&config_path, &original).unwrap();
    let loaded = load_config_file(&config_path).unwrap().unwrap().config;
    assert_eq!(loaded.supervisor, original.supervisor);
}

#[test]
fn gate_command_fields_omit_from_toml_when_none() {
    let supervisor = SupervisorConfig {
        test_command: None,
        lint_command: None,
        build_command: None,
        doc_build_command: None,
        doc_tool_command: None,
        spec_validate_command: None,
        fmt_check_command: None,
        security_audit_command: None,
        ..Default::default()
    };
    let serialized = PawConfig {
        supervisor: Some(supervisor),
        ..PawConfig::default()
    }
    .to_toml()
    .unwrap();
    for key in [
        "test_command",
        "lint_command",
        "build_command",
        "doc_build_command",
        "doc_tool_command",
        "spec_validate_command",
        "fmt_check_command",
        "security_audit_command",
    ] {
        assert!(
            !serialized.contains(key),
            "TOML serialised with None gate fields should omit `{key}`; got:\n{serialized}",
        );
    }
}

// --- stuck/bloat detection thresholds (supervisor-stuck-bloat-detection) ---

#[test]
fn stuck_detection_fields_default_to_none() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(&path, "[supervisor]\nenabled = true\n");

    let config = load_config_file(&path).unwrap().unwrap().config;
    let supervisor = config.supervisor.unwrap();
    assert_eq!(supervisor.no_progress_window_seconds, None);
    assert_eq!(supervisor.context_bloat_threshold_k, None);
    assert_eq!(supervisor.blocked_on_supervisor_window_seconds, None);
}

#[test]
fn stuck_detection_fields_round_trip() {
    let tmp = TempDir::new().unwrap();
    let config_path = tmp.path().join("config.toml");

    let original = PawConfig {
        supervisor: Some(SupervisorConfig {
            no_progress_window_seconds: Some(1800),
            context_bloat_threshold_k: Some(300),
            blocked_on_supervisor_window_seconds: Some(600),
            ..Default::default()
        }),
        ..Default::default()
    };

    save_config_to(&config_path, &original).unwrap();
    let loaded = load_config_file(&config_path).unwrap().unwrap().config;
    assert_eq!(loaded.supervisor, original.supervisor);
    let supervisor = loaded.supervisor.unwrap();
    assert_eq!(supervisor.no_progress_window_seconds, Some(1800));
    assert_eq!(supervisor.context_bloat_threshold_k, Some(300));
    assert_eq!(supervisor.blocked_on_supervisor_window_seconds, Some(600));
}

#[test]
fn stuck_detection_fields_omit_from_toml_when_none() {
    let supervisor = SupervisorConfig {
        no_progress_window_seconds: None,
        context_bloat_threshold_k: None,
        blocked_on_supervisor_window_seconds: None,
        ..Default::default()
    };
    let serialized = PawConfig {
        supervisor: Some(supervisor),
        ..PawConfig::default()
    }
    .to_toml()
    .unwrap();
    for key in [
        "no_progress_window_seconds",
        "context_bloat_threshold_k",
        "blocked_on_supervisor_window_seconds",
    ] {
        assert!(
            !serialized.contains(key),
            "TOML serialised with None stuck-detection fields should omit `{key}`; got:\n{serialized}",
        );
    }
}

#[test]
fn stuck_detection_fields_pre_existing_config_loads() {
    // A config authored before these fields existed SHALL load cleanly with
    // the new fields defaulting to None (backward compatibility).
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(
        &path,
        "[supervisor]\n\
             enabled = true\n\
             test_command = \"just check\"\n\
             strict_branch_guard = true\n",
    );

    let config = load_config_file(&path).unwrap().unwrap().config;
    let supervisor = config.supervisor.unwrap();
    assert_eq!(supervisor.no_progress_window_seconds, None);
    assert_eq!(supervisor.context_bloat_threshold_k, None);
    assert_eq!(supervisor.blocked_on_supervisor_window_seconds, None);
    assert_eq!(supervisor.test_command.as_deref(), Some("just check"));
}

#[test]
fn stuck_detection_fields_explicit_values_preserved() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(
        &path,
        "[supervisor]\n\
             enabled = true\n\
             no_progress_window_seconds = 900\n\
             context_bloat_threshold_k = 200\n\
             blocked_on_supervisor_window_seconds = 1200\n",
    );

    let config = load_config_file(&path).unwrap().unwrap().config;
    let supervisor = config.supervisor.unwrap();
    assert_eq!(supervisor.no_progress_window_seconds, Some(900));
    assert_eq!(supervisor.context_bloat_threshold_k, Some(200));
    assert_eq!(supervisor.blocked_on_supervisor_window_seconds, Some(1200));
}

// --- doc_tool_command (lang-agnostic-skills) ---

#[test]
fn doc_tool_command_default_none() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(&path, "[supervisor]\nenabled = true\n");

    let config = load_config_file(&path).unwrap().unwrap().config;
    let supervisor = config.supervisor.unwrap();
    assert_eq!(supervisor.doc_tool_command, None);
}

#[test]
fn doc_tool_command_explicit_value_preserved() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(
        &path,
        "[supervisor]\n\
             enabled = true\n\
             doc_tool_command = \"sphinx-build -W docs docs/_build\"\n",
    );

    let config = load_config_file(&path).unwrap().unwrap().config;
    let supervisor = config.supervisor.unwrap();
    assert_eq!(
        supervisor.doc_tool_command.as_deref(),
        Some("sphinx-build -W docs docs/_build"),
        "explicit doc_tool_command value (including all whitespace) must be preserved verbatim",
    );
}

#[test]
fn doc_tool_command_v0_5_config_parses_without_field() {
    // A v0.5.0 config that predates the doc_tool_command field SHALL
    // load cleanly with the field defaulting to None.
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(
        &path,
        "[supervisor]\n\
             enabled = true\n\
             test_command = \"just check\"\n\
             lint_command = \"cargo clippy -- -D warnings\"\n\
             build_command = \"cargo build\"\n\
             doc_build_command = \"mdbook build docs/\"\n",
    );

    let config = load_config_file(&path).unwrap().unwrap().config;
    let supervisor = config.supervisor.unwrap();
    assert_eq!(supervisor.doc_tool_command, None);
    assert_eq!(supervisor.test_command.as_deref(), Some("just check"));
}

#[test]
fn doc_tool_command_flows_into_gate_commands() {
    let supervisor = SupervisorConfig {
        doc_tool_command: Some("javadoc -d docs/api src/**/*.java".into()),
        ..Default::default()
    };
    let gates = supervisor.gate_commands();
    assert_eq!(
        gates.doc_tool_command,
        Some("javadoc -d docs/api src/**/*.java"),
    );
}

// --- CommonDevAllowlistConfig ---

// --- LearningsConfig (learnings-mode) ---

#[test]
fn learnings_defaults_to_false_when_supervisor_section_absent_field() {
    // [supervisor] present without `learnings` → learnings = false
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(&path, "[supervisor]\nenabled = true\n");

    let config = load_config_file(&path).unwrap().unwrap().config;
    let supervisor = config.supervisor.unwrap();
    assert!(!supervisor.learnings);
    assert_eq!(supervisor.learnings_config.flush_interval_seconds, 60);
}

#[test]
fn learnings_true_loads() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(&path, "[supervisor]\nenabled = true\nlearnings = true\n");

    let config = load_config_file(&path).unwrap().unwrap().config;
    let supervisor = config.supervisor.unwrap();
    assert!(supervisor.learnings);
    // Defaults still applied for the nested table.
    assert_eq!(supervisor.learnings_config.flush_interval_seconds, 60);
}

#[test]
fn learnings_config_custom_flush_interval_is_honoured() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(
        &path,
        "[supervisor]\n\
             enabled = true\n\
             learnings = true\n\
             [supervisor.learnings_config]\n\
             flush_interval_seconds = 30\n",
    );

    let config = load_config_file(&path).unwrap().unwrap().config;
    let supervisor = config.supervisor.unwrap();
    assert!(supervisor.learnings);
    assert_eq!(supervisor.learnings_config.flush_interval_seconds, 30);
}

#[test]
fn learnings_round_trips_through_save_and_load() {
    let tmp = TempDir::new().unwrap();
    let config_path = tmp.path().join("config.toml");

    let original = PawConfig {
        supervisor: Some(SupervisorConfig {
            learnings: true,
            learnings_config: LearningsConfig {
                flush_interval_seconds: 90,
                broker_publish: BrokerPublish::ForceOff,
            },
            ..Default::default()
        }),
        ..Default::default()
    };

    save_config_to(&config_path, &original).unwrap();
    let loaded = load_config_file(&config_path).unwrap().unwrap().config;
    assert_eq!(loaded.supervisor, original.supervisor);
    let supervisor = loaded.supervisor.unwrap();
    assert!(supervisor.learnings);
    assert_eq!(supervisor.learnings_config.flush_interval_seconds, 90);
}

#[test]
fn generated_default_config_contains_commented_coordination_tables() {
    let output = generate_default_config();
    assert!(!output.contains("[supervisor"));
    assert!(output.lines().any(|l| l == "version = 2"));
    for header in [
        "# [orchestrator]",
        "# [orchestrator.gates]",
        "# [workers]",
        "# [drive]",
    ] {
        assert!(output.lines().any(|l| l == header), "missing {header}");
    }
    assert!(output.contains("# default_mode = "));
    assert!(output.contains("test_command"));
    // Stuck/bloat detection thresholds are listed with example values.
    assert!(output.contains("no_progress_window_seconds = 1500"));
    assert!(output.contains("context_bloat_threshold_k = 250"));
    assert!(output.contains("blocked_on_orchestrator_window_seconds = 900"));
}

// --- DashboardConfig ---

#[test]
fn parses_dashboard_section_with_show_message_log() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(&path, "[dashboard]\nshow_message_log = true\n");

    let config = load_config_file(&path).unwrap().unwrap().config;
    let dashboard = config.dashboard.unwrap();
    assert!(dashboard.show_message_log);
}

#[test]
fn dashboard_merge_repo_wins() {
    let tmp = TempDir::new().unwrap();
    let global_path = tmp.path().join("global").join("config.toml");
    let repo_root = tmp.path().join("repo");
    fs::create_dir_all(&repo_root).unwrap();

    write_file(&global_path, "[dashboard]\nshow_message_log = false\n");
    write_file(
        &repo_config_path(&repo_root),
        "[dashboard]\nshow_message_log = true\n",
    );

    let config = load_config_from(&global_path, &repo_root).unwrap().config;
    let dashboard = config.dashboard.unwrap();
    assert!(dashboard.show_message_log);
}

#[test]
fn dashboard_round_trip_through_save_and_load() {
    let tmp = TempDir::new().unwrap();
    let config_path = tmp.path().join("config.toml");

    let original = PawConfig {
        dashboard: Some(DashboardConfig {
            show_message_log: true,
            ..Default::default()
        }),
        ..Default::default()
    };

    save_config_to(&config_path, &original).unwrap();
    let loaded = load_config_file(&config_path).unwrap().unwrap().config;
    assert_eq!(loaded.dashboard, original.dashboard);
    assert!(loaded.dashboard.unwrap().show_message_log);
}

/// `core-configuration` "The dashboard is enabled by a `[dashboard]` key"
/// and "Version-1 configs keep the dashboard they implied": what each
/// document resolves the dashboard to, as `(scenario, file, enabled)`.
#[test]
fn dashboard_enabled_resolves_from_the_key_and_the_version1_rule() {
    let rows: &[(&str, &str, bool)] = &[
        (
            "absent key means no dashboard",
            "version = 2\n[broker]\nenabled = true\n",
            false,
        ),
        (
            "the key enables the dashboard",
            "version = 2\n[dashboard]\nenabled = true\n",
            true,
        ),
        (
            "a version-1 broker config keeps its dashboard",
            "[broker]\nenabled = true\n",
            true,
        ),
        (
            "a version-1 dashboard table implies the dashboard",
            "[dashboard.broker_log]\nheight_lines = 30\n",
            true,
        ),
        (
            "a version-1 file with the broker off implies nothing",
            "[broker]\nenabled = false\n",
            false,
        ),
        (
            "an explicit value in a version-1 file wins",
            "[broker]\nenabled = true\n[dashboard]\nenabled = false\n",
            false,
        ),
        (
            "a version-2 file is read as written",
            "version = 2\n[broker]\nenabled = true\n[dashboard.broker_log]\nheight_lines = 30\n",
            false,
        ),
    ];
    let tmp = TempDir::new().unwrap();
    for &(scenario, text, enabled) in rows {
        let path = tmp.path().join("config.toml");
        write_file(&path, text);
        let config = load_config_file(&path).unwrap().unwrap().config;
        let got = config
            .dashboard
            .as_ref()
            .is_some_and(DashboardConfig::is_enabled);
        assert_eq!(got, enabled, "{scenario}");
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            text,
            "{scenario}: loading never rewrites the file"
        );
    }
}

/// Scenario "A version-1 dashboard table implies the dashboard": the implied
/// key joins the table's own settings.
#[test]
fn an_implied_dashboard_keeps_the_tables_settings() {
    let config: PawConfig = "[dashboard.broker_log]\nheight_lines = 30\n"
        .parse()
        .unwrap();
    let dashboard = config.dashboard.unwrap();
    assert_eq!(dashboard.enabled, Some(true));
    assert_eq!(dashboard.broker_log.height_lines, 30);
}

/// Scenario "A version-1 file without broker or dashboard settings implies
/// nothing".
#[test]
fn a_version1_file_without_broker_or_dashboard_has_no_dashboard_table() {
    let config: PawConfig = "[clis.my-agent]\ncommand = \"/bin/echo\"\n"
        .parse()
        .unwrap();
    assert_eq!(config.dashboard, None);
}

/// Scenario "The key round-trips".
#[test]
fn dashboard_enabled_round_trips_with_the_broker_log_height() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(
        &path,
        "version = 2\n[dashboard]\nenabled = true\n[dashboard.broker_log]\nheight_lines = 30\n",
    );
    let config = load_config_file(&path).unwrap().unwrap().config;
    save_config_to(&path, &config).unwrap();
    let dashboard = load_config_file(&path)
        .unwrap()
        .unwrap()
        .config
        .dashboard
        .unwrap();
    assert_eq!(dashboard.enabled, Some(true));
    assert_eq!(dashboard.broker_log.height_lines, 30);
}

/// An absent key is not written back, so a saved version-2 file stays as
/// short as the one that was loaded.
#[test]
fn an_absent_dashboard_enabled_is_not_serialized() {
    let config = PawConfig {
        dashboard: Some(DashboardConfig::default()),
        ..Default::default()
    };
    let doc: toml::Value = toml::from_str(&config.to_toml().unwrap()).unwrap();
    let dashboard = doc.get("dashboard").expect("dashboard table written");
    assert!(dashboard.get("enabled").is_none(), "{dashboard}");
}

/// Scenario "The legacy message-log key is accepted": it loads, and the
/// dashboard resolves the same as without it.
#[test]
fn the_legacy_message_log_key_loads_and_changes_nothing() {
    let with: PawConfig = "version = 2\n[dashboard]\nenabled = true\nshow_message_log = true\n"
        .parse()
        .unwrap();
    let without: PawConfig = "version = 2\n[dashboard]\nenabled = true\n"
        .parse()
        .unwrap();
    let (with, without) = (with.dashboard.unwrap(), without.dashboard.unwrap());
    assert_eq!(with.is_enabled(), without.is_enabled());
    assert_eq!(with.broker_log, without.broker_log);
}

/// Adding a CLI rewrites a version-1 file in the version-2 layout; the
/// dashboard the file implied is written out with it.
#[test]
fn rewriting_a_version1_broker_config_writes_the_dashboard_key() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(&path, "[broker]\nenabled = true\n");
    add_custom_cli_to(&path, "my-agent", "/bin/echo", None).unwrap();
    let written = fs::read_to_string(&path).unwrap();
    let doc: toml::Value = toml::from_str(&written).unwrap();
    assert_eq!(
        doc.get("version").and_then(toml::Value::as_integer),
        Some(2),
        "{written}"
    );
    assert_eq!(
        doc.get("dashboard")
            .and_then(|d| d.get("enabled"))
            .and_then(toml::Value::as_bool),
        Some(true),
        "{written}"
    );
}

/// Scenario "A repository dashboard table replaces the global one".
#[test]
fn a_repository_dashboard_table_replaces_the_global_one() {
    let tmp = TempDir::new().unwrap();
    let global_path = tmp.path().join("global").join("config.toml");
    let repo_root = tmp.path().join("repo");
    fs::create_dir_all(&repo_root).unwrap();
    write_file(&global_path, "version = 2\n[dashboard]\nenabled = true\n");
    write_file(
        &repo_config_path(&repo_root),
        "version = 2\n[dashboard.broker_log]\nheight_lines = 30\n",
    );
    let dashboard = load_config_from(&global_path, &repo_root)
        .unwrap()
        .config
        .dashboard
        .unwrap();
    assert_eq!(
        dashboard.enabled, None,
        "the repository table replaces the global one"
    );
    assert_eq!(dashboard.broker_log.height_lines, 30);
}

/// Scenario "The init template shows the key commented out".
#[test]
fn the_init_template_shows_the_dashboard_key_commented_out() {
    let template = generate_default_config();
    let after = template
        .split_once("# [dashboard]\n")
        .map(|(_, rest)| rest)
        .expect("a commented [dashboard] table");
    assert!(after.starts_with("# enabled = true\n"), "{after}");
}

// --- BrokerLogConfig (dashboard-broker-log task 1.3) ---

#[test]
fn parses_broker_log_section_with_explicit_overrides() {
    // Task 1.3: explicit override load.
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(
        &path,
        "[dashboard.broker_log]\nmax_messages = 100\ndefault_visible = false\n",
    );

    let config = load_config_file(&path).unwrap().unwrap().config;
    let dashboard = config.dashboard.unwrap();
    assert_eq!(dashboard.broker_log.max_messages, 100);
    assert!(!dashboard.broker_log.default_visible);
}

#[test]
fn broker_log_partial_section_fills_remaining_defaults() {
    // A `[dashboard.broker_log]` table that sets only one field still
    // loads the documented default for the other (per-field
    // `#[serde(default)]`).
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(&path, "[dashboard.broker_log]\nmax_messages = 42\n");

    let config = load_config_file(&path).unwrap().unwrap().config;
    let broker_log = config.dashboard.unwrap().broker_log;
    assert_eq!(broker_log.max_messages, 42);
    assert!(
        broker_log.default_visible,
        "default_visible must fall back to true when omitted"
    );
    assert_eq!(
        broker_log.height_lines,
        BrokerLogConfig::default_height_lines(),
        "height_lines must fall back to the documented default when omitted"
    );
}

#[test]
fn height_lines_parses_explicit_value() {
    // Configuration scenario "height_lines explicitly configured": an
    // explicit `[dashboard.broker_log] height_lines = 24` loads as 24.
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(&path, "[dashboard.broker_log]\nheight_lines = 24\n");

    let config = load_config_file(&path).unwrap().unwrap().config;
    let broker_log = config.dashboard.unwrap().broker_log;
    assert_eq!(broker_log.height_lines, 24);
}

#[test]
fn height_lines_absent_uses_default() {
    // Configuration scenario "height_lines absent uses the default": a
    // `[dashboard.broker_log]` table that omits the field loads the
    // documented default, which is strictly greater than 12.
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(&path, "[dashboard.broker_log]\ndefault_visible = true\n");

    let config = load_config_file(&path).unwrap().unwrap().config;
    let broker_log = config.dashboard.unwrap().broker_log;
    assert_eq!(
        broker_log.height_lines,
        BrokerLogConfig::default_height_lines()
    );
    assert!(broker_log.height_lines > 12);
}

#[test]
fn broker_log_round_trips_through_save_and_load() {
    let tmp = TempDir::new().unwrap();
    let config_path = tmp.path().join("config.toml");

    let original = PawConfig {
        dashboard: Some(DashboardConfig {
            enabled: Some(true),
            show_message_log: false,
            broker_log: BrokerLogConfig {
                max_messages: 250,
                default_visible: false,
                height_lines: 30,
            },
        }),
        ..Default::default()
    };

    save_config_to(&config_path, &original).unwrap();
    let loaded = load_config_file(&config_path).unwrap().unwrap().config;
    assert_eq!(loaded.dashboard, original.dashboard);
    // Configuration scenario "height_lines round-trips through save and
    // load": the re-parsed value matches what was written.
    assert_eq!(loaded.dashboard.unwrap().broker_log.height_lines, 30);
}

#[test]
fn get_dashboard_returns_none_when_not_configured() {
    let config = PawConfig::default();
    assert!(config.get_dashboard().is_none());
}

#[test]
fn get_dashboard_returns_config_when_present() {
    let config = PawConfig {
        dashboard: Some(DashboardConfig {
            show_message_log: true,
            ..Default::default()
        }),
        ..Default::default()
    };
    let dashboard = config.get_dashboard().unwrap();
    assert!(dashboard.show_message_log);
}

// --- approval_flags mapping ---

#[test]
fn approval_flags_maps_each_cli_and_level() {
    // One row per built-in (cli, level) -> native-flag mapping. `Manual`
    // and unrecognised CLIs resolve to the empty string; `agy`
    // (Antigravity) shares Claude's flag; the retired `gemini` has no
    // built-in row; `qwen` keeps `--yolo`; Claude's `Auto` is its own auto
    // mode and `AcceptEdits` an explicit `acceptEdits` mode, never no flag; a
    // level never borrows another level's row.
    for (cli, level, expected) in [
        (
            "claude",
            ApprovalLevel::FullAuto,
            "--dangerously-skip-permissions",
        ),
        ("claude", ApprovalLevel::Auto, "--permission-mode auto"),
        (
            "claude",
            ApprovalLevel::AcceptEdits,
            "--permission-mode acceptEdits",
        ),
        ("codex", ApprovalLevel::Auto, "--sandbox workspace-write"),
        (
            "codex",
            ApprovalLevel::AcceptEdits,
            "--sandbox workspace-write",
        ),
        ("qwen", ApprovalLevel::AcceptEdits, ""),
        ("qwen", ApprovalLevel::Auto, ""),
        ("agy", ApprovalLevel::AcceptEdits, ""),
        ("agy", ApprovalLevel::Auto, ""),
        (
            "codex",
            ApprovalLevel::FullAuto,
            "--dangerously-bypass-approvals-and-sandbox",
        ),
        ("qwen", ApprovalLevel::FullAuto, "--yolo"),
        (
            "agy",
            ApprovalLevel::FullAuto,
            "--dangerously-skip-permissions",
        ),
        ("gemini", ApprovalLevel::FullAuto, ""),
        ("some-agent", ApprovalLevel::FullAuto, ""),
        ("claude", ApprovalLevel::Manual, ""),
        ("codex", ApprovalLevel::Manual, ""),
    ] {
        assert_eq!(
            approval_flags(cli, &level),
            expected,
            "approval_flags({cli:?}, {level:?})"
        );
    }
}

// --- resolve_approval_flags (override → built-in table → "") ---

fn cli_with_approval_args(command: &str, args: &[(&str, &str)]) -> CustomCli {
    CustomCli {
        command: command.into(),
        display_name: None,
        submit_delay_ms: None,
        settings_path: None,
        approval_args: args
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect(),
        prompt_profile: None,
        session_id_args: None,
        resume_args: None,
        mcp: None,
        headless_args: None,
        family: None,
        args: None,
        sandbox: None,
        sandbox_args: None,
        inherit_operator_config: false,
    }
}

#[test]
fn resolve_approval_flags_override_wins_over_built_in_table() {
    let clis = HashMap::from([(
        "claude".to_string(),
        cli_with_approval_args("claude", &[("full-auto", "--my-custom-flag")]),
    )]);
    assert_eq!(
        resolve_approval_flags("claude", &ApprovalLevel::FullAuto, &clis),
        "--my-custom-flag"
    );
}

#[test]
fn resolve_approval_flags_override_enables_cli_without_built_in_row() {
    // The claude-oss scenario: a variant CLI with no built-in table row
    // gets native flags purely from its [clis.<name>] override.
    let clis = HashMap::from([(
        "claude-oss".to_string(),
        cli_with_approval_args(
            "claude-oss",
            &[("full-auto", "--dangerously-skip-permissions")],
        ),
    )]);
    assert_eq!(
        resolve_approval_flags("claude-oss", &ApprovalLevel::FullAuto, &clis),
        "--dangerously-skip-permissions"
    );
}

#[test]
fn resolve_approval_flags_falls_back_to_table_when_level_not_overridden() {
    // An override map that lacks the requested level falls through to
    // the built-in row for that CLI.
    let clis = HashMap::from([(
        "claude".to_string(),
        cli_with_approval_args("claude", &[("auto", "--some-auto-flag")]),
    )]);
    assert_eq!(
        resolve_approval_flags("claude", &ApprovalLevel::FullAuto, &clis),
        "--dangerously-skip-permissions"
    );
}

#[test]
fn resolve_approval_flags_unknown_cli_no_override_is_empty() {
    let clis = HashMap::new();
    assert_eq!(
        resolve_approval_flags("some-agent", &ApprovalLevel::FullAuto, &clis),
        ""
    );
}

// --- resolve_session_id_args / resolve_resume_args (override → built-in → None) ---

fn cli_with_session_templates(
    command: &str,
    session_id_args: Option<&str>,
    resume_args: Option<&str>,
) -> CustomCli {
    CustomCli {
        command: command.into(),
        display_name: None,
        submit_delay_ms: None,
        settings_path: None,
        approval_args: HashMap::new(),
        prompt_profile: None,
        session_id_args: session_id_args.map(String::from),
        resume_args: resume_args.map(String::from),
        mcp: None,
        headless_args: None,
        family: None,
        args: None,
        sandbox: None,
        sandbox_args: None,
        inherit_operator_config: false,
    }
}

/// Spec scenario "Claude resolves the built-in templates".
#[test]
fn claude_resolves_the_built_in_session_templates() {
    let clis = HashMap::new();
    assert_eq!(
        resolve_session_id_args("claude", "abc-123", &clis).as_deref(),
        Some("--session-id abc-123")
    );
    assert_eq!(
        resolve_resume_args("claude", "abc-123", &clis).as_deref(),
        Some("--resume abc-123")
    );
}

/// Spec scenario "Override wins over the built-in row".
#[test]
fn session_template_override_wins_over_built_in_row() {
    let clis = HashMap::from([(
        "claude".to_string(),
        cli_with_session_templates("claude", None, Some("--continue-session {{SESSION_ID}}")),
    )]);
    assert_eq!(
        resolve_resume_args("claude", "abc-123", &clis).as_deref(),
        Some("--continue-session abc-123")
    );
}

/// Spec scenario "Unknown CLI resolves no template".
#[test]
fn unknown_cli_resolves_no_session_template() {
    let clis = HashMap::new();
    assert_eq!(resolve_session_id_args("my-agent", "abc-123", &clis), None);
    assert_eq!(resolve_resume_args("my-agent", "abc-123", &clis), None);
}

/// Spec scenario "Template without the placeholder is rejected".
#[test]
fn session_id_args_template_without_placeholder_is_rejected() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(
        &path,
        "[clis.my-agent]\n\
             command = \"my-agent\"\n\
             session_id_args = \"--session\"\n",
    );

    let err = load_config_file(&path).unwrap_err();
    assert!(
        err.to_string().contains("session_id_args"),
        "error should name the invalid key, got: {err}"
    );
}

/// Same rejection applies to `resume_args`.
#[test]
fn resume_args_template_without_placeholder_is_rejected() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(
        &path,
        "[clis.my-agent]\n\
             command = \"my-agent\"\n\
             resume_args = \"--resume\"\n",
    );

    let err = load_config_file(&path).unwrap_err();
    assert!(
        err.to_string().contains("resume_args"),
        "error should name the invalid key, got: {err}"
    );
}

#[test]
fn supervisor_merge_repo_wins() {
    let tmp = TempDir::new().unwrap();
    let global_path = tmp.path().join("global").join("config.toml");
    let repo_root = tmp.path().join("repo");
    fs::create_dir_all(&repo_root).unwrap();

    write_file(
        &global_path,
        "[supervisor]\nenabled = false\nagent_approval = \"manual\"\n",
    );
    write_file(
        &repo_config_path(&repo_root),
        "[supervisor]\nenabled = true\nagent_approval = \"full-auto\"\n",
    );

    let config = load_config_from(&global_path, &repo_root).unwrap().config;
    assert!(config.coordinated_by_default());
    let supervisor = config.supervisor.unwrap();
    assert_eq!(supervisor.agent_approval, Some(ApprovalLevel::FullAuto));
}

#[test]
fn broker_config_round_trip() {
    let tmp = TempDir::new().unwrap();
    let config_path = tmp.path().join("config.toml");

    let original = PawConfig {
        broker: BrokerConfig {
            enabled: true,
            port: Some(9200),
            bind: "127.0.0.1".to_string(),
            ..Default::default()
        },
        ..Default::default()
    };

    save_config_to(&config_path, &original).unwrap();
    let loaded = load_config_file(&config_path).unwrap().unwrap().config;
    assert_eq!(loaded.broker.enabled, original.broker.enabled);
    assert_eq!(loaded.broker.port, original.broker.port);
    assert_eq!(loaded.broker.bind, original.broker.bind);
}

// --- Deprecated auto-approval tables (dropped by the version-2 migration) ---

const BOTH_TABLES: &str = "[supervisor.auto_approve]\n\
    enabled = true\n\
    safe_commands = [\"ls\"]\n\
    stall_threshold_seconds = 0\n\
    approval_level = \"conservative\"\n\
    approve_worktree_writes = false\n\
    [supervisor.common_dev_allowlist]\n\
    stacks = [\"rust\"]\n\
    extra = [\"just lint\"]\n";

fn warnings_for(raw: &str) -> Vec<String> {
    crate::config::version1_warnings(Path::new("/repo/.git-paw/config.toml"), raw)
}

/// Spec scenario "An old configuration with both tables loads with one
/// warning": one line naming both tables, ending with the no-effect advice,
/// and no family line for them.
#[test]
fn both_deprecated_tables_load_with_one_no_effect_warning() {
    let config: PawConfig = BOTH_TABLES.parse().expect("old tables still load");
    assert_eq!(config.supervisor, Some(SupervisorConfig::default()));

    let warnings = warnings_for(BOTH_TABLES);
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    let line = &warnings[0];
    assert!(line.contains("/repo/.git-paw/config.toml"), "{line}");
    assert!(line.contains("[supervisor.auto_approve]"), "{line}");
    assert!(line.contains("[supervisor.common_dev_allowlist]"), "{line}");
    assert!(line.contains("0.17.0"), "{line}");
    assert!(
        line.ends_with("it has no effect and can be removed"),
        "{line}"
    );
}

/// Spec scenario "The warning names only the declared table".
#[test]
fn the_warning_names_only_the_declared_table() {
    let warnings = warnings_for("[supervisor.auto_approve]\nenabled = true\n");
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("[supervisor.auto_approve]"));
    assert!(!warnings[0].contains("common_dev_allowlist"));
}

/// Spec scenario "A configuration without the tables produces no warning
/// about them".
#[test]
fn a_configuration_without_the_tables_produces_no_warning_about_them() {
    for raw in [
        "version = 2\n[orchestrator]\ncli = \"claude\"\n",
        "[orchestrator]\ncli = \"claude\"\n",
        "[supervisor]\ncli = \"claude\"\n",
    ] {
        let _: PawConfig = raw.parse().expect("loads");
        assert!(
            warnings_for(raw)
                .iter()
                .all(|w| !w.contains("auto_approve") && !w.contains("common_dev_allowlist")),
            "{raw}"
        );
    }
}

/// Spec scenario "The deprecated auto-approval tables are dropped, not
/// moved".
#[test]
fn the_deprecated_tables_are_dropped_not_moved() {
    let base = "[supervisor]\ntest_command = \"just check\"\n";
    let with_tables: PawConfig = format!("{base}{BOTH_TABLES}").parse().unwrap();
    let without: PawConfig = base.parse().unwrap();
    assert_eq!(with_tables, without);

    let saved = with_tables.to_toml().unwrap();
    assert!(!saved.contains("auto_approve"), "{saved}");
    assert!(!saved.contains("common_dev_allowlist"), "{saved}");
}

/// Spec scenarios "A rewrite drops the tables" and "An undeclared table is
/// not written on save": a save writes only the version-2 layout.
#[test]
fn a_save_never_writes_the_deprecated_tables() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    for raw in [
        BOTH_TABLES.to_string(),
        "[supervisor]\nenabled = true\n[supervisor.conflict]\nwindow_seconds = 5\n".to_string(),
    ] {
        write_file(&path, &raw);
        let config = load_config_file(&path).unwrap().unwrap().config;
        save_config_to(&path, &config).unwrap();
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(!saved.contains("[supervisor"), "{saved}");
        assert!(!saved.contains("auto_approve"), "{saved}");
        assert!(!saved.contains("common_dev_allowlist"), "{saved}");
        assert!(saved.contains("version = 2"), "{saved}");
    }
}

/// A value that once triggered a clamp warning has no effect any more; a
/// value of the wrong type still fails loading, as it always did.
#[test]
fn deprecated_tables_are_still_type_checked_but_never_clamped() {
    let _: PawConfig = "[supervisor.auto_approve]\nstall_threshold_seconds = 0\n"
        .parse()
        .expect("zero threshold loads");
    let err = "[supervisor.auto_approve]\nenabled = \"yes\"\n"
        .parse::<PawConfig>()
        .expect_err("a non-boolean enabled is refused");
    assert!(
        err.to_string().contains("[supervisor.auto_approve]"),
        "{err}"
    );
}

#[test]
fn pre_v0_5_config_without_supervisor_tables_loads() {
    let config: PawConfig = "default_cli = \"claude\"\n".parse().unwrap();
    assert!(config.supervisor.is_none());
    assert!(warnings_for("default_cli = \"claude\"\n").is_empty());
}

#[test]
fn default_template_omits_the_deprecated_auto_approval_tables() {
    let template = crate::config::generate_default_config();
    assert!(!template.contains("auto_approve"));
    assert!(!template.contains("common_dev_allowlist"));
}

#[test]
fn watcher_ttl_defaults_to_sixty_when_absent() {
    let cfg = WatcherConfig::default();
    assert_eq!(cfg.republish_working_ttl_seconds(), 60);
}

#[test]
fn watcher_ttl_zero_disables() {
    let cfg = WatcherConfig {
        republish_working_ttl_seconds: Some(0),
    };
    assert_eq!(cfg.republish_working_ttl_seconds(), 0);
}

#[test]
fn watcher_ttl_below_floor_clamps_to_five() {
    let cfg = WatcherConfig {
        republish_working_ttl_seconds: Some(2),
    };
    assert_eq!(
        cfg.republish_working_ttl_seconds(),
        WatcherConfig::MIN_REPUBLISH_TTL_SECONDS
    );
}

#[test]
fn watcher_ttl_explicit_non_zero_is_preserved() {
    let cfg = WatcherConfig {
        republish_working_ttl_seconds: Some(120),
    };
    assert_eq!(cfg.republish_working_ttl_seconds(), 120);
}

#[test]
fn watcher_ttl_parses_from_broker_table() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(
        &path,
        "[broker]\nenabled = true\n[broker.watcher]\nrepublish_working_ttl_seconds = 0\n",
    );
    let config = load_config_file(&path).unwrap().unwrap().config;
    assert_eq!(config.broker.watcher.republish_working_ttl_seconds, Some(0));
    assert_eq!(config.broker.watcher.republish_working_ttl_seconds(), 0);
}

// --- [broker] wave_stall_minutes ---

/// A `[broker]` table without the key loads unchanged and resolves to the
/// 30-minute default.
#[test]
fn broker_config_without_wave_stall_minutes_loads_and_defaults_to_thirty() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(&path, "[broker]\nenabled = true\nport = 9119\n");
    let config = load_config_file(&path).unwrap().unwrap().config;
    assert_eq!(config.broker.wave_stall_minutes, None);
    assert_eq!(config.broker.wave_stall_seconds(), 1800);
}

#[test]
fn broker_config_wave_stall_minutes_parses_to_seconds() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(&path, "[broker]\nenabled = true\nwave_stall_minutes = 5\n");
    let config = load_config_file(&path).unwrap().unwrap().config;
    assert_eq!(config.broker.wave_stall_minutes, Some(5));
    assert_eq!(config.broker.wave_stall_seconds(), 300);
}

/// `0` disables the `stalled` flag; the broker still reports idleness.
#[test]
fn broker_config_wave_stall_minutes_zero_resolves_to_zero_seconds() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(&path, "[broker]\nenabled = true\nwave_stall_minutes = 0\n");
    let config = load_config_file(&path).unwrap().unwrap().config;
    assert_eq!(config.broker.wave_stall_seconds(), 0);
}

/// `broker-runtime` scenario "Every documented field round-trips": the
/// released requirement said the `[broker]` section had exactly three
/// fields, which the watcher sub-table already broke and
/// `wave_stall_minutes` breaks again. Pin the real set so the spec and the
/// struct cannot drift apart again unnoticed.
#[test]
fn every_documented_broker_field_round_trips() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(
        &path,
        "[broker]\nenabled = true\nport = 9200\nbind = \"127.0.0.1\"\n\
         wave_stall_minutes = 45\n[broker.watcher]\nrepublish_working_ttl_seconds = 90\n",
    );
    let broker = load_config_file(&path).unwrap().unwrap().config.broker;

    assert!(broker.enabled);
    assert_eq!(broker.port, Some(9200));
    assert_eq!(broker.bind, "127.0.0.1");
    assert_eq!(broker.wave_stall_minutes, Some(45));
    assert_eq!(broker.wave_stall_seconds(), 2700);
    assert_eq!(broker.watcher.republish_working_ttl_seconds(), 90);
}

// --- ConflictConfig (supervisor.conflict sub-table) ---

#[test]
fn supervisor_with_no_conflict_section_loads_defaults() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(&path, "[supervisor]\nenabled = true\n");
    let supervisor = load_config_file(&path)
        .unwrap()
        .unwrap()
        .config
        .supervisor
        .unwrap();
    assert_eq!(supervisor.conflict.window_seconds, 120);
    assert!(supervisor.conflict.warn_on_intent_overlap);
    assert!(supervisor.conflict.escalate_on_violation);
}

#[test]
fn conflict_section_with_all_fields_overrides_defaults() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(
        &path,
        "[supervisor]\n\
             enabled = true\n\
             [supervisor.conflict]\n\
             window_seconds = 300\n\
             warn_on_intent_overlap = false\n\
             escalate_on_violation = false\n",
    );
    let conflict = load_config_file(&path)
        .unwrap()
        .unwrap()
        .config
        .supervisor
        .unwrap()
        .conflict;
    assert_eq!(conflict.window_seconds, 300);
    assert!(!conflict.warn_on_intent_overlap);
    assert!(!conflict.escalate_on_violation);
}

#[test]
fn conflict_section_with_partial_fields_keeps_other_defaults() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(
        &path,
        "[supervisor]\n[supervisor.conflict]\nwindow_seconds = 60\n",
    );
    let conflict = load_config_file(&path)
        .unwrap()
        .unwrap()
        .config
        .supervisor
        .unwrap()
        .conflict;
    assert_eq!(conflict.window_seconds, 60);
    assert!(conflict.warn_on_intent_overlap);
    assert!(conflict.escalate_on_violation);
}

#[test]
fn pre_v05_config_without_conflict_section_loads() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    // A v0.4-style config: supervisor enabled but no [supervisor.conflict].
    write_file(
        &path,
        "default_cli = \"claude\"\n\
             [supervisor]\n\
             enabled = true\n\
             agent_approval = \"auto\"\n",
    );
    let config = load_config_file(&path).unwrap().unwrap().config;
    assert!(config.coordinated_by_default());
    let supervisor = config.supervisor.unwrap();
    // The conflict sub-table defaults to ConflictConfig::default().
    assert_eq!(supervisor.conflict, ConflictConfig::default());
}

#[test]
fn conflict_config_round_trips_through_save_and_load() {
    let tmp = TempDir::new().unwrap();
    let config_path = tmp.path().join("config.toml");
    let original = PawConfig {
        supervisor: Some(SupervisorConfig {
            conflict: ConflictConfig {
                window_seconds: 90,
                warn_on_intent_overlap: false,
                escalate_on_violation: true,
            },
            ..Default::default()
        }),
        ..Default::default()
    };
    save_config_to(&config_path, &original).unwrap();
    let loaded = load_config_file(&config_path).unwrap().unwrap().config;
    assert_eq!(loaded.supervisor, original.supervisor);
}

// --- GovernanceConfig (governance-config v0.5.0) ---

/// Helper: lays out a repo with `.git-paw/config.toml` and an optional
/// `SpecKit` `memory/constitution.md` so the `load_config_from`
/// auto-wiring path can be exercised end-to-end.
fn write_repo_config(repo_root: &Path, toml: &str) {
    write_file(&repo_config_path(repo_root), toml);
}

fn missing_global(tmp: &TempDir) -> PathBuf {
    tmp.path().join("nonexistent-global").join("config.toml")
}

// 3.2 All paths populated.
#[test]
fn governance_all_paths_populated() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(
        &path,
        "[governance]\n\
             adr = \"docs/adr\"\n\
             test_strategy = \"docs/test-strategy.md\"\n\
             security = \"docs/security-checklist.md\"\n\
             dod = \"docs/definition-of-done.md\"\n\
             constitution = \".specify/memory/constitution.md\"\n",
    );

    let config = load_config_file(&path).unwrap().unwrap().config;
    assert_eq!(
        config.governance.adr.as_deref(),
        Some(Path::new("docs/adr"))
    );
    assert_eq!(
        config.governance.test_strategy.as_deref(),
        Some(Path::new("docs/test-strategy.md"))
    );
    assert_eq!(
        config.governance.security.as_deref(),
        Some(Path::new("docs/security-checklist.md"))
    );
    assert_eq!(
        config.governance.dod.as_deref(),
        Some(Path::new("docs/definition-of-done.md"))
    );
    assert_eq!(
        config.governance.constitution.as_deref(),
        Some(Path::new(".specify/memory/constitution.md"))
    );
}

// 3.3 Partial paths.
#[test]
fn governance_partial_paths_only_some_fields_populated() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(
        &path,
        "[governance]\n\
             dod = \"docs/dod.md\"\n\
             security = \"docs/security.md\"\n",
    );

    let config = load_config_file(&path).unwrap().unwrap().config;
    assert_eq!(
        config.governance.dod.as_deref(),
        Some(Path::new("docs/dod.md"))
    );
    assert_eq!(
        config.governance.security.as_deref(),
        Some(Path::new("docs/security.md"))
    );
    assert!(config.governance.adr.is_none());
    assert!(config.governance.test_strategy.is_none());
    assert!(config.governance.constitution.is_none());
}

// 3.4 Absolute path preserved as-is.
#[test]
fn governance_absolute_path_preserved_as_is() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(&path, "[governance]\nadr = \"/absolute/path/to/adr\"\n");

    let config = load_config_file(&path).unwrap().unwrap().config;
    assert_eq!(
        config.governance.adr,
        Some(PathBuf::from("/absolute/path/to/adr"))
    );
}

// 3.5 Non-existent path loads cleanly without error.
#[test]
fn governance_nonexistent_path_loads_cleanly() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(&path, "[governance]\ndod = \"docs/never-existed.md\"\n");

    let config = load_config_file(&path).unwrap().unwrap().config;
    assert_eq!(
        config.governance.dod,
        Some(PathBuf::from("docs/never-existed.md"))
    );
}

// 3.6 Round-trip via save → load.
#[test]
fn governance_round_trips_through_save_and_load() {
    let tmp = TempDir::new().unwrap();
    let config_path = tmp.path().join("config.toml");

    let original = PawConfig {
        governance: GovernanceConfig {
            adr: Some(PathBuf::from("docs/adr")),
            test_strategy: Some(PathBuf::from("docs/test-strategy.md")),
            security: Some(PathBuf::from("docs/security.md")),
            dod: Some(PathBuf::from("docs/dod.md")),
            constitution: Some(PathBuf::from(".specify/memory/constitution.md")),
            readme: Some(PathBuf::from("README.md")),
            docs: Some(PathBuf::from("docs/src")),
        },
        ..Default::default()
    };

    save_config_to(&config_path, &original).unwrap();
    let loaded = load_config_file(&config_path).unwrap().unwrap().config;
    assert_eq!(loaded.governance, original.governance);
}

// 3.8 GovernanceConfig::default() exposes only the documented path fields
// (no `gates` field) — compile-time-style assertion via destructuring.
#[test]
fn governance_default_has_only_path_fields() {
    // If a future change adds a `gates` (or any other) field, this
    // destructure stops compiling, forcing the change author to
    // revisit the capability boundary explicitly.
    let GovernanceConfig {
        adr,
        test_strategy,
        security,
        dod,
        constitution,
        readme,
        docs,
    } = GovernanceConfig::default();
    assert!(adr.is_none());
    assert!(test_strategy.is_none());
    assert!(security.is_none());
    assert!(dod.is_none());
    assert!(constitution.is_none());
    assert!(readme.is_none());
    assert!(docs.is_none());
}

// governance-config delta: readme + docs parse from [governance].
#[test]
fn governance_parses_readme_and_docs_fields() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(
        &path,
        "[governance]\n\
             readme = \"README.md\"\n\
             docs = \"docs/src\"\n",
    );
    let config = load_config_file(&path).unwrap().unwrap().config;
    assert_eq!(config.governance.readme, Some(PathBuf::from("README.md")));
    assert_eq!(config.governance.docs, Some(PathBuf::from("docs/src")));
}

// governance-config delta: readme + docs default to None when omitted.
#[test]
fn governance_readme_and_docs_default_to_none_when_omitted() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(&path, "[governance]\ndod = \"docs/dod.md\"\n");
    let config = load_config_file(&path).unwrap().unwrap().config;
    assert!(config.governance.readme.is_none());
    assert!(config.governance.docs.is_none());
    assert_eq!(config.governance.dod, Some(PathBuf::from("docs/dod.md")));
}

// governance-config delta: readme + docs survive round-trip serialization.
#[test]
fn governance_readme_and_docs_round_trip() {
    let original = GovernanceConfig {
        readme: Some(PathBuf::from("README.md")),
        docs: Some(PathBuf::from("docs/src")),
        ..Default::default()
    };
    let toml_str = crate::config::wire::test_support::to_toml(&original).unwrap();
    let reparsed: GovernanceConfig =
        crate::config::wire::test_support::from_toml(&toml_str).unwrap();
    assert_eq!(reparsed.readme, original.readme);
    assert_eq!(reparsed.docs, original.docs);
}

// 4.1 Auto-wires constitution when SpecKit detected + field unset.
#[test]
fn governance_auto_wires_constitution_when_speckit_detected() {
    let tmp = TempDir::new().unwrap();
    let repo_root = tmp.path().join("repo");
    let specify = repo_root.join(".specify");
    let specs = specify.join("specs");
    let memory = specify.join("memory");
    fs::create_dir_all(&specs).unwrap();
    fs::create_dir_all(&memory).unwrap();
    let constitution = memory.join("constitution.md");
    fs::write(&constitution, "# Constitution\n").unwrap();

    write_repo_config(
        &repo_root,
        "[specs]\n\
             type = \"speckit\"\n\
             dir = \".specify/specs\"\n",
    );

    let config = load_config_from(&missing_global(&tmp), &repo_root)
        .unwrap()
        .config;
    assert_eq!(
        config.governance.constitution.as_deref(),
        Some(constitution.as_path())
    );
}

// 4.2 Explicit governance.constitution preserved unchanged.
#[test]
fn governance_explicit_constitution_preserved_over_auto_wiring() {
    let tmp = TempDir::new().unwrap();
    let repo_root = tmp.path().join("repo");
    let specify = repo_root.join(".specify");
    let specs = specify.join("specs");
    let memory = specify.join("memory");
    fs::create_dir_all(&specs).unwrap();
    fs::create_dir_all(&memory).unwrap();
    fs::write(memory.join("constitution.md"), "# Constitution\n").unwrap();

    write_repo_config(
        &repo_root,
        "[specs]\n\
             type = \"speckit\"\n\
             dir = \".specify/specs\"\n\
             [governance]\n\
             constitution = \"docs/principles.md\"\n",
    );

    let config = load_config_from(&missing_global(&tmp), &repo_root)
        .unwrap()
        .config;
    assert_eq!(
        config.governance.constitution,
        Some(PathBuf::from("docs/principles.md"))
    );
}

// 4.3 Auto-wiring skipped for non-speckit backends.
#[test]
fn governance_auto_wiring_skipped_when_specs_type_is_openspec() {
    let tmp = TempDir::new().unwrap();
    let repo_root = tmp.path().join("repo");
    let specify = repo_root.join(".specify");
    let memory = specify.join("memory");
    fs::create_dir_all(&memory).unwrap();
    fs::write(memory.join("constitution.md"), "# Constitution\n").unwrap();
    fs::create_dir_all(repo_root.join("specs")).unwrap();

    write_repo_config(
        &repo_root,
        "[specs]\n\
             type = \"openspec\"\n\
             dir = \"specs\"\n",
    );

    let config = load_config_from(&missing_global(&tmp), &repo_root)
        .unwrap()
        .config;
    assert!(config.governance.constitution.is_none());
}

// 4.4 Auto-wiring skipped when [specs] is absent entirely.
#[test]
fn governance_auto_wiring_skipped_when_specs_section_absent() {
    let tmp = TempDir::new().unwrap();
    let repo_root = tmp.path().join("repo");
    let memory = repo_root.join(".specify").join("memory");
    fs::create_dir_all(&memory).unwrap();
    fs::write(memory.join("constitution.md"), "# Constitution\n").unwrap();
    fs::create_dir_all(repo_root.join(".git-paw")).unwrap();

    write_repo_config(&repo_root, "default_cli = \"claude\"\n");

    let config = load_config_from(&missing_global(&tmp), &repo_root)
        .unwrap()
        .config;
    assert!(config.governance.constitution.is_none());
}

// 4.5 SpecKit active but constitution.md absent → stays None, no error.
#[test]
fn governance_auto_wiring_skipped_when_constitution_md_absent() {
    let tmp = TempDir::new().unwrap();
    let repo_root = tmp.path().join("repo");
    let specs = repo_root.join(".specify").join("specs");
    fs::create_dir_all(&specs).unwrap();
    // No memory/constitution.md.

    write_repo_config(
        &repo_root,
        "[specs]\n\
             type = \"speckit\"\n\
             dir = \".specify/specs\"\n",
    );

    let config = load_config_from(&missing_global(&tmp), &repo_root)
        .unwrap()
        .config;
    assert!(config.governance.constitution.is_none());
}

// 4.6 Explicit empty-string constitution preserved as Some("").
#[test]
fn governance_explicit_empty_string_constitution_suppresses_auto_wiring() {
    let tmp = TempDir::new().unwrap();
    let repo_root = tmp.path().join("repo");
    let specify = repo_root.join(".specify");
    let specs = specify.join("specs");
    let memory = specify.join("memory");
    fs::create_dir_all(&specs).unwrap();
    fs::create_dir_all(&memory).unwrap();
    fs::write(memory.join("constitution.md"), "# Constitution\n").unwrap();

    write_repo_config(
        &repo_root,
        "[specs]\n\
             type = \"speckit\"\n\
             dir = \".specify/specs\"\n\
             [governance]\n\
             constitution = \"\"\n",
    );

    let config = load_config_from(&missing_global(&tmp), &repo_root)
        .unwrap()
        .config;
    assert_eq!(config.governance.constitution, Some(PathBuf::from("")));
}

// Merge: global and repo each contribute independent paths.
#[test]
fn governance_merge_fields_independently_across_global_and_repo() {
    let tmp = TempDir::new().unwrap();
    let global_path = tmp.path().join("global").join("config.toml");
    let repo_root = tmp.path().join("repo");
    fs::create_dir_all(&repo_root).unwrap();

    write_file(&global_path, "[governance]\nadr = \"docs/adr\"\n");
    write_file(
        &repo_config_path(&repo_root),
        "[governance]\ndod = \"docs/dod.md\"\n",
    );

    let config = load_config_from(&global_path, &repo_root).unwrap().config;
    assert_eq!(config.governance.adr, Some(PathBuf::from("docs/adr")));
    assert_eq!(config.governance.dod, Some(PathBuf::from("docs/dod.md")));
}

// Merge precedence: repo wins per-field when both set.
#[test]
fn governance_merge_repo_wins_per_field_when_both_set() {
    let tmp = TempDir::new().unwrap();
    let global_path = tmp.path().join("global").join("config.toml");
    let repo_root = tmp.path().join("repo");
    fs::create_dir_all(&repo_root).unwrap();

    write_file(&global_path, "[governance]\nadr = \"docs/global-adr\"\n");
    write_file(
        &repo_config_path(&repo_root),
        "[governance]\nadr = \"docs/repo-adr\"\n",
    );

    let config = load_config_from(&global_path, &repo_root).unwrap().config;
    assert_eq!(config.governance.adr, Some(PathBuf::from("docs/repo-adr")));
}

// load_repo_config also applies auto-wiring.
#[test]
fn governance_load_repo_config_also_auto_wires_constitution() {
    let tmp = TempDir::new().unwrap();
    let repo_root = tmp.path().join("repo");
    let specify = repo_root.join(".specify");
    let specs = specify.join("specs");
    let memory = specify.join("memory");
    fs::create_dir_all(&specs).unwrap();
    fs::create_dir_all(&memory).unwrap();
    let constitution = memory.join("constitution.md");
    fs::write(&constitution, "# Constitution\n").unwrap();

    write_repo_config(
        &repo_root,
        "[specs]\n\
             type = \"speckit\"\n\
             dir = \".specify/specs\"\n",
    );

    let config = load_repo_config(&repo_root).unwrap().config;
    assert_eq!(
        config.governance.constitution.as_deref(),
        Some(constitution.as_path())
    );
}

// --- load_config user_config_path override (config-test-isolation) ---

#[test]
fn load_config_with_some_pins_global_to_override_path() {
    let tmp = TempDir::new().unwrap();
    let repo_root = tmp.path().join("repo");
    fs::create_dir_all(&repo_root).unwrap();

    let global_a = tmp.path().join("global-A.toml");
    let global_b = tmp.path().join("global-B.toml");
    write_file(&global_a, "[clis.cli-A]\ncommand = \"/bin/a\"\n");
    write_file(&global_b, "[clis.cli-B]\ncommand = \"/bin/b\"\n");

    let config = load_config(&repo_root, Some(&global_a)).unwrap().config;
    assert!(config.clis.contains_key("cli-A"));
    assert!(!config.clis.contains_key("cli-B"));
}

#[test]
fn load_config_with_some_nonexistent_returns_defaults() {
    let tmp = TempDir::new().unwrap();
    let repo_root = tmp.path().join("repo");
    fs::create_dir_all(&repo_root).unwrap();
    let missing = tmp.path().join("does-not-exist.toml");

    let config = load_config(&repo_root, Some(&missing)).unwrap().config;
    assert_eq!(config, PawConfig::default());
}

// Note: a `load_config_with_none_reads_platform_default_global` test is
// intentionally omitted. Asserting that `None` resolves to
// `global_config_path()` would require either writing to the dev
// machine's real `~/Library/Application Support/git-paw/config.toml`
// (polluting it) or `serial_test` + env-var manipulation of `HOME` /
// `XDG_CONFIG_HOME` (brittle, slows the suite). The `None` branch is
// covered behaviourally by the 8 production call sites in `src/main.rs`
// and the v0.4 test suite that continues to pass.

#[test]
fn load_config_override_does_not_affect_repo_resolution() {
    let tmp = TempDir::new().unwrap();
    let repo_root = tmp.path().join("repo");
    fs::create_dir_all(&repo_root).unwrap();
    write_file(&repo_config_path(&repo_root), "default_cli = \"claude\"\n");

    let global_path = tmp.path().join("global.toml");
    write_file(&global_path, "default_cli = \"gemini\"\n");

    let config = load_config(&repo_root, Some(&global_path)).unwrap().config;
    assert_eq!(config.default_cli.as_deref(), Some("claude"));
}

// Maps to scenario "GovernanceConfig has no gates field" from
// governance-config. The struct does not enable `deny_unknown_fields`, so
// unknown sections deserialise silently; this test asserts the round-trip
// representation omits any `[governance.gates]` section and the loaded
// governance config keeps only the documented document-pointer fields.
// (test-coverage-v0-5-0 task 9.1)
#[test]
fn governance_config_rejects_gates_field() {
    let toml_input = "[governance]\ndod = \"docs/dod.md\"\n[governance.gates]\ndod = true\n";
    let cfg: PawConfig =
        crate::config::wire::test_support::parse_config(toml_input).expect("toml parse");
    let gov = cfg.governance;
    assert_eq!(gov.dod.as_deref(), Some(Path::new("docs/dod.md")));

    let round_trip = crate::config::wire::test_support::to_toml(&gov).expect("serialise gov");
    assert!(
        !round_trip.contains("gates"),
        "GovernanceConfig must not round-trip a `gates` field; got: {round_trip}"
    );
    assert!(
        !round_trip.contains("[governance.gates]"),
        "GovernanceConfig must not round-trip a `[governance.gates]` section; got: {round_trip}"
    );
}

// -----------------------------------------------------------------------
// supervisor-pane-affordances: `[layout].border_affordances` config field
// (spec requirement "border_affordances config field").
// -----------------------------------------------------------------------

/// Scenario: Default true applies all affordances — absent `[layout]`
/// section resolves to `true`.
#[test]
fn border_affordances_defaults_to_true_when_layout_absent() {
    let cfg: PawConfig =
        crate::config::wire::test_support::parse_config("default_cli = \"claude\"\n")
            .expect("toml parse");
    assert!(
        cfg.layout.is_none(),
        "no [layout] section should parse as None"
    );
    assert!(
        cfg.border_affordances_enabled(),
        "border affordances default to on when [layout] is absent"
    );
}

/// Scenario: Default true — `[layout]` present but `border_affordances`
/// unset still resolves to `true`.
#[test]
fn border_affordances_defaults_to_true_when_field_unset() {
    let cfg: PawConfig =
        crate::config::wire::test_support::parse_config("[layout]\n").expect("toml parse");
    assert!(
        cfg.border_affordances_enabled(),
        "border affordances default to on when the field is unset"
    );
}

/// Scenario: Explicit false skips all affordances.
#[test]
fn border_affordances_explicit_false_resolves_off() {
    let cfg: PawConfig =
        crate::config::wire::test_support::parse_config("[layout]\nborder_affordances = false\n")
            .expect("toml parse");
    assert_eq!(cfg.layout.as_ref().unwrap().border_affordances, Some(false));
    assert!(
        !cfg.border_affordances_enabled(),
        "explicit false must resolve to off"
    );
}

/// Scenario: Explicit true round-trips and resolves on.
#[test]
fn border_affordances_explicit_true_resolves_on() {
    let cfg: PawConfig =
        crate::config::wire::test_support::parse_config("[layout]\nborder_affordances = true\n")
            .expect("toml parse");
    assert!(cfg.border_affordances_enabled());
}

/// `merged_with`: an overlay `[layout]` wins over the base layout.
#[test]
fn layout_overlay_wins_in_merge() {
    let base: PawConfig =
        crate::config::wire::test_support::parse_config("[layout]\nborder_affordances = true\n")
            .expect("base");
    let overlay: PawConfig =
        crate::config::wire::test_support::parse_config("[layout]\nborder_affordances = false\n")
            .expect("overlay");
    let merged = base.merged_with(&overlay);
    assert!(
        !merged.border_affordances_enabled(),
        "overlay [layout] must win in the merge"
    );
}

/// `merged_with`: an absent overlay `[layout]` preserves the base layout.
#[test]
fn layout_base_preserved_when_overlay_absent() {
    let base: PawConfig =
        crate::config::wire::test_support::parse_config("[layout]\nborder_affordances = false\n")
            .expect("base");
    let overlay: PawConfig =
        crate::config::wire::test_support::parse_config("default_cli = \"claude\"\n")
            .expect("overlay");
    let merged = base.merged_with(&overlay);
    assert!(
        !merged.border_affordances_enabled(),
        "base [layout] must survive when the overlay has none"
    );
}

// --- [layout] agent-grid keys (configurable-agent-grid) ---

/// Scenario "Agent grid dimensions are configurable": each source of a grid
/// setting resolves in precedence order — flag, then config, then default.
#[test]
fn grid_settings_resolve_flag_then_config_then_default() {
    use crate::surface::{DEFAULT_AGENTS_PER_ROW, DEFAULT_MAX_AGENTS};
    for (toml, flag, expected_max, expected_per_row) in [
        ("", None, DEFAULT_MAX_AGENTS, DEFAULT_AGENTS_PER_ROW),
        (
            "[layout]\nborder_affordances = false\n",
            None,
            DEFAULT_MAX_AGENTS,
            DEFAULT_AGENTS_PER_ROW,
        ),
        (
            "[layout]\nmax_agents = 30\n",
            None,
            30,
            DEFAULT_AGENTS_PER_ROW,
        ),
        (
            "[layout]\nmax_agents = 10\n",
            Some(12),
            12,
            DEFAULT_AGENTS_PER_ROW,
        ),
        ("", Some(12), 12, DEFAULT_AGENTS_PER_ROW),
        (
            "[layout]\nagents_per_row = 3\n",
            None,
            DEFAULT_MAX_AGENTS,
            3,
        ),
    ] {
        let cfg: PawConfig =
            crate::config::wire::test_support::parse_config(toml).expect("toml parse");
        let grid = cfg.grid_settings(flag);
        assert_eq!(
            grid.max_agents, expected_max,
            "max_agents for {toml:?} / {flag:?}"
        );
        assert_eq!(
            grid.agents_per_row, expected_per_row,
            "agents_per_row for {toml:?}"
        );
    }
}

/// Scenario "Zero is rejected": a `0` for either key fails loading with an
/// error naming that key.
#[test]
fn a_zero_grid_key_fails_loading_naming_the_key() {
    for key in ["max_agents", "agents_per_row"] {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("config.toml");
        write_file(&path, &format!("[layout]\n{key} = 0\n"));
        let err = load_config_file(&path).expect_err("a zero grid key must fail loading");
        let msg = err.to_string();
        assert!(msg.contains(key), "error must name {key}: {msg}");
    }
}

/// The grid keys round-trip through save and load, and a config without them
/// writes neither key.
#[test]
fn grid_keys_round_trip_and_stay_absent_when_unset() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(&path, "[layout]\nmax_agents = 30\nagents_per_row = 3\n");
    let config = load_config_file(&path).unwrap().unwrap().config;
    let round_trip_path = tmp.path().join("round-trip.toml");
    save_config_to(&round_trip_path, &config).unwrap();
    let reloaded = load_config_file(&round_trip_path).unwrap().unwrap().config;
    assert_eq!(reloaded.grid_settings(None), config.grid_settings(None));
    assert_eq!(reloaded.grid_settings(None).max_agents, 30);
    assert_eq!(reloaded.grid_settings(None).agents_per_row, 3);

    let old_path = tmp.path().join("old.toml");
    write_file(&old_path, "[layout]\nborder_affordances = false\n");
    let old = load_config_file(&old_path).unwrap().unwrap().config;
    save_config_to(&round_trip_path, &old).unwrap();
    let written = std::fs::read_to_string(&round_trip_path).unwrap();
    assert!(
        !written.contains("max_agents") && !written.contains("agents_per_row"),
        "unset grid keys must not be written, got:\n{written}"
    );
}

// --- opsx role-gating config (opsx-role-gating 1.4) ---

#[test]
fn role_gating_section_present_but_field_absent_resolves_warn() {
    let config: PawConfig =
        crate::config::wire::test_support::parse_config("[opsx]\n").expect("parses");
    assert_eq!(config.role_gating_mode(), RoleGatingMode::Warn);
}

#[test]
fn role_gating_parses_each_variant() {
    // One row per RoleGatingMode wire value -> resolved mode.
    for (value, expected) in [
        ("warn", RoleGatingMode::Warn),
        ("block", RoleGatingMode::Block),
        ("off", RoleGatingMode::Off),
    ] {
        let config: PawConfig = crate::config::wire::test_support::parse_config(&format!(
            "[opsx]\nrole_gating = \"{value}\"\n"
        ))
        .unwrap_or_else(|e| panic!("role_gating = {value:?} must parse: {e}"));
        assert_eq!(
            config.role_gating_mode(),
            expected,
            "role_gating = {value:?}"
        );
    }
}

#[test]
fn role_gating_invalid_value_is_a_parse_error() {
    let err = crate::config::wire::test_support::from_toml::<PawConfig>(
        "[opsx]\nrole_gating = \"loud\"\n",
    )
    .unwrap_err();
    assert!(
        err.to_string().contains("role_gating") || err.to_string().contains("variant"),
        "got: {err}"
    );
}

#[test]
fn role_gating_mode_round_trips_through_toml() {
    let config = PawConfig {
        opsx: Some(OpsxConfig {
            role_gating: Some(RoleGatingMode::Block),
        }),
        ..Default::default()
    };
    let serialized = crate::config::wire::test_support::to_toml(&config).expect("serializes");
    assert!(
        serialized.contains("role_gating = \"block\""),
        "got: {serialized}"
    );
    let reparsed: PawConfig =
        crate::config::wire::test_support::parse_config(&serialized).expect("re-parses");
    assert_eq!(reparsed.role_gating_mode(), RoleGatingMode::Block);
}

#[test]
fn opsx_section_merges_with_overlay_winning() {
    let base: PawConfig =
        crate::config::wire::test_support::parse_config("[opsx]\nrole_gating = \"warn\"\n")
            .expect("base parses");
    let overlay: PawConfig =
        crate::config::wire::test_support::parse_config("[opsx]\nrole_gating = \"block\"\n")
            .expect("overlay parses");
    let merged = base.merged_with(&overlay);
    assert_eq!(merged.role_gating_mode(), RoleGatingMode::Block);
}

#[test]
fn opsx_section_base_preserved_when_overlay_absent() {
    let base: PawConfig =
        crate::config::wire::test_support::parse_config("[opsx]\nrole_gating = \"off\"\n")
            .expect("base parses");
    let overlay: PawConfig =
        crate::config::wire::test_support::parse_config("default_cli = \"claude\"\n")
            .expect("overlay");
    let merged = base.merged_with(&overlay);
    assert_eq!(merged.role_gating_mode(), RoleGatingMode::Off);
}

#[test]
fn supervisor_auto_revert_defaults_false() {
    let config: PawConfig =
        crate::config::wire::test_support::parse_config("[supervisor]\nenabled = true\n")
            .expect("parses");
    let sup = config.supervisor.expect("supervisor present");
    assert!(!sup.auto_revert(), "auto_revert defaults to false");
}

#[test]
fn supervisor_auto_revert_explicit_true() {
    let config: PawConfig = crate::config::wire::test_support::parse_config(
        "[supervisor]\nenabled = true\nauto_revert = true\n",
    )
    .expect("parses");
    let sup = config.supervisor.expect("supervisor present");
    assert!(sup.auto_revert());
}

// --- [supervisor.tell] (supervisor-tell change) ---

#[test]
fn tell_config_defaults_when_table_absent() {
    // A v0.5.0 `[supervisor]` with no `[supervisor.tell]` table loads the
    // documented defaults: feedback mode, 60s inventory max age.
    let config: PawConfig =
        crate::config::wire::test_support::parse_config("[supervisor]\nenabled = true\n")
            .expect("parses");
    let sup = config.supervisor.expect("supervisor present");
    assert_eq!(sup.tell.mode, TellMode::Feedback);
    assert_eq!(sup.tell.inventory_max_age_seconds, 60);
    assert!(sup.tell.is_default());
}

#[test]
fn tell_config_parses_each_mode() {
    // One row per TellMode wire value -> (mode, inventory max age,
    // is_default). An explicit `feedback` with no other keys still resolves
    // the default values; `send-keys` with a custom age is a non-default
    // table.
    for (fixture, expected_mode, expected_max_age, expected_is_default) in [
        (
            "[supervisor]\nenabled = true\n[supervisor.tell]\nmode = \"feedback\"\n",
            TellMode::Feedback,
            60,
            true,
        ),
        (
            "[supervisor]\nenabled = true\n[supervisor.tell]\nmode = \"send-keys\"\ninventory_max_age_seconds = 15\n",
            TellMode::SendKeys,
            15,
            false,
        ),
    ] {
        let config: PawConfig = crate::config::wire::test_support::parse_config(fixture)
            .unwrap_or_else(|e| panic!("{fixture:?} must parse: {e}"));
        let tell = config.supervisor.expect("supervisor present").tell;
        assert_eq!(tell.mode, expected_mode, "mode for {fixture:?}");
        assert_eq!(
            tell.inventory_max_age_seconds, expected_max_age,
            "inventory_max_age_seconds for {fixture:?}"
        );
        assert_eq!(
            tell.is_default(),
            expected_is_default,
            "is_default for {fixture:?}"
        );
    }
}

#[test]
fn tell_config_rejects_unknown_mode() {
    let err = crate::config::wire::test_support::parse_config(
        "[supervisor]\nenabled = true\n[supervisor.tell]\nmode = \"shout\"\n",
    )
    .unwrap_err();
    assert!(
        err.to_string().contains("shout") || err.to_string().contains("mode"),
        "unknown mode should be a parse error; got {err}"
    );
}

#[test]
fn tell_config_all_default_table_round_trips_without_emitting_tell() {
    // An all-default tell table is skipped on serialize so v0.5.0 configs
    // stay byte-stable.
    let sup = SupervisorConfig {
        ..SupervisorConfig::default()
    };
    let config = PawConfig {
        supervisor: Some(sup),
        ..PawConfig::default()
    };
    let serialized =
        crate::config::wire::test_support::to_toml_pretty(&config).expect("serializes");
    assert!(
        !serialized.contains("[supervisor.tell]"),
        "all-default tell table must be omitted; got:\n{serialized}"
    );
    let reparsed: PawConfig =
        crate::config::wire::test_support::parse_config(&serialized).expect("re-parses");
    assert_eq!(config, reparsed);
}

// --- [mcp] configuration section (mcp-server-identity) ---

// configuration delta — Scenario: Config with [mcp] name parses the field.
#[test]
fn mcp_name_parses_to_some() {
    let config: PawConfig =
        crate::config::wire::test_support::parse_config("[mcp]\nname = \"my-project\"\n")
            .expect("parses");
    assert_eq!(config.mcp.name, Some("my-project".to_string()));
    assert_eq!(config.mcp_server_name(), "my-project");
}

// Backward compatibility: a representative pre-v0.7.0 config (no [mcp]
// section) still parses unchanged.
#[test]
fn pre_existing_config_without_mcp_loads() {
    let prior = "default_cli = \"claude\"\nmouse = true\n\n[broker]\nenabled = true\nport = 9119\n\n[supervisor]\nenabled = true\n";
    let config: PawConfig = crate::config::wire::test_support::parse_config(prior)
        .expect("prior config must still parse");
    assert_eq!(config.mcp, McpConfig::default());
}

// configuration delta — Scenario: MCP config survives round-trip
// serialization.
#[test]
fn mcp_config_round_trips_through_toml() {
    let config = PawConfig {
        mcp: McpConfig {
            name: Some("my-project".to_string()),
            allow_repo_writes: true,
        },
        ..PawConfig::default()
    };
    let serialized = crate::config::wire::test_support::to_toml(&config).expect("serializes");
    let reparsed: PawConfig =
        crate::config::wire::test_support::parse_config(&serialized).expect("re-parses");
    assert_eq!(reparsed.mcp, config.mcp);
}

// An all-default [mcp] table (name = None) is omitted on serialize so
// pre-existing configs stay byte-stable.
#[test]
fn mcp_default_omits_name_on_serialize() {
    let config = PawConfig::default();
    let serialized =
        crate::config::wire::test_support::to_toml_pretty(&config).expect("serializes");
    assert!(
        !serialized.contains("name ="),
        "default [mcp] must not emit a name; got:\n{serialized}"
    );
    let reparsed: PawConfig =
        crate::config::wire::test_support::parse_config(&serialized).expect("re-parses");
    assert_eq!(config, reparsed);
}

// merged_with: a repo-level [mcp].name wins over the global one.
#[test]
fn mcp_overlay_name_wins_in_merge() {
    let base: PawConfig =
        crate::config::wire::test_support::parse_config("[mcp]\nname = \"global-name\"\n")
            .expect("base");
    let overlay: PawConfig =
        crate::config::wire::test_support::parse_config("[mcp]\nname = \"repo-name\"\n")
            .expect("overlay");
    let merged = base.merged_with(&overlay);
    assert_eq!(merged.mcp.name, Some("repo-name".to_string()));
}

// merged_with: an absent overlay [mcp].name preserves the base name.
#[test]
fn mcp_base_name_preserved_when_overlay_absent() {
    let base: PawConfig =
        crate::config::wire::test_support::parse_config("[mcp]\nname = \"global-name\"\n")
            .expect("base");
    let overlay: PawConfig =
        crate::config::wire::test_support::parse_config("default_cli = \"claude\"\n")
            .expect("overlay");
    let merged = base.merged_with(&overlay);
    assert_eq!(merged.mcp.name, Some("global-name".to_string()));
}

// core-configuration "MCP configuration section" — Scenario: Config with
// [mcp] allow_repo_writes parses the field.
#[test]
fn mcp_allow_repo_writes_parses_from_the_repository_config() {
    let tmp = TempDir::new().unwrap();
    let global = tmp.path().join("global.toml");
    write_file(
        &tmp.path().join(".git-paw/config.toml"),
        "[mcp]\nallow_repo_writes = true\n",
    );
    let config = load_config_from(&global, tmp.path()).expect("loads").config;
    assert!(config.mcp.allow_repo_writes);
}

// Scenario: Config without [mcp] section loads with defaults.
#[test]
fn mcp_allow_repo_writes_defaults_to_false() {
    let config: PawConfig =
        crate::config::wire::test_support::parse_config("default_cli = \"claude\"\n")
            .expect("parses");
    assert_eq!(config.mcp, McpConfig::default());
    assert!(!config.mcp.allow_repo_writes);
    assert!(config.mcp.name.is_none());
}

// Scenario: The user-level config cannot enable repository writes.
#[test]
fn user_level_config_cannot_enable_repo_writes() {
    let tmp = TempDir::new().unwrap();
    let global = tmp.path().join("global.toml");
    write_file(&global, "[mcp]\nallow_repo_writes = true\n");
    write_file(
        &tmp.path().join(".git-paw/config.toml"),
        "[mcp]\nname = \"repo\"\n",
    );
    let config = load_config_from(&global, tmp.path()).expect("loads").config;
    assert!(!config.mcp.allow_repo_writes);
    assert_eq!(config.mcp.name.as_deref(), Some("repo"));
}

// Scenario: A false switch is not serialized.
#[test]
fn false_allow_repo_writes_is_not_serialized() {
    let config = PawConfig {
        mcp: McpConfig {
            name: Some("x".to_string()),
            allow_repo_writes: false,
        },
        ..PawConfig::default()
    };
    let serialized =
        crate::config::wire::test_support::to_toml_pretty(&config).expect("serializes");
    assert!(
        !serialized.contains("allow_repo_writes"),
        "got:\n{serialized}"
    );
}

#[test]
fn generated_template_documents_allow_repo_writes_commented_out() {
    let template = generate_default_config();
    assert!(template.contains("# allow_repo_writes = false"));
    let config: PawConfig =
        crate::config::wire::test_support::parse_config(&template).expect("template parses");
    assert!(!config.mcp.allow_repo_writes);
}

// --- worktree_placement (worktree-embedded-placement) ---

#[test]
fn worktree_placement_parses_and_resolves() {
    // One row per wire value plus the absent case: the parsed
    // `Option<WorktreePlacement>` field and the resolved placement.
    for (fixture, expected_field, expected_resolved) in [
        (
            "worktree_placement = \"child\"\n",
            Some(WorktreePlacement::Child),
            WorktreePlacement::Child,
        ),
        (
            "worktree_placement = \"sibling\"\n",
            Some(WorktreePlacement::Sibling),
            WorktreePlacement::Sibling,
        ),
        (
            "default_cli = \"claude\"\n",
            None,
            WorktreePlacement::Sibling,
        ),
    ] {
        let cfg: PawConfig = crate::config::wire::test_support::parse_config(fixture)
            .unwrap_or_else(|e| panic!("{fixture:?} must parse: {e}"));
        assert_eq!(
            cfg.worktree_placement, expected_field,
            "field for {fixture:?}"
        );
        assert_eq!(
            cfg.worktree_placement(),
            expected_resolved,
            "resolved for {fixture:?}"
        );
    }
}

#[test]
fn worktree_placement_repo_overrides_global() {
    let tmp = TempDir::new().unwrap();
    let global_path = tmp.path().join("global").join("config.toml");
    let repo_root = tmp.path().join("repo");
    fs::create_dir_all(&repo_root).unwrap();

    write_file(&global_path, "worktree_placement = \"sibling\"\n");
    write_file(
        &repo_config_path(&repo_root),
        "worktree_placement = \"child\"\n",
    );

    let config = load_config_from(&global_path, &repo_root).unwrap().config;
    assert_eq!(config.worktree_placement(), WorktreePlacement::Child);
}

#[test]
fn worktree_placement_survives_round_trip() {
    let cfg = PawConfig {
        worktree_placement: Some(WorktreePlacement::Child),
        ..PawConfig::default()
    };
    let serialized = crate::config::wire::test_support::to_toml_pretty(&cfg).expect("serialize");
    let reparsed: PawConfig =
        crate::config::wire::test_support::parse_config(&serialized).expect("reparse");
    assert_eq!(reparsed.worktree_placement(), WorktreePlacement::Child);
}

#[test]
fn worktree_placement_default_skipped_on_serialize() {
    // A default (absent) placement must not appear in serialized output so
    // pre-existing configs round-trip byte-stably.
    let cfg = PawConfig::default();
    let serialized = crate::config::wire::test_support::to_toml_pretty(&cfg).expect("serialize");
    assert!(
        !serialized.contains("worktree_placement"),
        "absent placement must not be serialized; got:\n{serialized}"
    );
}

#[test]
fn worktree_runtime_tables_parse() {
    let tmp = TempDir::new().unwrap();
    let repo_root = tmp.path().join("repo");
    fs::create_dir_all(&repo_root).unwrap();
    write_file(
        &repo_config_path(&repo_root),
        "worktree_placement = \"child\"\n\
         [worktree.env]\n\
         copy = [\".env\", \".env.development\"]\n\
         [worktree.ports]\n\
         base = 3000\n\
         stride = 10\n\
         vars = [\"PORT\", \"VITE_PORT\"]\n",
    );

    let config = load_repo_config(&repo_root).unwrap().config;
    let runtime = config.worktree_runtime();
    assert!(!runtime.is_inert());
    assert_eq!(
        runtime.env.as_ref().unwrap().copy,
        vec![".env".to_string(), ".env.development".to_string()]
    );
    let ports = runtime.ports.as_ref().unwrap();
    assert_eq!(ports.base, 3000);
    assert_eq!(ports.stride, 10);
    assert_eq!(
        ports.vars,
        vec!["PORT".to_string(), "VITE_PORT".to_string()]
    );
    // The new table must not disturb the pre-existing top-level field.
    assert_eq!(config.worktree_placement(), WorktreePlacement::Child);
}

#[test]
fn config_without_worktree_tables_loads_with_provisioning_inert() {
    // "Existing configuration loads unchanged" — a config written by a prior
    // version (no [worktree] table at all) parses with provisioning disabled.
    let tmp = TempDir::new().unwrap();
    let repo_root = tmp.path().join("repo");
    fs::create_dir_all(&repo_root).unwrap();
    write_file(
        &repo_config_path(&repo_root),
        "default_cli = \"claude\"\nworktree_placement = \"child\"\n[broker]\nenabled = true\n",
    );

    let config = load_repo_config(&repo_root).unwrap().config;
    assert!(config.worktree.is_none());
    assert!(config.worktree_runtime().is_inert());
    assert!(worktree_runtime_warnings(&config).is_empty());
}

#[test]
fn worktree_hooks_table_parses_both_commands() {
    let config: PawConfig = crate::config::wire::test_support::parse_config(
        "[worktree.hooks]\n\
         on_create = \"scripts/branch-db.sh {worktree_id}\"\n\
         on_remove = \"scripts/drop-db.sh {worktree_id}\"\n",
    )
    .expect("parse");
    let runtime = config.worktree_runtime();
    assert!(
        !runtime.is_inert(),
        "a hooks table alone activates the table"
    );
    assert_eq!(
        runtime.on_create_hook(),
        Some("scripts/branch-db.sh {worktree_id}")
    );
    assert_eq!(
        runtime.on_remove_hook(),
        Some("scripts/drop-db.sh {worktree_id}")
    );
}

#[test]
fn worktree_hooks_table_accepts_one_command_alone() {
    // Declaring only a teardown hook must not require a create hook.
    let config: PawConfig = crate::config::wire::test_support::parse_config(
        "[worktree.hooks]\non_remove = \"scripts/drop-db.sh {worktree_id}\"\n",
    )
    .expect("parse");
    let runtime = config.worktree_runtime();
    assert_eq!(runtime.on_create_hook(), None);
    assert_eq!(
        runtime.on_remove_hook(),
        Some("scripts/drop-db.sh {worktree_id}")
    );
}

#[test]
fn absent_worktree_hooks_table_declares_no_hooks() {
    // "Absent hooks configuration runs nothing" — env/port provisioning alone
    // leaves both hooks unset, so nothing can be executed.
    let config: PawConfig = crate::config::wire::test_support::parse_config(
        "[worktree.ports]\nbase = 3000\nvars = [\"PORT\"]\n",
    )
    .expect("parse");
    let runtime = config.worktree_runtime();
    assert!(runtime.hooks.is_none());
    assert_eq!(runtime.on_create_hook(), None);
    assert_eq!(runtime.on_remove_hook(), None);
}

#[test]
fn absent_worktree_hooks_skipped_on_serialize() {
    // A worktree table with no hooks must round-trip without inventing the
    // sub-table, so a pre-existing config stays byte-stable.
    let cfg = PawConfig {
        worktree: Some(WorktreeConfig {
            env: None,
            ports: Some(WorktreePortsConfig {
                base: 3000,
                stride: 10,
                vars: vec!["PORT".to_string()],
            }),
            hooks: None,
            shared_deps: None,
        }),
        ..PawConfig::default()
    };
    let serialized = crate::config::wire::test_support::to_toml_pretty(&cfg).expect("serialize");
    assert!(
        !serialized.contains("hooks"),
        "absent [worktree.hooks] must not be serialized; got:\n{serialized}"
    );
}

#[test]
fn worktree_ports_with_empty_vars_assigns_nothing() {
    // "No implicit defaults" — an empty vars list means git-paw supplies no
    // port variables of its own.
    let config: PawConfig = crate::config::wire::test_support::parse_config(
        "[worktree.ports]\nbase = 3000\nstride = 10\n",
    )
    .expect("parse");
    let ports = config.worktree_runtime().ports.expect("ports table");
    assert!(ports.vars.is_empty());
    assert!(ports.stride_warning().is_none());
}

#[test]
fn worktree_ports_stride_below_var_count_warns_and_clamps() {
    let config: PawConfig = crate::config::wire::test_support::parse_config(
        "[worktree.ports]\nbase = 3000\nstride = 1\nvars = [\"A\", \"B\", \"C\"]\n",
    )
    .expect("parse");
    let ports = config.worktree_runtime().ports.expect("ports table");
    assert_eq!(
        ports.effective_stride(),
        3,
        "stride clamps up to vars.len()"
    );

    let warnings = worktree_runtime_warnings(&config);
    assert_eq!(warnings.len(), 1, "got {warnings:?}");
    assert!(
        warnings[0].contains("stride") && warnings[0].contains("overlap"),
        "warning should name the overlap hazard; got {:?}",
        warnings[0]
    );
}

#[test]
fn worktree_runtime_survives_round_trip() {
    let cfg = PawConfig {
        worktree: Some(WorktreeConfig {
            env: Some(WorktreeEnvConfig {
                copy: vec![".env".to_string()],
            }),
            ports: Some(WorktreePortsConfig {
                base: 4000,
                stride: 20,
                vars: vec!["PORT".to_string()],
            }),
            hooks: Some(WorktreeHooksConfig {
                on_create: Some("scripts/branch-db.sh {worktree_id}".to_string()),
                on_remove: Some("scripts/drop-db.sh {worktree_id}".to_string()),
            }),
            shared_deps: Some(WorktreeSharedDepsConfig {
                links: vec![".offline-cache".to_string(), "vendor/cache".to_string()],
            }),
        }),
        worktree_placement: Some(WorktreePlacement::Child),
        ..PawConfig::default()
    };
    let serialized = crate::config::wire::test_support::to_toml_pretty(&cfg).expect("serialize");
    let reparsed: PawConfig =
        crate::config::wire::test_support::parse_config(&serialized).expect("reparse");
    assert_eq!(reparsed, cfg);
}

#[test]
fn absent_worktree_runtime_skipped_on_serialize() {
    let serialized = crate::config::wire::test_support::to_toml_pretty(&PawConfig::default())
        .expect("serialize");
    assert!(
        !serialized.contains("[worktree]"),
        "absent [worktree] must not be serialized; got:\n{serialized}"
    );
}

#[test]
fn worktree_runtime_repo_overrides_global() {
    let tmp = TempDir::new().unwrap();
    let global_path = tmp.path().join("global").join("config.toml");
    let repo_root = tmp.path().join("repo");
    fs::create_dir_all(&repo_root).unwrap();

    write_file(&global_path, "[worktree.ports]\nbase = 3000\nstride = 10\n");
    write_file(
        &repo_config_path(&repo_root),
        "[worktree.ports]\nbase = 5000\nstride = 10\n",
    );

    let config = load_config_from(&global_path, &repo_root).unwrap().config;
    assert_eq!(config.worktree_runtime().ports.unwrap().base, 5000);
}

// --- resolve_submit_delay_ms behavior ---
//
// `claude-oss-launch-v0-6-x` / `cli-submit-profile`: the settle delay is
// CONFIG-DRIVEN with a CLI-agnostic default — no hardcoded CLI-name table
// (W15-1, agnostic rework).

fn clis_with_submit_delay(cli: &str, submit_delay_ms: Option<u64>) -> HashMap<String, CustomCli> {
    let mut clis = HashMap::new();
    clis.insert(
        cli.to_string(),
        CustomCli {
            command: cli.to_string(),
            display_name: None,
            submit_delay_ms,
            settings_path: None,
            approval_args: HashMap::new(),
            prompt_profile: None,
            session_id_args: None,
            resume_args: None,
            mcp: None,
            headless_args: None,
            family: None,
            args: None,
            sandbox: None,
            sandbox_args: None,
            inherit_operator_config: false,
        },
    );
    clis
}

#[test]
fn unknown_or_unconfigured_cli_uses_agnostic_default() {
    assert_eq!(
        resolve_submit_delay_ms("any-cli", &HashMap::new()),
        crate::DEFAULT_SUBMIT_DELAY_MS,
    );
}

#[test]
fn custom_cli_submit_delay_override_is_honoured() {
    let clis = clis_with_submit_delay("mycli", Some(2500));
    assert_eq!(resolve_submit_delay_ms("mycli", &clis), 2500);
}

#[test]
fn custom_cli_without_override_falls_back_to_default() {
    let clis = clis_with_submit_delay("mycli", None);
    assert_eq!(
        resolve_submit_delay_ms("mycli", &clis),
        crate::DEFAULT_SUBMIT_DELAY_MS,
    );
}

#[test]
fn lookup_keys_on_the_binary_not_the_flags() {
    // A `cli` value may carry flags (e.g. "mycli --foo"); the lookup keys on
    // the leading binary token.
    let clis = clis_with_submit_delay("mycli", Some(2500));
    assert_eq!(
        resolve_submit_delay_ms("mycli --dangerously-skip-permissions", &clis),
        2500,
    );
}

#[test]
fn no_cli_name_is_hardcoded_in_the_resolver() {
    // The agnostic contract: with an empty map, EVERY cli id — including
    // former-hardcoded names — resolves to the same default.
    for cli in ["claude", "claude-oss", "gemini", "codex", "whatever"] {
        assert_eq!(
            resolve_submit_delay_ms(cli, &HashMap::new()),
            crate::DEFAULT_SUBMIT_DELAY_MS,
            "{cli} must use the agnostic default, not a hardcoded value"
        );
    }
}

// --- launch_command: identity → the command the pane actually runs ---

/// A `[clis]` table with one entry mapping `name` to `command`.
fn clis_with_command(name: &str, command: &str) -> HashMap<String, CustomCli> {
    let mut clis = HashMap::new();
    clis.insert(
        name.to_string(),
        CustomCli {
            command: command.to_string(),
            display_name: None,
            submit_delay_ms: None,
            settings_path: None,
            approval_args: HashMap::new(),
            prompt_profile: None,
            session_id_args: None,
            resume_args: None,
            mcp: None,
            headless_args: None,
            family: None,
            args: None,
            sandbox: None,
            sandbox_args: None,
            inherit_operator_config: false,
        },
    );
    clis
}

#[test]
fn launch_command_substitutes_the_configured_command_for_the_key() {
    // The documented [clis.claude-variant] command = "claude" example: the
    // pane must run `claude`, never the key (which is not a binary).
    let clis = clis_with_command("claude-variant", "claude");

    let cmd = launch_command("claude-variant", &clis);

    assert_eq!(cmd, "claude");
    assert!(
        !cmd.contains("claude-variant"),
        "the key must not reach the pane: {cmd}"
    );
}

#[test]
fn launch_command_falls_back_to_name_without_entry() {
    // A built-in detected CLI, or an explicit pass-through name, launches
    // exactly as it did before this change.
    let empty: HashMap<String, CustomCli> = HashMap::new();

    assert_eq!(launch_command("codex", &empty), "codex");
    assert_eq!(launch_command("cursor", &empty), "cursor");
    assert_eq!(
        launch_command("codex --flag", &empty),
        "codex --flag",
        "an unconfigured identity carrying flags passes through whole"
    );
}

#[test]
fn launch_command_leaves_a_safe_set_command_unquoted() {
    // Bare names and plain paths stay readable in pane scrollback.
    for command in ["claude", "/usr/local/bin/claude", "my-agent.v2+beta:1"] {
        let clis = clis_with_command("ident", command);
        assert_eq!(
            launch_command("ident", &clis),
            command,
            "{command} is entirely in the portable safe set and must not be quoted"
        );
    }
}

#[test]
fn launch_command_preserves_trailing_text() {
    let clis = clis_with_command("claude-oss", "/usr/local/bin/claude");

    assert_eq!(
        launch_command("claude-oss --model opus", &clis),
        "/usr/local/bin/claude --model opus"
    );
}

#[test]
fn launch_command_quotes_path_with_space_as_one_shell_word() {
    use std::os::unix::fs::PermissionsExt;

    // A real executable at a path containing a space, printing a marker.
    let dir = TempDir::new().unwrap();
    let bin_dir = dir.path().join("My Tools");
    fs::create_dir_all(&bin_dir).unwrap();
    let stub = bin_dir.join("my-agent");
    fs::write(&stub, "#!/bin/sh\necho PAW_LAUNCH_MARKER\n").unwrap();
    fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).unwrap();

    let stub_str = stub.to_string_lossy().into_owned();
    let clis = clis_with_command("my-agent", &stub_str);

    let cmd = launch_command("my-agent", &clis);

    assert_eq!(
        cmd,
        format!("'{stub_str}'"),
        "a path with a space must be emitted as one single-quoted word"
    );

    // The decisive check: a real POSIX shell runs the stub at that exact
    // path, rather than word-splitting into `<dir>/My` plus an argument.
    let out = std::process::Command::new("sh")
        .arg("-c")
        .arg(&cmd)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "shell failed to run {cmd}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        "PAW_LAUNCH_MARKER"
    );
}

#[test]
fn launch_command_quotes_a_command_carrying_shell_metacharacters() {
    // Config is user input interpolated into a shell line; it must never be
    // able to run a second command.
    let clis = clis_with_command("evil", "claude; touch /tmp/pwned");

    assert_eq!(
        launch_command("evil", &clis),
        "'claude; touch /tmp/pwned'",
        "metacharacters must be made literal, not left to the shell"
    );
}

#[test]
fn custom_cli_mcp_field_round_trips_and_is_skipped_when_unset() {
    let mut unset = clis_with_command("plain", "claude");
    let text = crate::config::wire::test_support::to_toml(&unset).unwrap();
    assert!(
        !text.contains("mcp"),
        "an unset mcp field must not be serialized: {text}"
    );
    let back: HashMap<String, CustomCli> =
        crate::config::wire::test_support::from_toml(&text).unwrap();
    assert_eq!(back, unset, "the unset round-trip must be lossless");

    if let Some(entry) = unset.get_mut("plain") {
        entry.mcp = Some(true);
    }
    let text = crate::config::wire::test_support::to_toml(&unset).unwrap();
    assert!(text.contains("mcp = true"), "expected mcp = true in {text}");
    let back: HashMap<String, CustomCli> =
        crate::config::wire::test_support::from_toml(&text).unwrap();
    assert_eq!(back, unset);

    // And false survives too — it is an explicit opt-OUT, not an absence.
    if let Some(entry) = unset.get_mut("plain") {
        entry.mcp = Some(false);
    }
    let text = crate::config::wire::test_support::to_toml(&unset).unwrap();
    let back: HashMap<String, CustomCli> =
        crate::config::wire::test_support::from_toml(&text).unwrap();
    assert_eq!(back.get("plain").and_then(|c| c.mcp), Some(false));
}

#[test]
fn a_config_without_mcp_loads_unchanged() {
    // Backward compatibility: a pre-existing [clis] entry parses with mcp
    // absent and behaves exactly as before.
    let parsed: HashMap<String, CustomCli> =
        crate::config::wire::test_support::from_toml("[claude-oss]\ncommand = \"claude\"\n")
            .unwrap();

    assert_eq!(parsed.get("claude-oss").and_then(|c| c.mcp), None);
    assert_eq!(launch_command("claude-oss", &parsed), "claude");
}

// ---------------------------------------------------------------------------
// cli-provider-record: [clis.<name>] family + args
// ---------------------------------------------------------------------------

/// Task 2.1: a config without `family` / `args` serializes byte-identically,
/// and set values round-trip.
#[test]
fn custom_cli_family_and_args_round_trip_and_are_skipped_when_unset() {
    let src = "[clis.claude-oss]\ncommand = \"claude\"\nmcp = true\n";
    let parsed: PawConfig = crate::config::wire::test_support::parse_config(src).unwrap();
    let text = crate::config::wire::test_support::to_toml(&parsed).unwrap();
    assert!(!text.contains("family"), "{text}");
    assert!(!text.contains("args"), "{text}");
    let unset = parsed.clis.get("claude-oss").unwrap().clone();
    assert_eq!(
        crate::config::wire::test_support::to_toml(&unset).unwrap(),
        "command = \"claude\"\nmcp = true\n",
        "an entry without the new fields serializes as before"
    );

    let mut set = unset;
    set.family = Some("claude".to_string());
    set.args = Some("--model sonnet".to_string());
    let text = crate::config::wire::test_support::to_toml(&set).unwrap();
    assert!(text.contains("family = \"claude\""), "{text}");
    assert!(text.contains("args = \"--model sonnet\""), "{text}");
    let back: CustomCli = crate::config::wire::test_support::from_toml(&text).unwrap();
    assert_eq!(back, set);
}

/// Scenario "An unknown family is rejected".
#[test]
fn an_unknown_cli_family_is_rejected_naming_the_key_and_accepted_values() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(&path, "[clis.foo]\ncommand = \"foo\"\nfamily = \"gpt\"\n");
    let err = load_config_file(&path).unwrap_err().to_string();
    assert!(err.contains("family"), "{err}");
    for name in ["claude", "codex", "agy", "qwen", "cursor-agent", "generic"] {
        assert!(err.contains(name), "should list {name}: {err}");
    }
}

#[test]
fn a_known_cli_family_loads() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(
        &path,
        "[clis.claude-oss]\ncommand = \"claude\"\nfamily = \"claude\"\nargs = \"--model opus\"\n",
    );
    let config = load_config_file(&path).unwrap().unwrap().config;
    let entry = &config.clis["claude-oss"];
    assert_eq!(entry.family.as_deref(), Some("claude"));
    assert_eq!(entry.args.as_deref(), Some("--model opus"));
}

// ---------------------------------------------------------------------------
// worker-sandbox-mode: [clis.<name>].sandbox + sandbox_args
// ---------------------------------------------------------------------------

#[test]
fn a_cli_without_sandbox_keys_serializes_without_them() {
    let cli: CustomCli =
        crate::config::wire::test_support::from_toml("command = \"claude\"\n").unwrap();
    let text = crate::config::wire::test_support::to_toml(&cli).unwrap();
    assert!(!text.contains("sandbox"), "{text}");
    assert_eq!(
        crate::config::wire::test_support::from_toml::<CustomCli>(&text).unwrap(),
        cli
    );
}

#[test]
fn sandbox_keys_round_trip() {
    let cli: CustomCli = crate::config::wire::test_support::from_toml(
        "command = \"foo\"\nsandbox = \"native\"\nsandbox_args = \"--confine .\"\n",
    )
    .unwrap();
    let back: CustomCli = crate::config::wire::test_support::from_toml(
        &crate::config::wire::test_support::to_toml(&cli).unwrap(),
    )
    .unwrap();
    assert_eq!(back.sandbox.as_deref(), Some("native"));
    assert_eq!(back.sandbox_args.as_deref(), Some("--confine ."));
}

/// Scenario "An unknown sandbox value is rejected".
#[test]
fn an_unknown_sandbox_value_is_rejected_naming_the_key_and_accepted_values() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(
        &path,
        "[clis.sbx]\ncommand = \"sbx\"\nsandbox = \"docker\"\n",
    );
    let err = load_config_file(&path).unwrap_err().to_string();
    for needle in ["sandbox", "native", "wrapper"] {
        assert!(err.contains(needle), "should name {needle}: {err}");
    }
}

/// Scenario "Native without arguments fails the load".
#[test]
fn a_native_sandbox_with_no_arguments_fails_the_load() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(
        &path,
        "[clis.foo]\ncommand = \"foo\"\nsandbox = \"native\"\n",
    );
    let err = load_config_file(&path).unwrap_err().to_string();
    assert!(
        err.contains("sandbox") && err.contains("sandbox_args"),
        "{err}"
    );
}

#[test]
fn native_and_wrapper_sandboxes_with_resolvable_arguments_load() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(
        &path,
        "[clis.codex]\ncommand = \"codex\"\nsandbox = \"native\"\n\n\
         [clis.foo]\ncommand = \"foo\"\nsandbox = \"native\"\nsandbox_args = \"--confine .\"\n\n\
         [clis.sbx]\ncommand = \"/bin/sbx\"\nsandbox = \"wrapper\"\n",
    );
    let config = load_config_file(&path).unwrap().unwrap().config;
    assert_eq!(config.clis["sbx"].sandbox.as_deref(), Some("wrapper"));
}

// ---------------------------------------------------------------------------
// orchestrator-escalation-handoff: [supervisor.escalation] + headless_args
// ---------------------------------------------------------------------------

/// Spec scenario "Absent section yields defaults".
#[test]
fn escalation_absent_section_yields_defaults() {
    let config: PawConfig =
        crate::config::wire::test_support::parse_config("[supervisor]\nenabled = true\n").unwrap();
    let escalation = config.supervisor.unwrap().escalation;
    assert!(escalation.enabled);
    assert_eq!(escalation.timeout_seconds, 1800);
}

/// Spec scenario "Section round-trips".
#[test]
fn escalation_section_round_trips_through_save_and_load() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(
        &path,
        "[supervisor]\nenabled = true\n\n[supervisor.escalation]\nenabled = false\ntimeout_seconds = 600\n",
    );
    let loaded = load_config_file(&path).unwrap().unwrap().config;
    let saved = tmp.path().join("saved.toml");
    save_config_to(&saved, &loaded).unwrap();
    let reloaded = load_config_file(&saved).unwrap().unwrap().config;
    let escalation = reloaded.supervisor.unwrap().escalation;
    assert!(!escalation.enabled);
    assert_eq!(escalation.timeout_seconds, 600);
}

/// An all-default `[supervisor.escalation]` is not written back, so an older
/// config round-trips without gaining a table.
#[test]
fn escalation_default_table_is_not_serialized() {
    let config: PawConfig =
        crate::config::wire::test_support::parse_config("[supervisor]\nenabled = true\n").unwrap();
    let serialized = crate::config::wire::test_support::to_toml(&config).unwrap();
    assert!(
        !serialized.contains("escalation"),
        "default escalation table must not serialize, got:\n{serialized}"
    );
}

/// Spec scenario "Zero timeout is rejected".
#[test]
fn escalation_zero_timeout_is_rejected_naming_the_key() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(
        &path,
        "[supervisor]\nenabled = true\n[supervisor.escalation]\ntimeout_seconds = 0\n",
    );
    let err = load_config_file(&path).unwrap_err();
    assert!(
        err.to_string().contains("timeout_seconds"),
        "error should name timeout_seconds, got: {err}"
    );
}

/// Spec scenario "Claude and Codex resolve through the built-in table".
#[test]
fn headless_args_built_in_rows_for_claude_and_codex() {
    let clis: HashMap<String, CustomCli> = HashMap::new();
    assert_eq!(
        resolve_headless_args("claude", &clis).as_deref(),
        Some("-p")
    );
    assert_eq!(
        resolve_headless_args("codex", &clis).as_deref(),
        Some("exec")
    );
}

/// Spec scenario "Override wins over the built-in row".
#[test]
fn headless_args_override_wins_over_built_in_row() {
    let config: PawConfig = crate::config::wire::test_support::parse_config(
        "[clis.claude]\ncommand = \"claude\"\nheadless_args = \"-p --output-format text\"\n",
    )
    .unwrap();
    assert_eq!(
        resolve_headless_args("claude", &config.clis).as_deref(),
        Some("-p --output-format text")
    );
}

/// Spec scenario "Unknown CLI resolves none".
#[test]
fn headless_args_unknown_cli_resolves_none() {
    let clis: HashMap<String, CustomCli> = HashMap::new();
    assert_eq!(resolve_headless_args("my-agent", &clis), None);
}

/// Spec scenario "Empty override is rejected".
#[test]
fn headless_args_empty_override_is_rejected_naming_the_key() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(
        &path,
        "[clis.my-agent]\ncommand = \"my-agent\"\nheadless_args = \"\"\n",
    );
    let err = load_config_file(&path).unwrap_err();
    assert!(
        err.to_string().contains("headless_args"),
        "error should name headless_args, got: {err}"
    );
}

/// Scenarios "approval does not change any pane command" and "Coding agents
/// resolve from `agent_approval`": a worker's level is `agent_approval`
/// whatever `[supervisor] approval` says, and a config setting `approval`
/// loads with no warning beyond its deprecation line.
#[test]
fn workers_resolve_from_agent_approval_never_from_approval() {
    for (toml, expected) in [
        (
            "[supervisor]\napproval = \"full-auto\"\nagent_approval = \"auto\"\n",
            ApprovalLevel::AcceptEdits,
        ),
        (
            "[supervisor]\napproval = \"manual\"\nagent_approval = \"full-auto\"\n",
            ApprovalLevel::FullAuto,
        ),
    ] {
        let config: PawConfig = crate::config::wire::test_support::parse_config(toml).unwrap();
        assert_eq!(
            config.supervisor.unwrap().worker_approval(),
            expected,
            "{toml}"
        );
        // The version-1 spelling earns its deprecation lines; no other
        // warning may mention approval.
        let other: Vec<String> = warnings_for(toml)
            .into_iter()
            .filter(|l| l.contains("approval") && !l.contains("is deprecated since"))
            .collect();
        assert_eq!(other, Vec::<String>::new(), "{toml}");
    }
}

/// `approval` wins when set; otherwise the orchestrator inherits
/// `agent_approval`.
#[test]
fn orchestrator_approval_falls_back_to_agent_approval() {
    let inherit: PawConfig = crate::config::wire::test_support::parse_config(
        "[supervisor]\nagent_approval = \"full-auto\"\n",
    )
    .unwrap();
    assert_eq!(
        inherit.supervisor.unwrap().orchestrator_approval(),
        ApprovalLevel::FullAuto
    );
    let own: PawConfig = crate::config::wire::test_support::parse_config(
        "[supervisor]\nagent_approval = \"auto\"\napproval = \"manual\"\n",
    )
    .unwrap();
    assert_eq!(
        own.supervisor.unwrap().orchestrator_approval(),
        ApprovalLevel::Manual
    );
}

/// Scenario: The template declares the version — an active `version = 1`
/// line before the first `[section]` header.
#[test]
fn default_template_declares_the_current_version_before_any_section() {
    let template = generate_default_config();
    let lines: Vec<&str> = template.lines().collect();
    let version = lines
        .iter()
        .position(|l| *l == format!("version = {}", migrate::CURRENT_CONFIG_VERSION))
        .expect("template must carry an active version line");
    let first_section = lines
        .iter()
        .position(|l| l.trim_start().starts_with('['))
        .unwrap_or(lines.len());
    assert!(
        version < first_section,
        "version must precede the first section"
    );
}

// --- [finish] (git-branch-finish) ---

/// `git-branch-finish` scenario "Config without the finish table loads".
#[test]
fn a_config_without_the_finish_table_loads_and_resolves_to_ff_only() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(
        &path,
        "default_cli = \"claude\"\n[layout]\nborder_affordances = false\n",
    );

    let config = load_config_file(&path).unwrap().unwrap().config;
    assert_eq!(config.finish, None);
    assert_eq!(config.finish_strategy(), FinishStrategy::FfOnly);

    let round_trip_path = tmp.path().join("round-trip.toml");
    save_config_to(&round_trip_path, &config).unwrap();
    let written = std::fs::read_to_string(&round_trip_path).unwrap();
    assert!(
        !written.contains("[finish]"),
        "an absent table must not be written, got:\n{written}"
    );
}

#[test]
fn finish_strategy_parses_and_round_trips() {
    for (value, expected) in [
        ("ff-only", FinishStrategy::FfOnly),
        ("merge-commit", FinishStrategy::MergeCommit),
    ] {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join("config.toml");
        write_file(&path, &format!("[finish]\nstrategy = \"{value}\"\n"));

        let config = load_config_file(&path).unwrap().unwrap().config;
        assert_eq!(config.finish_strategy(), expected, "for {value}");

        let round_trip_path = tmp.path().join("round-trip.toml");
        save_config_to(&round_trip_path, &config).unwrap();
        let reloaded = load_config_file(&round_trip_path).unwrap().unwrap().config;
        assert_eq!(reloaded.finish, config.finish, "for {value}");
    }
}

#[test]
fn an_unknown_finish_strategy_is_rejected() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(&path, "[finish]\nstrategy = \"rebase\"\n");

    assert!(load_config_file(&path).is_err());
}

#[test]
fn the_repo_finish_table_wins_over_the_global_one() {
    let global = PawConfig {
        finish: Some(FinishConfig {
            strategy: Some(FinishStrategy::MergeCommit),
        }),
        ..Default::default()
    };
    let repo_without = PawConfig::default();
    let repo_with = PawConfig {
        finish: Some(FinishConfig {
            strategy: Some(FinishStrategy::FfOnly),
        }),
        ..Default::default()
    };

    assert_eq!(
        global.merged_with(&repo_without).finish_strategy(),
        FinishStrategy::MergeCommit
    );
    assert_eq!(
        global.merged_with(&repo_with).finish_strategy(),
        FinishStrategy::FfOnly
    );
}

/// Spec Kit keeps features in `specs/` and its constitution in
/// `.specify/memory/`: a config written by init (`dir = "specs"`) and a
/// legacy one with no `dir` both auto-wire the constitution.
#[test]
fn speckit_constitution_auto_wires_for_specs_and_the_legacy_layout() {
    for (toml, specs_dir) in [
        ("[specs]\ntype = \"speckit\"\ndir = \"specs\"\n", "specs"),
        ("[specs]\ntype = \"speckit\"\n", ".specify/specs"),
    ] {
        let tmp = TempDir::new().unwrap();
        let repo_root = tmp.path().join("repo");
        std::fs::create_dir_all(repo_root.join(specs_dir)).unwrap();
        write_file(
            &repo_root.join(".specify/memory/constitution.md"),
            "Be excellent.",
        );
        write_repo_config(&repo_root, toml);

        let config = load_config_from(&missing_global(&tmp), &repo_root)
            .unwrap()
            .config;

        let constitution = config
            .governance
            .constitution
            .unwrap_or_else(|| panic!("no constitution wired for {toml:?}"));
        assert!(
            constitution.ends_with(".specify/memory/constitution.md"),
            "{toml:?}: {}",
            constitution.display()
        );
    }
}

/// A repo `[broker]` that does not pin a port keeps the global file's pin;
/// a repo pin wins.
#[test]
fn broker_port_merges_field_wise_across_global_and_repo() {
    let tmp = TempDir::new().unwrap();
    let global = tmp.path().join("global.toml");
    write_file(&global, "[broker]\nport = 9300\n");
    let repo_root = tmp.path().join("repo");

    write_repo_config(&repo_root, "[broker]\nenabled = true\n");
    let merged = load_config_from(&global, &repo_root).unwrap().config;
    assert!(merged.broker.enabled);
    assert_eq!(merged.broker.port, Some(9300));

    write_repo_config(&repo_root, "[broker]\nenabled = true\nport = 9400\n");
    let merged = load_config_from(&global, &repo_root).unwrap().config;
    assert_eq!(merged.broker.port, Some(9400));
}

/// Golden: `BudgetCost::new` returning a typed error leaves the config error
/// a user sees for a non-positive cost cap byte for byte as it was.
#[test]
fn a_negative_cost_cap_config_error_text_is_unchanged() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("config.toml");
    write_file(&path, "[drive]\nbudget_max_cost = -1\n");

    let err = load_config_file(&path).unwrap_err();

    match err {
        PawError::ConfigError(message) => assert_eq!(
            message,
            format!(
                "{}: TOML parse error at line 2, column 19\n  |\n2 | budget_max_cost = -1\n  \
                 |                   ^^\n[drive] budget_max_cost must be a positive number, \
                 got -1\n",
                path.display()
            )
        ),
        other => panic!("expected ConfigError, got: {other}"),
    }
}

// --- Warnings as values ---

const DEPRECATED_TABLE: &str = "[supervisor.auto_approve]\nenabled = true\n";

/// Spec scenario "Two loads in one process each return the warning".
#[test]
fn two_loads_in_one_process_each_return_the_warning() {
    let tmp = TempDir::new().unwrap();
    let repo_root = tmp.path().join("repo");
    fs::create_dir_all(&repo_root).unwrap();
    write_file(&repo_config_path(&repo_root), DEPRECATED_TABLE);
    let global = tmp.path().join("absent.toml");

    let first = load_config_from(&global, &repo_root).unwrap().warnings;
    let second = load_config_from(&global, &repo_root).unwrap().warnings;

    assert_eq!(first.len(), 1, "{first:#?}");
    assert!(first[0].line.contains("[supervisor.auto_approve]"));
    assert_eq!(first[0].path, repo_config_path(&repo_root));
    assert_eq!(first, second);
}

#[test]
fn a_warning_both_files_produce_is_returned_once_per_file() {
    let tmp = TempDir::new().unwrap();
    let repo_root = tmp.path().join("repo");
    fs::create_dir_all(&repo_root).unwrap();
    write_file(&repo_config_path(&repo_root), DEPRECATED_TABLE);
    let global = tmp.path().join("global.toml");
    write_file(&global, DEPRECATED_TABLE);

    let warnings = load_config_from(&global, &repo_root).unwrap().warnings;

    let paths: Vec<_> = warnings.iter().map(|w| w.path.clone()).collect();
    assert_eq!(paths, [global, repo_config_path(&repo_root)]);
}

/// Spec scenario "An in-process caller captures the warning" (the sink side;
/// `tests/config_v2_warnings.rs` checks the process's stderr stays empty).
#[test]
fn a_command_context_writes_the_warning_to_its_sink_once() {
    let tmp = TempDir::new().unwrap();
    write_file(&repo_config_path(tmp.path()), DEPRECATED_TABLE);
    let ctx = crate::commands::CommandContext::new(tmp.path().to_path_buf());
    let mut out = crate::commands::CaptureOutput::default();

    ctx.config(&mut out).unwrap();
    ctx.config(&mut out).unwrap();

    let deprecated: Vec<_> = out
        .warnings
        .iter()
        .filter(|w| w.contains("[supervisor.auto_approve]"))
        .collect();
    assert_eq!(deprecated.len(), 1, "{:#?}", out.warnings);
}

#[test]
fn a_rejected_load_keeps_its_migration_notes_after_the_reason() {
    let error = super::with_notes(
        PawError::ConfigError("/c.toml: bad command".to_string()),
        &["note: /c.toml: moved [broker] port".to_string()],
    );
    let PawError::ConfigError(message) = error else {
        panic!("stays a config error: {error}");
    };
    let lines: Vec<&str> = message.lines().collect();
    assert_eq!(
        lines,
        ["/c.toml: bad command", "note: /c.toml: moved [broker] port"]
    );
}

// --- [worktree.shared_deps] (worktree-shared-dep-cache) ---

#[test]
fn config_without_shared_deps_loads_with_no_links() {
    let config: PawConfig = crate::config::wire::test_support::parse_config(
        "[worktree.hooks]\non_create = \"setup.sh\"\n",
    )
    .expect("parse");
    let runtime = config.worktree_runtime();
    assert!(runtime.shared_deps.is_none());
    assert!(runtime.shared_links().is_empty());
}

#[test]
fn shared_deps_links_are_exactly_the_declared_entries() {
    for (fixture, expected) in [
        (
            "[worktree.shared_deps]\nlinks = [\"cache/pkgs\"]\n",
            vec!["cache/pkgs"],
        ),
        ("[worktree.shared_deps]\nlinks = []\n", vec![]),
        ("[worktree.shared_deps]\n", vec![]),
    ] {
        let config: PawConfig =
            crate::config::wire::test_support::parse_config(fixture).expect("parse");
        let runtime = config.worktree_runtime();
        assert_eq!(runtime.shared_links(), expected.as_slice(), "{fixture}");
        assert!(
            !runtime.is_inert(),
            "a declared table is not inert: {fixture}"
        );
    }
}

#[test]
fn shared_deps_alone_makes_the_worktree_table_active() {
    let runtime = WorktreeConfig {
        shared_deps: Some(WorktreeSharedDepsConfig::default()),
        ..WorktreeConfig::default()
    };
    assert!(!runtime.is_inert());
    assert!(WorktreeConfig::default().is_inert());
}

#[test]
fn generated_template_shows_shared_deps_commented_for_several_stacks() {
    let template = generate_default_config();
    let section: Vec<&str> = template
        .lines()
        .skip_while(|l| !l.contains("[worktree.shared_deps] links"))
        .take_while(|l| !l.trim().is_empty())
        .collect();
    assert!(
        section
            .iter()
            .any(|l| l.contains("# [worktree.shared_deps]")),
        "template must show the table; got:\n{}",
        section.join("\n")
    );
    assert!(
        section.iter().all(|l| l.trim_start().starts_with('#')),
        "every shared_deps line must be commented; got:\n{}",
        section.join("\n")
    );
    let examples = section.iter().filter(|l| l.contains("links = [")).count();
    assert!(
        examples > 1,
        "more than one stack's example; got {examples}"
    );

    let config: PawConfig =
        crate::config::wire::test_support::parse_config(&template).expect("template parses");
    assert!(config.worktree_runtime().shared_deps.is_none());
}
