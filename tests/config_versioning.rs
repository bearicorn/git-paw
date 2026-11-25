//! Config schema versioning: the `version` key, refusal of unsupported
//! versions, load-is-read-only, the wire/model round-trip, and versioned
//! writes by `git paw add-cli`.

use std::fs;
use std::path::{Path, PathBuf};

use assert_cmd::Command;
use tempfile::TempDir;

use git_paw::config::{PawConfig, load_config_from, load_repo_config, repo_config_path};

fn fixture(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/config")
        .join(format!("{name}.toml"));
    fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

/// A repository root whose `.git-paw/config.toml` holds `content`.
fn repo_with(content: &str) -> TempDir {
    let repo = TempDir::new().expect("temp dir");
    let path = repo_config_path(repo.path());
    fs::create_dir_all(path.parent().unwrap()).expect("config dir");
    fs::write(&path, content).expect("write config");
    repo
}

const ERAS: [&str; 6] = [
    "v0.2.0",
    "v0.4-broker",
    "v0.5-supervisor",
    "v0.7-mcp",
    "v0.15-worktree",
    "current-template",
];

/// Scenario: An explicit version 1 is equivalent to no version.
#[test]
fn version_1_loads_the_same_as_no_version() {
    for name in ERAS {
        let source = fixture(name);
        let unversioned = repo_with(&source);
        let versioned = repo_with(&format!("version = 1\n{source}"));
        assert_eq!(
            load_repo_config(versioned.path())
                .expect("versioned loads")
                .config,
            load_repo_config(unversioned.path())
                .expect("unversioned loads")
                .config,
            "{name}"
        );
    }
}

/// Scenario: The version applies to the global config too.
#[test]
fn a_versioned_global_config_merges_like_an_unversioned_one() {
    let global_src = fixture("v0.15-worktree");
    let repo = repo_with(&fixture("v0.5-supervisor"));
    let dir = TempDir::new().expect("temp dir");
    let plain = dir.path().join("plain.toml");
    let versioned = dir.path().join("versioned.toml");
    fs::write(&plain, &global_src).expect("write global");
    fs::write(&versioned, format!("version = 1\n{global_src}")).expect("write global");

    assert_eq!(
        load_config_from(&versioned, repo.path())
            .expect("versioned global loads")
            .config,
        load_config_from(&plain, repo.path())
            .expect("unversioned global loads")
            .config,
    );
}

/// Scenario: Loading never rewrites the file.
#[test]
fn loading_leaves_the_file_bytes_and_mtime_unchanged() {
    let source = fixture("v0.15-worktree");
    let repo = repo_with(&source);
    let path = repo_config_path(repo.path());
    let mtime = fs::metadata(&path)
        .and_then(|m| m.modified())
        .expect("mtime");

    let _ = load_repo_config(repo.path())
        .expect("loads")
        .discard_warnings();
    let _ = load_config_from(&repo.path().join("no-global.toml"), repo.path())
        .expect("loads merged")
        .discard_warnings();

    assert_eq!(fs::read_to_string(&path).expect("read"), source);
    assert_eq!(
        fs::metadata(&path)
            .and_then(|m| m.modified())
            .expect("mtime"),
        mtime
    );
}

/// Scenarios: A newer config is refused with an upgrade hint; An invalid
/// version value is refused.
#[test]
fn unsupported_versions_are_refused_naming_the_file_and_value() {
    for (line, needles) in [
        (
            "version = 3",
            &["version 3", "supports (2)", "upgrade git-paw"][..],
        ),
        ("version = \"one\"", &["\"one\"", "invalid"][..]),
        ("version = 0", &["version 0", "invalid"][..]),
        ("version = -1", &["version -1", "invalid"][..]),
    ] {
        let repo = repo_with(&format!("{line}\ndefault_cli = \"claude\"\n"));
        let err = load_repo_config(repo.path()).expect_err(line).to_string();
        let path = repo_config_path(repo.path()).display().to_string();
        assert!(
            err.contains(&path),
            "{line}: error must name the file: {err}"
        );
        for needle in needles {
            assert!(
                err.contains(needle),
                "{line}: error must contain {needle:?}: {err}"
            );
        }
    }
}

/// Scenario: Unknown keys in a supported version are still tolerated.
#[test]
fn an_unknown_key_in_version_1_is_ignored() {
    let repo = repo_with("version = 1\ndefault_cli = \"claude\"\nfrobnicate = true\n");
    let config = load_repo_config(repo.path()).expect("loads").config;
    assert_eq!(config.default_cli.as_deref(), Some("claude"));
}

/// Every config section populated, so the round-trip touches every mapper.
const FULLY_POPULATED: &str = r#"
default_cli = "claude"
default_spec_cli = "claude"
default_profile = "routine"
branch_prefix = "spec/"
mouse = false
worktree_placement = "child"
docs_base_url = "https://docs.example.invalid"

[clis.my-agent]
command = "/usr/local/bin/my-agent"
display_name = "My Agent"
submit_delay_ms = 100
settings_path = ".my-agent/settings.json"
session_id_args = "--session-id {{SESSION_ID}}"
resume_args = "--resume {{SESSION_ID}}"
mcp = false
headless_args = "-p"
family = "claude"
args = "--model x"
sandbox = "wrapper"
sandbox_args = "--strict"
inherit_operator_config = true

[clis.my-agent.approval_args]
auto = "--auto"

[clis.my-agent.prompt_profile]
readiness_markers = ["ready>"]
file_prompt_pattern = "^Edit (.+)\\?$"

[presets.backend]
branches = ["feat/api"]
cli = "my-agent"

[profiles.routine]
kind = "worker"
description = "Routine work"
cli = "my-agent"
approval = "auto"
skill = "coder"

[profiles.explorer]
kind = "delegate"
description = "Read-only sweep"
cli = "my-agent"
skill = "explorer"
timeout_seconds = 120

[specs]
dir = "openspec"
type = "openspec"

[logging]
enabled = true

[dashboard]
show_message_log = true

[dashboard.broker_log]
max_messages = 100
default_visible = false
height_lines = 8

[broker]
enabled = true
port = 9300
bind = "127.0.0.2"
wave_stall_minutes = 10

[broker.watcher]
republish_working_ttl_seconds = 20

[supervisor]
enabled = true
cli = "claude"
test_command = "just test"
lint_command = "just lint"
build_command = "cargo build"
doc_build_command = "mdbook build docs/"
doc_tool_command = "cargo doc"
spec_validate_command = "openspec validate {{CHANGE_ID}}"
fmt_check_command = "cargo fmt --check"
security_audit_command = "cargo audit"
agent_approval = "manual"
approval = "full-auto"
learnings = true
verify_on_commit_nudge = false
strict_branch_guard = false
auto_revert = true
manual_approvals_log = false
no_progress_window_seconds = 100
context_bloat_threshold_k = 50
blocked_on_supervisor_window_seconds = 60
branch_refresh = true
budget_max_tokens = 5000
budget_max_cost = 2.5
budget_on_exhausted = "abandon"

[supervisor.auto_approve]
enabled = false
safe_commands = ["ls"]
stall_threshold_seconds = 9
approval_level = "off"
approve_worktree_writes = false

[supervisor.conflict]
window_seconds = 30
warn_on_intent_overlap = false
escalate_on_violation = false

[supervisor.learnings_config]
flush_interval_seconds = 15
broker_publish = "force_off"

[supervisor.common_dev_allowlist]
enabled = false
stacks = ["rust"]
extra = ["make"]

[supervisor.tell]
mode = "send-keys"
inventory_max_age_seconds = 5

[supervisor.correction]
auto_loopback = true
max_cycles = 2
on_exhausted = "abandon"
escalate_after_cycles = 1
gate_tags = ["testing"]

[supervisor.escalation]
enabled = false
timeout_seconds = 30

[governance]
adr = "docs/adr"
test_strategy = "docs/test.md"
security = "docs/security.md"
dod = "docs/dod.md"
constitution = "docs/constitution.md"
readme = "README.md"
docs = "docs/src"

[layout]
border_affordances = false

[opsx]
role_gating = "off"

[mcp]
name = "repo"
allow_repo_writes = true

[worktree.env]
copy = [".env"]

[worktree.ports]
base = 4000
stride = 5
vars = ["PORT"]

[worktree.hooks]
on_create = "up {worktree_id}"
on_remove = "down {worktree_id}"
"#;

/// Scenario: Wire and model round-trip.
#[test]
fn a_fully_populated_model_round_trips_through_the_file_format() {
    let model: PawConfig = FULLY_POPULATED
        .parse()
        .expect("fully populated config parses");
    assert_ne!(model, PawConfig::default());
    let written = model.to_toml().expect("serializes");
    let reparsed: PawConfig = written.parse().expect("written config parses");
    assert_eq!(reparsed, model, "written:\n{written}");
    assert!(
        written.starts_with("version = 2\n"),
        "written config declares the current version first:\n{written}"
    );
}

/// Scenario: The specs type key keeps its spelling.
#[test]
fn the_specs_type_key_keeps_its_spelling_when_written_back() {
    let model: PawConfig = "[specs]\ntype = \"openspec\"\n".parse().expect("parses");
    let written = model.to_toml().expect("serializes");
    assert!(
        written.contains("[specs]\ntype = \"openspec\""),
        "written:\n{written}"
    );
}

/// The global config path `git paw add-cli` writes under an overridden HOME.
fn global_config(home: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        home.join("Library/Application Support/git-paw/config.toml")
    } else {
        home.join(".config/git-paw/config.toml")
    }
}

/// Scenario: add-cli stamps an unversioned global config.
#[test]
fn add_cli_stamps_an_unversioned_global_config_and_keeps_both_clis() {
    let home = TempDir::new().expect("temp home");
    let path = global_config(home.path());
    fs::create_dir_all(path.parent().unwrap()).expect("config dir");
    fs::write(&path, "[clis.existing]\ncommand = \"/usr/bin/existing\"\n").expect("write");

    Command::cargo_bin("git-paw")
        .expect("binary")
        .args(["add-cli", "my-agent", "/usr/local/bin/my-agent"])
        .current_dir(home.path())
        .env("HOME", home.path())
        .env("XDG_CONFIG_HOME", home.path().join(".config"))
        .env("XDG_DATA_HOME", home.path().join(".local/share"))
        .assert()
        .success();

    let written = fs::read_to_string(&path).expect("read global config");
    assert!(written.starts_with("version = 2\n"), "written:\n{written}");
    let config: PawConfig = written.parse().expect("parses");
    assert_eq!(config.clis["existing"].command, "/usr/bin/existing");
    assert_eq!(config.clis["my-agent"].command, "/usr/local/bin/my-agent");
}
