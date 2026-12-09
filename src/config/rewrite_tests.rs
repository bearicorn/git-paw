//! Tests for [`rewrite_to_current`], the comment-preserving rewrite behind
//! `git paw config migrate`. The per-row round trip is in
//! `tests/config_v2_migration.rs`; the command in `tests/config_migrate.rs`.

use super::PawConfig;
use super::migrate::{LayoutError, Rewrite, RewriteError, VersionError, rewrite_to_current};

fn migrated(text: &str) -> (String, super::migrate::RewriteReport) {
    match rewrite_to_current(text) {
        Ok(Rewrite::Migrated { text, report }) => (text, report),
        other => panic!("expected a rewrite of:\n{text}\ngot {other:?}"),
    }
}

fn load(text: &str) -> PawConfig {
    text.parse()
        .unwrap_or_else(|e| panic!("config should load: {e}\n{text}"))
}

/// Scenario: Comments survive the migration.
#[test]
fn comments_survive_the_migration() {
    let broker = "[broker]\n# fixed port for CI\nport = 9119\n";
    let old = format!(
        "# team config\n\n{broker}\n[supervisor]\n# run the full suite\ntest_command = \"just check\"\n"
    );
    let (new, _) = migrated(&old);
    assert!(new.starts_with("# team config\n"), "{new}");
    assert!(new.contains(broker), "{new}");
    assert!(
        new.contains("[orchestrator.gates]\n# run the full suite\ntest_command = \"just check\"\n"),
        "{new}"
    );
    assert_eq!(load(&new), load(&old));
}

#[test]
fn untouched_tables_keep_their_text_and_order() {
    let head =
        "default_cli = \"claude\" # pick one\n\n[broker]\nbind = \"127.0.0.1\"\nport = 9119\n\n";
    let tail = "\n# layout of the grid\n[layout]\nmax_panes_per_window = 4\n";
    let old = format!("{head}[supervisor]\ncli = \"claude\"\n{tail}");
    let (new, _) = migrated(&old);
    let layout_at = new
        .find("# layout of the grid")
        .expect("layout comment kept");
    let orchestrator_at = new.find("[orchestrator]").expect("orchestrator written");
    assert!(
        new.contains("default_cli = \"claude\" # pick one\n"),
        "{new}"
    );
    assert!(
        new.contains("[broker]\nbind = \"127.0.0.1\"\nport = 9119\n"),
        "{new}"
    );
    assert!(new.ends_with(tail), "{new}");
    assert!(
        orchestrator_at < layout_at,
        "moved keys sit where [supervisor] was:\n{new}"
    );
    assert_eq!(load(&new), load(&old));
}

#[test]
fn a_comment_on_a_moved_table_moves_with_it_and_a_dropped_table_takes_its_comments() {
    let old = "[supervisor]\ncli = \"claude\"\n\n# loop back twice\n[supervisor.correction]\n\
               max_cycles = 2\n\n# old allowlist\n[supervisor.auto_approve]\nenabled = true\n";
    let (new, report) = migrated(old);
    assert!(
        new.contains("# loop back twice\n[drive.correction]\nmax_cycles = 2\n"),
        "{new}"
    );
    assert!(!new.contains("old allowlist"), "{new}");
    assert!(!new.contains("auto_approve"), "{new}");
    assert_eq!(report.dropped, ["supervisor.auto_approve"]);
    assert_eq!(load(&new), load(old));
}

#[test]
fn the_version_goes_first_whatever_the_file_starts_with() {
    for (old, starts) in [
        ("[broker]\nport = 9119\n", "version = 2\n\n[broker]\n"),
        (
            "# a\n[broker]\nport = 9119\n",
            "version = 2\n\n# a\n[broker]\n",
        ),
        (
            "# a\n\ndefault_cli = \"x\"\n",
            "# a\n\nversion = 2\ndefault_cli = \"x\"\n",
        ),
        (
            "version = 1\n[broker]\nport = 9119\n",
            "version = 2\n[broker]\n",
        ),
        (
            "default_cli = \"x\"\nversion = 1\n",
            "version = 2\ndefault_cli = \"x\"\n",
        ),
    ] {
        let (new, _) = migrated(old);
        assert!(new.starts_with(starts), "{old:?} became:\n{new}");
    }
}

/// Scenario: The version-1 auto keeps its meaning.
#[test]
fn the_version1_auto_is_written_as_accept_edits_and_reported() {
    let old = "[supervisor]\nagent_approval = \"auto\" # workers\n\n\
               [profiles.routine]\nkind = \"worker\"\ndescription = \"r\"\ncli = \"claude\"\napproval = \"auto\"\n\n\
               [clis.mine]\ncommand = \"/bin/mine\"\napproval_args = { auto = \"--yes\" }\n";
    let (new, report) = migrated(old);
    assert!(
        new.contains("[workers]\napproval = \"accept-edits\" # workers\n"),
        "{new}"
    );
    assert!(new.contains("approval = \"accept-edits\"\n"), "{new}");
    assert!(
        new.contains("approval_args = { auto = \"--yes\", accept-edits = \"--yes\" }"),
        "{new}"
    );
    assert_eq!(
        report.rewritten,
        [
            "supervisor.agent_approval",
            "profiles.routine.approval",
            "clis.mine.approval_args.auto"
        ]
    );
    assert_eq!(load(&new), load(old));
}

#[test]
fn an_implied_dashboard_is_written_and_an_explicit_one_left_alone() {
    for (old, dashboard) in [
        ("[broker]\nenabled = true\n", true),
        ("[dashboard]\nrefresh_ms = 500\n", true),
        (
            "[broker]\nenabled = true\n[dashboard]\nenabled = false\n",
            false,
        ),
        ("[broker]\nenabled = false\n", false),
    ] {
        let (new, report) = migrated(old);
        assert_eq!(report.dashboard, dashboard, "{old}");
        assert_eq!(
            new.matches("enabled = true").count(),
            old.matches("enabled = true").count() + usize::from(dashboard),
            "{old} became:\n{new}"
        );
        assert_eq!(load(&new), load(old), "{old} became:\n{new}");
    }
}

#[test]
fn dotted_and_inline_supervisor_tables_are_migrated() {
    for old in [
        "supervisor.cli = \"claude\"\nsupervisor.enabled = true\n",
        "supervisor = { cli = \"claude\", correction = { max_cycles = 2 } }\n",
        "[supervisor]\ncli = \"claude\"\ncorrection.max_cycles = 2\nlearnings_config = { broker_publish = \"force_off\" }\n",
    ] {
        let (new, _) = migrated(old);
        assert!(!new.contains("supervisor"), "{old} became:\n{new}");
        assert_eq!(load(&new), load(old), "{old} became:\n{new}");
    }
}

#[test]
fn moved_keys_join_an_existing_version2_table() {
    let old =
        "[supervisor]\nlint_command = \"lint\"\n\n[orchestrator.gates]\ntest_command = \"t\"\n";
    let (new, _) = migrated(old);
    assert!(
        new.contains("[orchestrator.gates]\ntest_command = \"t\"\nlint_command = \"lint\"\n"),
        "{new}"
    );
    assert_eq!(load(&new), load(old));
}

/// Scenario: A second run changes nothing.
#[test]
fn a_rewritten_file_is_already_current() {
    let (new, _) = migrated("[supervisor]\nenabled = true\ntest_command = \"just check\"\n");
    assert_eq!(rewrite_to_current(&new), Ok(Rewrite::AlreadyCurrent));
}

#[test]
fn a_file_it_cannot_migrate_is_refused() {
    let conflict = rewrite_to_current("[supervisor]\ncli = \"a\"\n[orchestrator]\ncli = \"b\"\n")
        .expect_err("a conflict is refused");
    let message = conflict.to_string();
    assert!(
        message.contains("supervisor.cli") && message.contains("orchestrator.cli"),
        "{message}"
    );
    for (text, expected) in [
        ("[broker\n", "parse"),
        ("version = 3\n", "unsupported"),
        ("version = 0\n", "invalid"),
        (
            "version = 2\n[supervisor]\ncli = \"a\"\n",
            "supervisor in version 2",
        ),
    ] {
        let error = rewrite_to_current(text).expect_err("refused");
        let kind = match error {
            RewriteError::Parse(_) => "parse",
            RewriteError::Version(VersionError::Unsupported(_)) => "unsupported",
            RewriteError::Version(VersionError::Invalid(_)) => "invalid",
            RewriteError::Layout(ref e) if e == &[LayoutError::SupervisorInVersion2] => {
                "supervisor in version 2"
            }
            RewriteError::Layout(_) => "conflict",
        };
        assert_eq!(kind, expected, "{text}");
    }
}
