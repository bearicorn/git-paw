//! `git paw init` writes the version-2 coordination tables as commented
//! examples, enumerating every gate-command key, and no `[supervisor]` text.
//!
//! Covers the `supervisor-config` scenarios "`git paw init` writes the
//! commented tables" and "The commented tables are valid TOML when
//! uncommented", and the `core-configuration` scenario "The template carries
//! no supervisor table".

use assert_cmd::Command;

mod helpers;
use helpers::*;

/// The commented table headers init writes, each on its own line.
const HEADERS: [&str; 4] = [
    "# [orchestrator]",
    "# [orchestrator.gates]",
    "# [workers]",
    "# [drive]",
];

/// The eight gate-command keys `[orchestrator.gates]` enumerates.
const GATE_KEYS: [&str; 8] = [
    "test_command",
    "lint_command",
    "build_command",
    "doc_build_command",
    "doc_tool_command",
    "spec_validate_command",
    "fmt_check_command",
    "security_audit_command",
];

fn run_init(repo: &std::path::Path) {
    Command::cargo_bin("git-paw")
        .expect("binary exists")
        .current_dir(repo)
        .arg("init")
        .env("HOME", tempfile::tempdir().unwrap().path())
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_CONFIG_HOME")
        .assert()
        .success();
}

fn init_config() -> (TestRepo, String) {
    let repo = setup_test_repo();
    run_init(repo.path());
    let content = std::fs::read_to_string(repo.path().join(".git-paw").join("config.toml"))
        .expect("config.toml written");
    (repo, content)
}

/// Strips a trailing `# …` annotation outside a double-quoted string.
fn strip_inline_comment(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut in_string = false;
    for c in line.chars() {
        if c == '"' {
            in_string = !in_string;
        } else if c == '#' && !in_string {
            break;
        }
        out.push(c);
    }
    out.trim_end().to_string()
}

/// The commented block under `header`: the `# `-prefixed lines after it, up
/// to the first line that is not an assignment.
fn uncommented_block(content: &str, header: &str) -> String {
    let start = content
        .lines()
        .position(|l| l == header)
        .unwrap_or_else(|| panic!("{header} on its own line in:\n{content}"));
    let mut block = format!("{}\n", header.trim_start_matches("# "));
    for line in content.lines().skip(start + 1) {
        let Some(body) = line.strip_prefix("# ") else {
            break;
        };
        if !body.contains(" = ") || body.starts_with('[') {
            break;
        }
        block.push_str(&strip_inline_comment(body));
        block.push('\n');
    }
    block
}

#[test]
fn init_writes_the_commented_tables_with_every_gate_key() {
    let (_repo, content) = init_config();

    for header in HEADERS {
        assert!(
            content.lines().any(|l| l == header),
            "config.toml should carry `{header}` on its own line; got:\n{content}"
        );
    }
    for key in GATE_KEYS {
        let needle = format!("# {key} =");
        assert!(
            content.contains(&needle),
            "missing `{needle}` in:\n{content}"
        );
    }
    assert!(
        content.lines().any(|l| l == "version = 2"),
        "the template declares version 2; got:\n{content}"
    );
    assert!(
        !content.contains("[supervisor"),
        "the template carries no supervisor table; got:\n{content}"
    );
}

#[test]
fn the_commented_tables_are_valid_toml_when_uncommented() {
    let (_repo, content) = init_config();
    let toml = format!(
        "version = 2\n{}",
        HEADERS
            .iter()
            .map(|h| uncommented_block(&content, h))
            .collect::<Vec<_>>()
            .join("\n")
    );

    let parsed: git_paw::config::PawConfig = toml
        .parse()
        .unwrap_or_else(|e| panic!("uncommented tables should parse: {e}\n{toml}"));
    let group = parsed.supervisor.expect("coordination tables parse");

    assert_eq!(group.cli.as_deref(), Some("claude"));
    assert_eq!(group.approval, Some(git_paw::config::ApprovalLevel::Manual));
    let gates = [
        &group.test_command,
        &group.lint_command,
        &group.build_command,
        &group.doc_build_command,
        &group.doc_tool_command,
        &group.spec_validate_command,
        &group.fmt_check_command,
        &group.security_audit_command,
    ];
    assert!(
        gates.iter().all(|g| g.is_some()),
        "every gate command carries its example; parsed from:\n{toml}"
    );
    assert!(
        group
            .spec_validate_command
            .as_deref()
            .is_some_and(|c| c.contains("{{CHANGE_ID}}")),
        "spec_validate_command keeps the literal {{CHANGE_ID}} placeholder"
    );
}

#[test]
fn init_is_idempotent_and_does_not_duplicate_the_commented_tables() {
    let repo = setup_test_repo();
    run_init(repo.path());
    run_init(repo.path());
    let content = std::fs::read_to_string(repo.path().join(".git-paw").join("config.toml"))
        .expect("config.toml written");
    for header in HEADERS {
        let count = content.lines().filter(|l| *l == header).count();
        assert_eq!(count, 1, "{header} appears {count} times in:\n{content}");
    }
}
