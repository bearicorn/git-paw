//! Config schema version 2: the version-1 `[supervisor]` table is read
//! through an in-memory migration to `default_mode`, `[orchestrator]`,
//! `[workers]` and `[drive]`.
//!
//! Covers the `core-configuration` requirements *Configuration schema version
//! 2 relocates the supervisor table*, *A version-1 key and its version-2
//! counterpart conflict* and *A version-2 file does not accept the supervisor
//! table*, and *A migrated file keeps its meaning* for the rewrite behind
//! `git paw config migrate`. The merge rule is in `config_integration.rs`.

use std::fmt::Write as _;
use std::fs;

use git_paw::config::migrate::{KeyPath, KeyTarget, Rewrite, V1_TO_V2, rewrite_to_current};
use git_paw::config::{ApprovalLevel, DefaultMode, PawConfig, load_config_from};
use tempfile::TempDir;

/// A sample value for each version-1 location, as TOML: a scalar for a key,
/// the body of the table for a sub-table.
fn sample(from: &KeyPath) -> &'static str {
    match from.dotted().as_str() {
        "supervisor.enabled"
        | "supervisor.auto_revert"
        | "supervisor.learnings"
        | "supervisor.branch_refresh" => "true",
        "supervisor.verify_on_commit_nudge"
        | "supervisor.strict_branch_guard"
        | "supervisor.manual_approvals_log" => "false",
        "supervisor.cli" => "\"claude\"",
        "supervisor.approval" | "supervisor.agent_approval" => "\"manual\"",
        "supervisor.escalation" => "enabled = false\ntimeout_seconds = 60",
        "supervisor.tell" => "mode = \"send-keys\"\ninventory_max_age_seconds = 5",
        "supervisor.correction" => "auto_loopback = true\nmax_cycles = 3",
        "supervisor.conflict" => "window_seconds = 5",
        "supervisor.auto_approve" => "enabled = true\nsafe_commands = [\"ls\"]",
        "supervisor.common_dev_allowlist" => "stacks = [\"rust\"]",
        "supervisor.learnings_config.flush_interval_seconds" => "30",
        "supervisor.learnings_config.broker_publish" => "\"force_off\"",
        "supervisor.budget_max_cost" => "2.5",
        "supervisor.budget_on_exhausted" => "\"abandon\"",
        "supervisor.no_progress_window_seconds"
        | "supervisor.context_bloat_threshold_k"
        | "supervisor.budget_max_tokens"
        | "supervisor.blocked_on_supervisor_window_seconds" => "600",
        other if other.ends_with("_command") => "\"make check\"",
        other => panic!("no sample value for {other}; add one"),
    }
}

/// `path = value` as a TOML document.
fn render(path: &KeyPath, value: &str) -> String {
    match (path.table.is_empty(), path.key) {
        (true, Some(key)) => format!("{key} = {value}\n"),
        (false, Some(key)) => format!("[{}]\n{key} = {value}\n", path.table.join(".")),
        (_, None) => format!("[{}]\n{value}\n", path.table.join(".")),
    }
}

fn parse(text: &str) -> PawConfig {
    text.parse()
        .unwrap_or_else(|e| panic!("config should load: {e}\n{text}"))
}

#[test]
fn every_version1_path_loads_as_its_version2_path() {
    let mut rows = 0;
    for m in V1_TO_V2 {
        let KeyTarget::Moved(to) = m.to else {
            continue;
        };
        rows += 1;
        let value = sample(&m.from);
        let old = render(&m.from, value);
        let new = if to.table.is_empty() {
            // `enabled = true` is `default_mode = "coordinated"`, and a
            // version-1 table always yields the coordination tables.
            "default_mode = \"coordinated\"\n[orchestrator]\n".to_string()
        } else {
            // A version-1 table without `enabled` means bare.
            format!("default_mode = \"bare\"\n{}", render(&to, value))
        };
        assert_eq!(parse(&old), parse(&new), "{old}\nvs\n{new}");
    }
    assert_eq!(
        rows,
        V1_TO_V2.len() - 2,
        "every row but the two dropped tables"
    );
}

#[test]
fn a_section_without_enabled_means_bare() {
    let config = parse("[supervisor]\ncli = \"claude\"\n");
    assert_eq!(config.default_mode, Some(DefaultMode::Bare));
    assert_eq!(
        config.supervisor.and_then(|s| s.cli).as_deref(),
        Some("claude")
    );
}

#[test]
fn an_invalid_default_mode_is_refused() {
    let err = "default_mode = \"supervised\"\n"
        .parse::<PawConfig>()
        .expect_err("an unknown mode is refused")
        .to_string();
    for needle in ["default_mode", "coordinated", "bare"] {
        assert!(err.contains(needle), "{needle} missing from: {err}");
    }
}

#[test]
fn old_and_new_spellings_of_one_key_conflict() {
    let dir = TempDir::new().unwrap();
    let repo = dir.path().join("repo");
    let file = repo.join(".git-paw").join("config.toml");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(
        &file,
        "[supervisor]\ntest_command = \"a\"\n[orchestrator.gates]\ntest_command = \"b\"\n",
    )
    .unwrap();

    let err = load_config_from(&dir.path().join("none.toml"), &repo)
        .expect_err("a key set under both spellings is refused")
        .to_string();
    for needle in [
        file.display().to_string(),
        "[supervisor] test_command".to_string(),
        "[orchestrator.gates] test_command".to_string(),
    ] {
        assert!(err.contains(&needle), "{needle} missing from: {err}");
    }
}

#[test]
fn unrelated_old_and_new_keys_coexist() {
    let config = parse("[supervisor]\ntest_command = \"a\"\n[workers]\napproval = \"manual\"\n");
    let group = config.supervisor.expect("coordination tables");
    assert_eq!(group.test_command.as_deref(), Some("a"));
    assert_eq!(group.agent_approval, Some(ApprovalLevel::Manual));
}

#[test]
fn a_version2_file_refuses_the_supervisor_table() {
    let err = "version = 2\n[supervisor]\ncli = \"claude\"\n"
        .parse::<PawConfig>()
        .expect_err("version 2 has one spelling")
        .to_string();
    assert!(err.contains("[supervisor]"), "{err}");
}

#[test]
fn a_version1_file_is_never_rewritten() {
    let dir = TempDir::new().unwrap();
    let repo = dir.path().join("repo");
    let file = repo.join(".git-paw").join("config.toml");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    let raw = "[supervisor]\nenabled = true\ntest_command = \"just check\"\n";
    fs::write(&file, raw).unwrap();
    let before = fs::metadata(&file).unwrap().modified().unwrap();

    let config = load_config_from(&dir.path().join("none.toml"), &repo)
        .unwrap()
        .config;

    assert_eq!(fs::read_to_string(&file).unwrap(), raw);
    assert_eq!(fs::metadata(&file).unwrap().modified().unwrap(), before);
    assert!(config.coordinated_by_default());
    assert_eq!(
        config.supervisor.and_then(|s| s.test_command).as_deref(),
        Some("just check")
    );
}

/// The text `rewrite_to_current` writes for a version-1 `text`.
fn rewritten(text: &str) -> String {
    match rewrite_to_current(text) {
        Ok(Rewrite::Migrated { text, .. }) => text,
        other => panic!("expected a rewrite of:\n{text}\ngot {other:?}"),
    }
}

/// Scenario: Every mapped path round-trips through the rewrite.
#[test]
fn every_mapped_path_round_trips_through_the_rewrite() {
    for m in V1_TO_V2 {
        let old = render(&m.from, sample(&m.from));
        let new = rewritten(&old);
        assert!(!new.contains("[supervisor"), "{old}\nbecame\n{new}");
        assert_eq!(parse(&new), parse(&old), "{old}\nbecame\n{new}");
    }
}

/// Every row in one file, `enabled` included, loads the same after the
/// rewrite.
#[test]
fn a_file_setting_every_row_round_trips_through_the_rewrite() {
    // Each table's lines, in first-seen order, so a table is written once.
    let mut tables: Vec<(String, String)> = vec![("supervisor".into(), String::new())];
    for m in V1_TO_V2 {
        let value = sample(&m.from);
        let (header, line) = match m.from.key {
            Some(key) => (m.from.table.join("."), format!("{key} = {value}\n")),
            None => (m.from.table.join("."), format!("{value}\n")),
        };
        match tables.iter_mut().find(|(h, _)| *h == header) {
            Some((_, body)) => body.push_str(&line),
            None => tables.push((header, line)),
        }
    }
    let old = tables
        .iter()
        .fold(String::new(), |mut text, (header, body)| {
            let _ = writeln!(text, "[{header}]\n{body}");
            text
        });
    let new = rewritten(&old);
    assert!(!new.contains("[supervisor"), "{new}");
    assert_eq!(parse(&new), parse(&old), "{old}\nbecame\n{new}");
}

/// Each era's fixture loads the same after the rewrite.
#[test]
fn every_era_fixture_round_trips_through_the_rewrite() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/config");
    for name in [
        "v0.2.0",
        "v0.4-broker",
        "v0.5-supervisor",
        "v0.7-mcp",
        "v0.15-worktree",
    ] {
        let old = fs::read_to_string(dir.join(format!("{name}.toml"))).expect("fixture");
        let new = rewritten(&old);
        assert_eq!(parse(&new), parse(&old), "{name}:\n{new}");
    }
}
