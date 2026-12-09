use super::*;
use crate::agent_cli::DEFAULT_DIALOG_MARKERS;
use crate::config::claude_prompt_profile;
use crate::error::PawError;
use std::path::{Path, PathBuf};

/// The binary path `pipe_pane` tests record through.
const EXE: &str = "/opt/bin/git-paw";
use std::time::{Duration, SystemTime};

fn make_pane(branch: &str, worktree: &str, cli: &str) -> PaneSpec {
    PaneSpec {
        branch: branch.to_owned(),
        worktree: worktree.to_owned(),
        cli_command: cli.to_owned(),
        ..Default::default()
    }
}

/// Helper: extract command strings matching a keyword from a session's commands.
fn commands_containing(cmds: &[String], keyword: &str) -> Vec<String> {
    cmds.iter()
        .filter(|c| c.contains(keyword))
        .cloned()
        .collect()
}

// -----------------------------------------------------------------------
// AC: Checks tmux presence with actionable error
// Behavioral: verifies the public contract — does the system detect tmux?
// -----------------------------------------------------------------------

#[test]
#[serial_test::serial]
fn ensure_tmux_installed_succeeds_when_present() {
    // Requires #[serial] because detect tests modify PATH.
    assert!(ensure_tmux_installed().is_ok());
}

// -----------------------------------------------------------------------
// AC: Creates named sessions, handles collision
// Behavioral: session name is a public field used by attach, status, and
// dry-run output. The exact naming convention is the public contract.
// -----------------------------------------------------------------------

#[test]
fn session_is_named_after_project() {
    let session = TmuxSessionBuilder::new("my-project")
        .add_pane(make_pane("main", "/tmp/wt", "claude"))
        .build()
        .unwrap();

    assert_eq!(session.name, "paw-my-project");
}

#[test]
fn session_creation_command_uses_session_name() {
    let session = TmuxSessionBuilder::new("app")
        .add_pane(make_pane("main", "/tmp/wt", "claude"))
        .build()
        .unwrap();

    let cmds = session.command_strings();
    assert!(
        cmds.iter()
            .any(|c| c.contains("new-session") && c.contains("paw-app")),
        "should create a tmux session named paw-app"
    );
}

/// AC: Session creation passes explicit dimensions for headless environments
/// — basic builder.
#[test]
fn new_session_passes_explicit_x_and_y() {
    let session = TmuxSessionBuilder::new("app")
        .add_pane(make_pane("main", "/tmp/wt", "claude"))
        .build()
        .unwrap();

    let cmds = session.command_strings();
    let new_session_cmd = cmds
        .iter()
        .find(|c| c.contains("new-session"))
        .expect("new-session command present");
    assert!(
        new_session_cmd.contains("-x 480"),
        "new-session must pass -x 480; got: {new_session_cmd}"
    );
    assert!(
        new_session_cmd.contains("-y 140"),
        "new-session must pass -y 140; got: {new_session_cmd}"
    );
}

/// AC: Session creation sets global default-size after new-session
/// — basic builder.
#[test]
fn basic_builder_sets_default_size_after_new_session() {
    let session = TmuxSessionBuilder::new("app")
        .add_pane(make_pane("main", "/tmp/wt", "claude"))
        .build()
        .unwrap();

    let cmds = session.command_strings();
    let new_session_idx = cmds
        .iter()
        .position(|c| c.contains("new-session"))
        .expect("new-session in command list");
    let default_size_idx = cmds
        .iter()
        .position(|c| {
            c.contains("set-option") && c.contains("default-size") && c.contains("480x140")
        })
        .expect("set-option default-size 200x50 in command list");
    assert!(
        default_size_idx > new_session_idx,
        "set-option default-size must come AFTER new-session (set-option needs a running server); got order new={new_session_idx}, default-size={default_size_idx}"
    );
}

#[test]
fn session_name_override_replaces_default() {
    let session = TmuxSessionBuilder::new("my-project")
        .session_name("custom-session-name".to_string())
        .add_pane(make_pane("main", "/tmp/wt", "claude"))
        .build()
        .unwrap();

    assert_eq!(session.name, "custom-session-name");
    let cmds = session.command_strings();
    assert!(
        cmds.iter()
            .any(|c| c.contains("new-session") && c.contains("custom-session-name")),
        "should use overridden session name"
    );
}

// -----------------------------------------------------------------------
// AC: Dynamic pane count based on input
// Dry-run contract: verifies the number of commands matches the number of
// panes the user requested. Actual pane creation verified by e2e test
// tmux_session_with_five_panes_and_different_clis.
// -----------------------------------------------------------------------

#[test]
fn pane_count_matches_input_for_two_panes() {
    let session = TmuxSessionBuilder::new("proj")
        .add_pane(make_pane("feat/auth", "/tmp/wt1", "claude"))
        .add_pane(make_pane("feat/api", "/tmp/wt2", "codex"))
        .build()
        .unwrap();

    let cmds = session.command_strings();
    let send_keys: Vec<String> = commands_containing(&cmds, "send-keys")
        .into_iter()
        .filter(|c| !c.trim_end().ends_with("C-u"))
        .collect();
    assert_eq!(
        send_keys.len(),
        2,
        "should send commands to exactly 2 panes"
    );
}

#[test]
fn pane_count_matches_input_for_five_panes() {
    let mut builder = TmuxSessionBuilder::new("proj");
    for i in 0..5 {
        builder = builder.add_pane(make_pane(
            &format!("feat/b{i}"),
            &format!("/tmp/wt{i}"),
            "claude",
        ));
    }
    let session = builder.build().unwrap();

    let cmds = session.command_strings();
    let send_keys: Vec<String> = commands_containing(&cmds, "send-keys")
        .into_iter()
        .filter(|c| !c.trim_end().ends_with("C-u"))
        .collect();
    assert_eq!(
        send_keys.len(),
        5,
        "should send commands to exactly 5 panes"
    );
}

#[test]
fn building_with_no_panes_is_an_error() {
    let result = TmuxSessionBuilder::new("proj").build();
    assert!(result.is_err(), "session with no panes should fail");
}

// -----------------------------------------------------------------------
// AC: Correct commands sent to panes
// Dry-run contract: users see these exact commands in --dry-run output,
// so the format (CLI command in send-keys, worktree on split-window -c)
// is user-facing.
// -----------------------------------------------------------------------

#[test]
fn each_pane_receives_bare_cli_command_and_split_carries_worktree() {
    let session = TmuxSessionBuilder::new("proj")
        .add_pane(make_pane("feat/auth", "/home/user/wt-auth", "claude"))
        .add_pane(make_pane("feat/api", "/home/user/wt-api", "gemini"))
        .build()
        .unwrap();

    let cmds = session.command_strings();
    let send_keys: Vec<String> = commands_containing(&cmds, "send-keys")
        .into_iter()
        .filter(|c| !c.trim_end().ends_with("C-u"))
        .collect();

    // Pane 0 uses `-c` on `new-session` for its directory and runs only
    // the bare CLI command.
    assert!(
        send_keys[0].contains("claude"),
        "first pane should run claude; got: {}",
        send_keys[0]
    );

    // Subsequent panes must not prefix `cd <worktree> &&` — the cwd is
    // baked into the split via `-c <worktree>` instead, avoiding the
    // send-keys race documented at the call site.
    assert!(
        send_keys[1].contains("gemini"),
        "second pane should run gemini; got: {}",
        send_keys[1]
    );
    assert!(
        !send_keys[1].contains("cd /home/user/wt-api"),
        "second pane send-keys MUST NOT prefix `cd <worktree>`; got: {}",
        send_keys[1]
    );

    // The split-window that creates pane 1 should carry the worktree as
    // `-c <worktree>`.
    let splits = commands_containing(&cmds, "split-window");
    assert!(
        splits.iter().any(|c| c.contains("-c /home/user/wt-api")),
        "split-window for pane 1 should pass -c /home/user/wt-api; got: {splits:?}"
    );
}

#[test]
fn pane_commands_are_submitted_with_enter() {
    let session = TmuxSessionBuilder::new("proj")
        .add_pane(make_pane("main", "/tmp/wt", "aider"))
        .build()
        .unwrap();

    let cmds = session.command_strings();
    let send_keys: Vec<String> = commands_containing(&cmds, "send-keys")
        .into_iter()
        .filter(|c| !c.trim_end().ends_with("C-u"))
        .collect();
    assert!(
        send_keys[0].contains("Enter"),
        "send-keys should press Enter to submit"
    );
}

#[test]
fn each_pane_targets_a_distinct_pane_index() {
    let session = TmuxSessionBuilder::new("proj")
        .add_pane(make_pane("feat/a", "/tmp/a", "claude"))
        .add_pane(make_pane("feat/b", "/tmp/b", "codex"))
        .add_pane(make_pane("feat/c", "/tmp/c", "gemini"))
        .build()
        .unwrap();

    let cmds = session.command_strings();
    let send_keys: Vec<String> = commands_containing(&cmds, "send-keys")
        .into_iter()
        .filter(|c| !c.trim_end().ends_with("C-u"))
        .collect();

    assert!(
        send_keys[0].contains(":0.0"),
        "first pane should target :0.0"
    );
    assert!(
        send_keys[1].contains(":0.1"),
        "second pane should target :0.1"
    );
    assert!(
        send_keys[2].contains(":0.2"),
        "third pane should target :0.2"
    );
}

// -----------------------------------------------------------------------
// AC: Pane titles show branch and CLI
// Dry-run contract: title format is user-visible in both --dry-run output
// and tmux pane borders. Actual tmux titles verified by e2e test
// tmux_session_with_five_panes_and_different_clis.
// -----------------------------------------------------------------------

#[test]
fn each_pane_is_titled_with_its_branch() {
    let session = TmuxSessionBuilder::new("proj")
        .add_pane(make_pane("feat/auth", "/tmp/wt1", "claude"))
        .add_pane(make_pane("fix/api", "/tmp/wt2", "gemini"))
        .build()
        .unwrap();

    let cmds = session.command_strings();
    let select_panes = commands_containing(&cmds, "select-pane");

    assert_eq!(select_panes.len(), 2, "each pane should get a title");
    // The title is the pane's branch id only — the CLI command is no
    // longer part of the title (it reads cleanly in the label strip).
    assert!(
        select_panes[0].ends_with("-T feat/auth"),
        "first pane title should be 'feat/auth', got: {}",
        select_panes[0]
    );
    assert!(
        !select_panes[0].contains("claude"),
        "first pane title should not include the CLI command, got: {}",
        select_panes[0]
    );
    assert!(
        select_panes[1].ends_with("-T fix/api"),
        "second pane title should be 'fix/api', got: {}",
        select_panes[1]
    );
}

/// Scenario: Each pane also gets a pane-scoped `@paw_role` user option
/// carrying its role label. This is the clobber-proof source of the border
/// label: the agent CLI overwrites `#{pane_title}` via OSC sequences, but
/// the `@paw_role` pane option git-paw sets is never overwritten, so the
/// `pane-border-format` conditional keeps showing the role.
#[test]
fn each_pane_gets_a_stable_paw_role_option() {
    let session = TmuxSessionBuilder::new("proj")
        .add_pane(make_pane("feat/auth", "/tmp/wt1", "claude"))
        .add_pane(make_pane("fix/api", "/tmp/wt2", "gemini"))
        .build()
        .unwrap();

    let cmds = session.command_strings();
    // Pane-scoped option assignments only — exclude the pane-border-format
    // command, which also mentions @paw_role inside its conditional.
    let role_opts: Vec<&String> = cmds
        .iter()
        .filter(|c| c.contains("set-option") && c.contains(" -p ") && c.contains("@paw_role"))
        .collect();
    assert_eq!(
        role_opts.len(),
        2,
        "each pane should get a @paw_role option"
    );
    assert!(
        role_opts.iter().any(|c| c.ends_with("@paw_role feat/auth")),
        "first pane should set `@paw_role feat/auth` pane-scoped; got: {role_opts:#?}"
    );
    assert!(
        role_opts.iter().any(|c| c.ends_with("@paw_role fix/api")),
        "second pane should set `@paw_role fix/api`; got: {role_opts:#?}"
    );
}

#[test]
fn pane_border_status_is_configured() {
    let session = TmuxSessionBuilder::new("proj")
        .add_pane(make_pane("main", "/tmp/wt", "claude"))
        .build()
        .unwrap();

    let cmds = session.command_strings();
    assert!(
        cmds.iter()
            .any(|c| c.contains("pane-border-status") && c.contains("top")),
        "should configure pane-border-status to top"
    );
    assert!(
        cmds.iter()
            .any(|c| c.contains("pane-border-format") && c.contains("#{pane_title}")),
        "should configure pane-border-format to show pane title"
    );
}

// -----------------------------------------------------------------------
// supervisor-pane-affordances: heavy borders + per-pane labels + active
// highlight, scoped to the session, with a config opt-out and graceful
// degradation on older tmux.
// -----------------------------------------------------------------------

/// The five affordance `set-option` invocations a session must carry when
/// affordances are on, paired with their exact values.
const AFFORDANCE_OPTIONS: [(&str, &str); 5] = [
    ("pane-border-lines", "double"),
    ("pane-border-style", "fg=colour238"),
    ("pane-active-border-style", "fg=colour45,bold"),
    ("pane-border-status", "top"),
    (
        "pane-border-format",
        "#[fg=colour39,bold,reverse] #{pane_index}: #{?#{@paw_role},#{@paw_role},#{pane_title}} #[default]",
    ),
];

/// Scenario: Heavy border option is set on the session — and the other
/// four affordance options, all scoped with `-t <session>`.
#[test]
fn builder_emits_all_five_affordances_scoped_to_session_by_default() {
    let session = TmuxSessionBuilder::new("aff-default")
        .add_pane(make_pane("feat/a", "/tmp/wt", "claude"))
        .build()
        .unwrap();
    let cmds = session.command_strings();
    for (option, value) in AFFORDANCE_OPTIONS {
        assert!(
            cmds.iter().any(|c| c.contains("set-option")
                && c.contains("-t paw-aff-default")
                && c.contains(option)
                && c.contains(value)),
            "expected `set-option -t paw-aff-default {option} {value}`; cmds:\n{cmds:#?}"
        );
    }
}

/// Scenario: Border format includes index and the role label — the format
/// string is exactly ` #{pane_index}: #{?#{@paw_role},#{@paw_role},#{pane_title}} `
/// (spaces preserved). The conditional prefers the git-paw-set `@paw_role`
/// pane option (not clobbered by the CLI) over `#{pane_title}`.
#[test]
fn border_format_is_index_then_role_with_padding() {
    let session = TmuxSessionBuilder::new("fmt")
        .add_pane(make_pane("feat/a", "/tmp/wt", "claude"))
        .build()
        .unwrap();
    let format_cmd = session
        .command_strings()
        .into_iter()
        .find(|c| c.contains("pane-border-format"))
        .expect("pane-border-format set-option present");
    assert!(
            format_cmd.ends_with(
                "pane-border-format #[fg=colour39,bold,reverse] #{pane_index}: #{?#{@paw_role},#{@paw_role},#{pane_title}} #[default]"
            ),
            "format must be the reverse-video label bar preferring @paw_role; got: {format_cmd}"
        );
}

/// Scenario: Active border style is applied — a bright bold colour for the
/// active border and a dim colour for inactive borders.
#[test]
fn active_and_inactive_border_styles_applied() {
    let session = TmuxSessionBuilder::new("styles")
        .add_pane(make_pane("feat/a", "/tmp/wt", "claude"))
        .build()
        .unwrap();
    let cmds = session.command_strings();
    assert!(
        cmds.iter()
            .any(|c| c.contains("pane-active-border-style") && c.contains("colour45,bold")),
        "active border must be colour45,bold; cmds:\n{cmds:#?}"
    );
    assert!(
        cmds.iter()
            .any(|c| c.contains("pane-border-style") && c.contains("colour238")),
        "inactive border must be colour238; cmds:\n{cmds:#?}"
    );
}

/// Spec scenario "`NO_COLOR` uses attributes only" (`supervisor-launch`): with
/// `NO_COLOR` in the session environment, both builders set attribute-only
/// border and label styles with no `colour` or `fg=`/`bg=` term.
#[test]
fn no_color_border_styles_carry_attributes_only() {
    let env = [("NO_COLOR".to_string(), "1".to_string())];
    let bare = TmuxSessionBuilder::new("nocolor")
        .set_environment("NO_COLOR", "1")
        .add_pane(make_pane("feat/a", "/tmp/wt", "claude"))
        .build()
        .unwrap();
    let supervised = build_supervisor_session(
        "nocolor-sup",
        None,
        &make_pane("dashboard", "/tmp/repo", "git-paw __dashboard"),
        &[make_pane("feat/a", "/tmp/wt", "claude")],
        crate::surface::supervisor_layout(1, true, &crate::surface::GridSettings::default())
            .unwrap(),
        false,
        true,
        &env,
    )
    .unwrap();
    for session in [bare, supervised] {
        let cmds = session.command_strings();
        let value_of = |option: &str| {
            cmds.iter()
                .find(|c| c.contains("set-option") && c.contains(&format!(" {option} ")))
                .unwrap_or_else(|| panic!("{option} set; cmds:\n{cmds:#?}"))
                .split_once(&format!(" {option} "))
                .map(|(_, v)| v.to_string())
                .unwrap()
        };
        assert_eq!(value_of("pane-active-border-style"), "bold");
        assert_eq!(value_of("pane-border-style"), "default");
        assert!(value_of("pane-border-format").starts_with("#[bold,reverse] "));
        for option in [
            "pane-active-border-style",
            "pane-border-style",
            "pane-border-format",
        ] {
            let value = value_of(option);
            for term in ["colour", "fg=", "bg="] {
                assert!(!value.contains(term), "{option} {value:?} carries {term:?}");
            }
        }
    }
}

/// Pane 0 starts with the session, before `set-environment` runs, so both
/// builders pass `NO_COLOR` to `new-session -e` — and only when it is set.
#[test]
fn new_session_starts_pane_zero_with_no_color() {
    let env = [("NO_COLOR".to_string(), "1".to_string())];
    let build = |env: &[(String, String)]| {
        let mut bare = TmuxSessionBuilder::new("nc-first");
        for (k, v) in env {
            bare = bare.set_environment(k, v);
        }
        let bare = bare
            .add_pane(make_pane("feat/a", "/tmp/wt", "claude"))
            .build()
            .unwrap();
        let supervised = build_supervisor_session(
            "nc-first-sup",
            None,
            &make_pane("dashboard", "/tmp/repo", "git-paw __dashboard"),
            &[make_pane("feat/a", "/tmp/wt", "claude")],
            crate::surface::supervisor_layout(1, true, &crate::surface::GridSettings::default())
                .unwrap(),
            false,
            true,
            env,
        )
        .unwrap();
        [bare, supervised].map(|session| {
            session
                .command_strings()
                .into_iter()
                .find(|c| c.contains("new-session"))
                .expect("new-session queued")
        })
    };
    for new_session in build(&env) {
        assert!(new_session.contains(" -e NO_COLOR=1 "), "{new_session}");
    }
    for new_session in build(&[]) {
        assert!(!new_session.contains("NO_COLOR"), "{new_session}");
    }
}

/// An empty `NO_COLOR` does not ask for no colour: the coloured styles stay.
#[test]
fn an_empty_no_color_keeps_the_coloured_border_styles() {
    let session = TmuxSessionBuilder::new("emptync")
        .set_environment("NO_COLOR", "")
        .add_pane(make_pane("feat/a", "/tmp/wt", "claude"))
        .build()
        .unwrap();
    let cmds = session.command_strings();
    for (option, value) in AFFORDANCE_OPTIONS {
        assert!(
            cmds.iter()
                .any(|c| c.contains(option) && c.ends_with(value)),
            "expected `{option} {value}`; cmds:\n{cmds:#?}"
        );
    }
}

/// Spec scenario "Explicit false skips all affordances"
/// (`supervisor-launch` / *`border_affordances` config field*): none of the
/// five `set-option` invocations and none of the per-pane `select-pane -T`
/// title sets are emitted, but the CLI still launches — and, per the
/// requirement's carve-out, the pane-scoped `@paw_role` option is still set.
/// It renders nothing by itself and is what the liveness probe classifies
/// panes by.
#[test]
fn opt_out_omits_every_affordance_and_title() {
    let session = TmuxSessionBuilder::new("opt-out")
        .add_pane(make_pane("feat/a", "/tmp/wt", "claude"))
        .add_pane(make_pane("feat/b", "/tmp/wt2", "gemini"))
        .border_affordances(false)
        .build()
        .unwrap();
    let cmds = session.command_strings();
    for (option, _value) in AFFORDANCE_OPTIONS {
        assert!(
            !cmds
                .iter()
                .any(|c| c.contains("set-option") && c.contains(option)),
            "opt-out must not emit set-option {option}; cmds:\n{cmds:#?}"
        );
    }
    assert!(
        !cmds
            .iter()
            .any(|c| c.contains("select-pane") && c.contains("-T")),
        "opt-out must not set any pane title; cmds:\n{cmds:#?}"
    );
    // `@paw_role` is NOT an affordance: it renders nothing on its own, and
    // the agent-pane liveness probe classifies panes by it, so it is set
    // whether or not the border strip is drawn.
    assert!(
        cmds.iter()
            .any(|c| c.contains("@paw_role") && c.ends_with("feat/a")),
        "opt-out must still set the @paw_role pane option; cmds:\n{cmds:#?}"
    );
    // The CLI still runs in each pane — opt-out only drops the styling.
    assert_eq!(
        commands_containing(&cmds, "send-keys").len(),
        2,
        "both panes still receive their CLI send-keys"
    );
}

/// Scenario: Unsupported option produces a stderr warning, and other
/// affordances still apply (graceful degradation on older tmux, design D4).
#[test]
fn soft_affordance_failure_warns_and_continues() {
    let session = TmuxSessionBuilder::new("degrade")
        .add_pane(make_pane("feat/a", "/tmp/wt", "claude"))
        .build()
        .unwrap();

    let mut ran: Vec<String> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    // Simulate a tmux that rejects only `pane-border-lines double`.
    let result = session.execute_with(
        |cmd| {
            let s = cmd.as_command_string();
            ran.push(s.clone());
            if s.contains("pane-border-lines double") {
                Err(PawError::TmuxError(
                    "unknown option: pane-border-lines".into(),
                ))
            } else {
                Ok(())
            }
        },
        |w| warnings.push(w),
    );

    assert!(result.is_ok(), "soft failure must not abort the build");
    assert!(
        warnings.iter().any(|w| w.contains("pane-border-lines")),
        "a warning naming the unsupported option must be emitted; warnings: {warnings:#?}"
    );
    // The other affordances (shipped since tmux 2.3) still ran.
    assert!(
        ran.iter().any(|c| c.contains("pane-active-border-style")),
        "active-border-style must still be applied after the double-line failure"
    );
    assert!(
        ran.iter().any(|c| c.contains("pane-border-status top")),
        "pane-border-status must still be applied after the double-line failure"
    );
}

/// `set-option -p` needs tmux 3.0, and the `@paw_role` set runs once per pane
/// on every launch, `git paw add` and recovery. On an older tmux it must fail
/// silently: the user configured nothing to warn about, cannot act on it, and
/// the liveness probe falls back to pane positions by itself. A warning there
/// would print a line per pane on every start and bury the ones that matter.
#[test]
fn paw_role_failure_is_silent_on_older_tmux() {
    let session = TmuxSessionBuilder::new("old-tmux")
        .add_pane(make_pane("feat/a", "/tmp/wt", "claude"))
        .add_pane(make_pane("feat/b", "/tmp/wt2", "claude"))
        .build()
        .unwrap();

    let mut warnings: Vec<String> = Vec::new();
    // Simulate a tmux that rejects only pane-scoped `set-option -p`.
    let result = session.execute_with(
        |cmd| {
            let s = cmd.as_command_string();
            if s.contains("set-option -p") {
                Err(PawError::TmuxError("unknown flag: -p".into()))
            } else {
                Ok(())
            }
        },
        |w| warnings.push(w),
    );

    assert!(result.is_ok(), "a failed @paw_role set must not abort");
    assert!(
        warnings.is_empty(),
        "the @paw_role set must fail silently; warnings: {warnings:#?}"
    );
}

/// The row-height `resize-pane` pass runs after the agent CLIs start, so a CLI
/// that exits together with its pane takes a resize target with it. That must
/// warn and let the launch go on, never abort it: the session is up, only the
/// row heights are off.
#[test]
fn row_resize_failure_warns_and_does_not_abort_the_launch() {
    let session = TmuxSessionBuilder::new("pane-gone")
        .add_pane(make_pane("feat/a", "/tmp/wt", "claude"))
        .build()
        .unwrap();
    assert!(
        session
            .command_strings()
            .iter()
            .any(|c| c.contains("resize-pane")),
        "the grid build carries a row-height resize pass"
    );

    let mut warnings: Vec<String> = Vec::new();
    // Simulate a pane that vanished after its CLI started.
    let result = session.execute_with(
        |cmd| {
            if cmd.as_command_string().contains("resize-pane") {
                Err(PawError::TmuxError("can't find pane: 0".into()))
            } else {
                Ok(())
            }
        },
        |w| warnings.push(w),
    );

    assert!(
        result.is_ok(),
        "a failed row resize must not abort the launch"
    );
    assert!(
        warnings.iter().any(|w| w.contains("resize-pane")),
        "the failed resize is reported; warnings: {warnings:#?}"
    );
}

/// A non-soft command failure aborts the build (the double-line tolerance is
/// scoped to the soft affordance commands, not every command).
#[test]
fn hard_command_failure_aborts() {
    let session = TmuxSessionBuilder::new("hard-fail")
        .add_pane(make_pane("feat/a", "/tmp/wt", "claude"))
        .build()
        .unwrap();
    let result = session.execute_with(
        |cmd| {
            if cmd.as_command_string().contains("new-session") {
                Err(PawError::TmuxError("server unreachable".into()))
            } else {
                Ok(())
            }
        },
        |_| {},
    );
    assert!(result.is_err(), "a hard command failure must propagate");
}

/// Scenarios "Dashboard pane title is dashboard" and "Agent pane title is
/// the branch id": pane 0 is titled `dashboard`, each agent its branch, and
/// the supervised builder also emits all five affordances.
#[test]
fn supervisor_session_titles_are_roles_and_emits_affordances() {
    let layout =
        crate::surface::supervisor_layout(2, true, &crate::surface::GridSettings::default())
            .expect("layout");
    let dashboard = make_pane("dashboard", "/repo", "git-paw __dashboard");
    let agent = make_pane("feat/foo", "/tmp/wt", "claude");
    let session =
        build_supervisor_session("sup", None, &dashboard, &[agent], layout, true, true, &[])
            .expect("session builds");
    let cmds = session.command_strings();

    // All five affordances present and scoped.
    for (option, value) in AFFORDANCE_OPTIONS {
        assert!(
            cmds.iter().any(|c| c.contains("set-option")
                && c.contains("-t paw-sup")
                && c.contains(option)
                && c.contains(value)),
            "supervisor session missing `set-option {option} {value}`; cmds:\n{cmds:#?}"
        );
    }

    let title_for = |target: &str| -> String {
        cmds.iter()
            .find(|c| c.contains("select-pane") && c.contains(target) && c.contains("-T"))
            .unwrap_or_else(|| panic!("no title set for {target}; cmds:\n{cmds:#?}"))
            .clone()
    };
    assert!(title_for(":0.0").ends_with("-T dashboard"), "pane 0 title");
    assert!(
        title_for(":0.1").ends_with("-T feat/foo"),
        "agent pane title"
    );
}

/// Asserts `cmds` set the shell-startup-prompt suppression on `new-session`
/// and in the session environment before the first pane-creating command,
/// since a pane takes the session environment when it is created.
fn assert_suppresses_startup_prompts(cmds: &[String]) {
    let new_session = cmds
        .iter()
        .find(|c| c.contains("new-session"))
        .unwrap_or_else(|| panic!("no new-session; cmds:\n{cmds:#?}"));
    let first_pane = cmds
        .iter()
        .position(|c| c.contains("split-window") || c.contains("new-window"))
        .unwrap_or_else(|| panic!("no split-window or new-window; cmds:\n{cmds:#?}"));
    for key in ["DISABLE_AUTO_UPDATE", "DISABLE_UPDATE_PROMPT"] {
        assert!(
            new_session.contains(&format!("-e {key}=true")),
            "new-session must set {key}; cmds:\n{cmds:#?}"
        );
        let env = cmds
            .iter()
            .position(|c| c.contains("set-environment") && c.ends_with(&format!(" {key} true")))
            .unwrap_or_else(|| panic!("session env must carry {key}; cmds:\n{cmds:#?}"));
        assert!(
            env < first_pane,
            "{key} must be set before the first pane is created; cmds:\n{cmds:#?}"
        );
    }
}

/// The bare (broker-off) build carries the same startup-prompt suppression as
/// the supervisor build, so its split panes and restarted pane 0 inherit it.
#[test]
fn bare_build_suppresses_startup_prompts() {
    let session = TmuxSessionBuilder::new("proj")
        .add_pane(make_pane("feat/a", "/tmp/wt-a", "claude"))
        .add_pane(make_pane("feat/b", "/tmp/wt-b", "claude"))
        .build()
        .expect("session builds");
    assert_suppresses_startup_prompts(&session.command_strings());
}

/// The agentless (broker-first, no dashboard) build carries the startup-prompt
/// suppression into the session environment, so the agents split off its
/// placeholder pane 0 inherit it.
#[test]
fn agentless_build_suppresses_startup_prompts() {
    let layout =
        crate::surface::supervisor_layout(2, false, &crate::surface::GridSettings::default())
            .expect("layout");
    let agents = [
        make_pane("feat/a", "/tmp/wt-a", "claude"),
        make_pane("feat/b", "/tmp/wt-b", "claude"),
    ];
    let mut cmds = build_agentless_session("paw-proj", "/repo", true, true, &[]).command_strings();
    cmds.extend(
        build_agent_grid_from_pane0_commands("paw-proj", &agents, layout, true).command_strings(),
    );
    assert_suppresses_startup_prompts(&cmds);
}

/// The agentless build's pane 0 runs a no-op directly at the repository root,
/// so no shell reads its rc in a pane the grid fill is about to kill.
#[test]
fn agentless_build_opens_pane_0_as_a_no_op_at_the_root() {
    let session = build_agentless_session("paw-proj", "/repo", false, false, &[]);
    let cmds = session.command_strings();
    let new_session = &cmds[0];
    assert!(
        new_session.starts_with("tmux new-session "),
        "first command opens the session: {new_session}"
    );
    assert!(
        new_session.contains(" -c /repo "),
        "pane 0 starts at the root: {new_session}"
    );
    assert!(
        new_session.ends_with(" sleep 2147483647"),
        "pane 0 runs the sleep no-op: {new_session}"
    );
}

/// The supervisor build suppresses shell startup prompts (so an oh-my-zsh-style update prompt can't eat the
/// launch keystroke) and clears the input line before each launch.
#[test]
fn supervisor_build_suppresses_startup_prompts_and_clears_input() {
    let layout =
        crate::surface::supervisor_layout(1, true, &crate::surface::GridSettings::default())
            .expect("layout");
    let dashboard = make_pane("dashboard", "/repo", "git-paw __dashboard");
    let agent = make_pane("feat/foo", "/tmp/wt", "claude");
    let session =
        build_supervisor_session("sup", None, &dashboard, &[agent], layout, true, true, &[])
            .expect("session builds");
    let cmds = session.command_strings();

    // Pane 0's shell gets the suppression env via `new-session -e`.
    assert!(
        cmds.iter()
            .any(|c| c.contains("new-session") && c.contains("DISABLE_AUTO_UPDATE=true")),
        "new-session must set DISABLE_AUTO_UPDATE for pane 0; cmds:\n{cmds:#?}"
    );
    // Later split panes inherit it via session environment.
    assert!(
        cmds.iter().any(|c| c.contains("set-environment")
            && c.contains("DISABLE_AUTO_UPDATE")
            && c.contains("true")),
        "session env must carry DISABLE_AUTO_UPDATE for split panes"
    );
    // A `C-u` clear precedes each pane's launch command.
    for (target, command) in [(":0.0", "git-paw __dashboard"), (":0.1", "claude")] {
        let clear_idx = cmds.iter().position(|c| {
            c.contains("send-keys") && c.contains(target) && c.trim_end().ends_with("C-u")
        });
        let launch_idx = cmds.iter().position(|c| {
            c.contains("send-keys")
                && c.contains(target)
                && c.contains(command)
                && c.contains("Enter")
        });
        let (clear_idx, launch_idx) = (
            clear_idx.unwrap_or_else(|| panic!("a C-u clear is sent to {target}")),
            launch_idx.unwrap_or_else(|| panic!("the launch command is sent to {target}")),
        );
        assert!(
            clear_idx < launch_idx,
            "the C-u clear must precede the launch command on {target}"
        );
    }
}

/// Scenarios "Every agent split names its own worktree" and "First agent's
/// CLI runs in its worktree": the dashboard is pane 0 via `new-session -c
/// <repo root>`, every agent — the first included — is born by a split that
/// carries its own worktree, each CLI goes to the index its split produced,
/// and no `swap-pane` is emitted.
#[test]
fn supervisor_build_spawns_every_agent_in_its_own_worktree_without_a_swap() {
    let layout =
        crate::surface::supervisor_layout(2, true, &crate::surface::GridSettings::default())
            .expect("layout");
    let dashboard = make_pane("dashboard", "/repo", "git-paw __dashboard");
    let a0 = make_pane("feat/foo", "/tmp/wt-foo", "claude");
    let a1 = make_pane("feat/bar", "/tmp/wt-bar", "claude");
    let session =
        build_supervisor_session("sup", None, &dashboard, &[a0, a1], layout, true, true, &[])
            .expect("session builds");
    let cmds = session.command_strings();

    let new_session = cmds
        .iter()
        .find(|c| c.contains("new-session"))
        .expect("new-session");
    assert!(
        new_session.ends_with("-c /repo"),
        "the dashboard pane is born at the repo root; got: {new_session}"
    );
    assert!(
        !cmds.iter().any(|c| c.contains("swap-pane")),
        "no swap-pane may be emitted; cmds:\n{cmds:#?}"
    );

    let splits: Vec<&String> = cmds.iter().filter(|c| c.contains("split-window")).collect();
    assert_eq!(splits.len(), 2, "one split per agent; got {splits:#?}");
    assert!(
        splits[0].contains("-v")
            && splits[0].contains("-t paw-sup:0.0")
            && splits[0].ends_with("-c /tmp/wt-foo"),
        "the first agent splits off the dashboard in its own worktree; got: {}",
        splits[0]
    );
    assert!(
        splits[1].contains("-h")
            && splits[1].contains("-t paw-sup:0.1")
            && splits[1].ends_with("-c /tmp/wt-bar"),
        "the second agent splits off the first in its own worktree; got: {}",
        splits[1]
    );
    assert!(
        !cmds.iter().any(|c| c.contains("cd /tmp/wt")),
        "no `cd <worktree> &&` launch chain"
    );
    for (target, title) in [(":0.1", "feat/foo"), (":0.2", "feat/bar")] {
        assert!(
            cmds.iter()
                .any(|c| c.contains("send-keys") && c.contains(target) && c.contains("claude")),
            "{title}'s CLI goes to {target}; cmds:\n{cmds:#?}"
        );
    }
    assert!(
        !cmds
            .iter()
            .any(|c| c.contains("send-keys") && c.contains(":0.0") && c.contains("claude")),
        "no agent CLI is launched in the repo-root dashboard pane"
    );
}

/// Scenario: opt-out applies to the supervisor builder too — no affordance
/// set-options and no `select-pane -T` titles, but the `@paw_role` options
/// the liveness probe reads are still set.
///
/// The supervisor-builder half of spec scenario "Explicit false skips all
/// affordances" (`supervisor-launch` / *`border_affordances` config field*).
#[test]
fn supervisor_session_opt_out_omits_affordances() {
    let layout =
        crate::surface::supervisor_layout(1, true, &crate::surface::GridSettings::default())
            .expect("layout");
    let dashboard = make_pane("dashboard", "/repo", "git-paw __dashboard");
    let agent = make_pane("feat/foo", "/tmp/wt", "claude");
    let session = build_supervisor_session(
        "sup-off",
        None,
        &dashboard,
        &[agent],
        layout,
        true,
        false,
        &[],
    )
    .expect("session builds");
    let cmds = session.command_strings();
    for (option, _value) in AFFORDANCE_OPTIONS {
        assert!(
            !cmds
                .iter()
                .any(|c| c.contains("set-option") && c.contains(option)),
            "opt-out supervisor session must not emit set-option {option}"
        );
    }
    assert!(
        !cmds
            .iter()
            .any(|c| c.contains("select-pane") && c.contains("-T")),
        "opt-out supervisor session must not set pane titles"
    );
    // The roles the liveness probe reads survive the opt-out.
    for role in ["dashboard", "feat/foo"] {
        assert!(
            cmds.iter()
                .any(|c| c.contains("@paw_role") && c.ends_with(role)),
            "opt-out supervisor session must still set @paw_role {role}; cmds:\n{cmds:#?}"
        );
    }
}

// -----------------------------------------------------------------------
// AC: Mouse mode (per-session, configurable, default on)
// Dry-run contract: users see mouse config in --dry-run output.
// Actual tmux behavior verified by e2e test tmux_mouse_mode_enabled_by_default.
// -----------------------------------------------------------------------

#[test]
fn mouse_mode_enabled_by_default() {
    let session = TmuxSessionBuilder::new("proj")
        .add_pane(make_pane("main", "/tmp/wt", "claude"))
        .build()
        .unwrap();

    let cmds = session.command_strings();
    assert!(
        cmds.iter().any(|c| c.contains("mouse on")),
        "mouse should be enabled by default"
    );
}

#[test]
fn mouse_mode_can_be_disabled() {
    let session = TmuxSessionBuilder::new("proj")
        .add_pane(make_pane("main", "/tmp/wt", "claude"))
        .mouse_mode(false)
        .build()
        .unwrap();

    let cmds = session.command_strings();
    assert!(
        !cmds.iter().any(|c| c.contains("mouse on")),
        "no mouse-on command should be emitted when disabled"
    );
}

// -----------------------------------------------------------------------
// AC: Session liveness and collision handling
// Behavioral: tests against a real tmux server — verifies observable
// outcomes (session exists, session is killed, names are unique).
// -----------------------------------------------------------------------

/// Helper to create a detached tmux session for testing.
fn create_test_session(name: &str) {
    crate::test_support::assert_isolated();
    let output = std::process::Command::new("tmux")
        .args(["new-session", "-d", "-s", name, "-x", "200", "-y", "50"])
        .output()
        .expect("create tmux session");
    assert!(
        output.status.success(),
        "failed to create test session '{name}'"
    );
}

/// Helper to kill a tmux session, ignoring errors.
fn cleanup_session(name: &str) {
    let _ = kill_session(name);
}

#[test]
#[serial_test::serial]
fn is_session_alive_returns_false_for_nonexistent() {
    let alive = is_session_alive("paw-definitely-does-not-exist-12345").unwrap();
    assert!(!alive);
}

#[test]
#[serial_test::serial]
fn session_lifecycle_create_check_kill() {
    let name = "paw-unit-test-lifecycle";
    cleanup_session(name);

    create_test_session(name);
    assert!(is_session_alive(name).unwrap());

    kill_session(name).unwrap();
    assert!(!is_session_alive(name).unwrap());
}

// -----------------------------------------------------------------------
// session-bugfixes Bug 2 — SessionLiveness probe (tasks 3.1–3.3)
// -----------------------------------------------------------------------

#[test]
fn classify_liveness_maps_each_branch() {
    // tmux ran and the session exists.
    assert_eq!(classify_liveness(true, true), SessionLiveness::Alive);
    // tmux ran and the session is gone.
    assert_eq!(classify_liveness(true, false), SessionLiveness::Stale);
    // tmux could not be spawned at all (binary missing) — inconclusive.
    assert_eq!(
        classify_liveness(false, false),
        SessionLiveness::Indeterminate
    );
    assert_eq!(
        classify_liveness(false, true),
        SessionLiveness::Indeterminate
    );
}

#[test]
#[serial_test::serial]
fn session_liveness_reports_stale_for_nonexistent() {
    assert_eq!(
        session_liveness("paw-definitely-does-not-exist-98765"),
        SessionLiveness::Stale
    );
}

#[test]
#[serial_test::serial]
fn session_liveness_reports_alive_then_stale_across_lifecycle() {
    let name = "paw-unit-test-liveness-probe";
    cleanup_session(name);

    create_test_session(name);
    assert_eq!(session_liveness(name), SessionLiveness::Alive);

    kill_session(name).unwrap();
    assert_eq!(session_liveness(name), SessionLiveness::Stale);
}

#[test]
#[serial_test::serial]
fn resolve_session_name_returns_base_when_no_collision() {
    let name = resolve_session_name("unit-test-no-collision-xyz").unwrap();
    assert_eq!(name, "paw-unit-test-no-collision-xyz");
}

#[test]
#[serial_test::serial]
fn resolve_session_name_appends_suffix_on_collision() {
    let base_name = "paw-unit-test-collision";
    cleanup_session(base_name);
    cleanup_session(&format!("{base_name}-2"));

    create_test_session(base_name);

    let resolved = resolve_session_name("unit-test-collision").unwrap();
    assert_eq!(resolved, format!("{base_name}-2"));

    cleanup_session(base_name);
}

// -----------------------------------------------------------------------
// AC: pipe-pane logging integration
// Dry-run contract: verifies the pipe-pane command is queued correctly.
// -----------------------------------------------------------------------

#[test]
fn pipe_pane_queues_correct_command() {
    let mut session = TmuxSessionBuilder::new("proj")
        .add_pane(make_pane("feat/auth", "/tmp/wt1", "claude"))
        .build()
        .unwrap();

    let log_path = std::path::PathBuf::from("/repo/.git-paw/logs/paw-proj/feat--auth.cast");
    session.pipe_pane("paw-proj:0.0", Path::new(EXE), &log_path);

    let cmds = session.command_strings();
    let pipe_cmds: Vec<&String> = cmds.iter().filter(|c| c.contains("pipe-pane")).collect();
    assert_eq!(pipe_cmds.len(), 1);
    assert_eq!(
        *pipe_cmds[0],
        "tmux pipe-pane -o -t paw-proj:0.0 '/opt/bin/git-paw' __record \
         '/repo/.git-paw/logs/paw-proj/feat--auth.cast' --cols #{pane_width} --rows #{pane_height}"
    );
}

// --- Gap #10: pipe-pane conditional on logging ---

#[test]
fn session_without_pipe_pane_has_no_pipe_pane_commands() {
    let session = TmuxSessionBuilder::new("proj")
        .add_pane(make_pane("main", "/tmp/wt", "claude"))
        .build()
        .unwrap();

    let cmds = session.command_strings();
    assert!(
        !cmds.iter().any(|c| c.contains("pipe-pane")),
        "session built without pipe_pane calls should have no pipe-pane commands"
    );
}

#[test]
fn session_with_pipe_pane_differs_from_without() {
    let session_without = TmuxSessionBuilder::new("proj")
        .add_pane(make_pane("main", "/tmp/wt", "claude"))
        .build()
        .unwrap();
    let cmds_without = session_without.command_strings();

    let mut session_with = TmuxSessionBuilder::new("proj")
        .add_pane(make_pane("main", "/tmp/wt", "claude"))
        .build()
        .unwrap();
    let log_path = std::path::PathBuf::from("/repo/.git-paw/logs/paw-proj/main.cast");
    session_with.pipe_pane("paw-proj:0.0", Path::new(EXE), &log_path);
    let cmds_with = session_with.command_strings();

    assert_ne!(
        cmds_without, cmds_with,
        "command lists should differ when pipe-pane is added"
    );
    assert!(
        cmds_with.iter().any(|c| c.contains("pipe-pane")),
        "session with pipe_pane should contain pipe-pane command"
    );
}

// --- Gap #11: pipe-pane ordering ---

#[test]
fn pipe_pane_appears_after_send_keys_for_pane() {
    let mut session = TmuxSessionBuilder::new("proj")
        .add_pane(make_pane("feat/auth", "/tmp/wt1", "claude"))
        .add_pane(make_pane("feat/api", "/tmp/wt2", "codex"))
        .build()
        .unwrap();

    let log0 = std::path::PathBuf::from("/repo/logs/feat--auth.cast");
    let log1 = std::path::PathBuf::from("/repo/logs/feat--api.cast");
    session.pipe_pane("paw-proj:0.0", Path::new(EXE), &log0);
    session.pipe_pane("paw-proj:0.1", Path::new(EXE), &log1);

    let cmds = session.command_strings();

    // Find the last send-keys index and first pipe-pane index
    let last_send_keys = cmds
        .iter()
        .rposition(|c| c.contains("send-keys"))
        .expect("should have send-keys");
    let first_pipe_pane = cmds
        .iter()
        .position(|c| c.contains("pipe-pane"))
        .expect("should have pipe-pane");

    assert!(
        first_pipe_pane > last_send_keys,
        "pipe-pane commands (index {first_pipe_pane}) should appear after \
             all send-keys commands (last at index {last_send_keys})"
    );
}

#[test]
fn pipe_pane_appears_in_dry_run_output() {
    let mut session = TmuxSessionBuilder::new("proj")
        .add_pane(make_pane("main", "/tmp/wt", "claude"))
        .build()
        .unwrap();

    let log_path = std::path::PathBuf::from("/repo/.git-paw/logs/paw-proj/main.cast");
    session.pipe_pane("paw-proj:0.0", Path::new(EXE), &log_path);

    let cmds = session.command_strings();
    assert!(
        cmds.iter().any(|c| c.starts_with("tmux pipe-pane")),
        "dry-run output should include pipe-pane command"
    );
}

// -----------------------------------------------------------------------
// AC: set_environment emits correct commands
// -----------------------------------------------------------------------

#[test]
fn set_environment_emits_correct_tmux_command() {
    let session = TmuxSessionBuilder::new("proj")
        .add_pane(make_pane("main", "/tmp/wt", "claude"))
        .set_environment("GIT_PAW_BROKER_URL", "http://127.0.0.1:9119")
        .build()
        .unwrap();

    let cmds = session.command_strings();
    let env_cmds: Vec<_> = commands_containing(&cmds, "set-environment")
        .into_iter()
        .filter(|c| !c.contains(" -r GIT_PAW_ACTOR") && !c.contains(" DISABLE_"))
        .collect();
    assert_eq!(env_cmds.len(), 1, "should have exactly one set-environment");
    assert!(
        env_cmds[0]
            .contains("set-environment -t paw-proj GIT_PAW_BROKER_URL http://127.0.0.1:9119"),
        "set-environment command should contain key and value, got: {}",
        env_cmds[0]
    );
}

#[test]
fn set_environment_appears_before_send_keys() {
    let session = TmuxSessionBuilder::new("proj")
        .add_pane(make_pane("feat/a", "/tmp/a", "claude"))
        .add_pane(make_pane("feat/b", "/tmp/b", "codex"))
        .set_environment("GIT_PAW_BROKER_URL", "http://127.0.0.1:9119")
        .build()
        .unwrap();

    let cmds = session.command_strings();
    let first_env = cmds
        .iter()
        .position(|c| c.contains("set-environment") && c.contains("GIT_PAW_BROKER_URL"))
        .expect("should have set-environment");
    let first_send = cmds
        .iter()
        .position(|c| c.contains("send-keys"))
        .expect("should have send-keys");

    assert!(
        first_env < first_send,
        "set-environment (index {first_env}) should appear before first send-keys (index {first_send})"
    );
}

#[test]
fn multiple_env_vars_both_appear() {
    let session = TmuxSessionBuilder::new("proj")
        .add_pane(make_pane("main", "/tmp/wt", "claude"))
        .set_environment("A", "1")
        .set_environment("B", "2")
        .build()
        .unwrap();

    let cmds = session.command_strings();
    let env_cmds: Vec<_> = commands_containing(&cmds, "set-environment")
        .into_iter()
        .filter(|c| !c.contains(" -r GIT_PAW_ACTOR") && !c.contains(" DISABLE_"))
        .collect();
    assert_eq!(
        env_cmds.len(),
        2,
        "should have two set-environment commands"
    );
    assert!(env_cmds[0].contains("A 1"));
    assert!(env_cmds[1].contains("B 2"));
}

#[test]
fn set_environment_in_dry_run_output() {
    let session = TmuxSessionBuilder::new("proj")
        .add_pane(make_pane("main", "/tmp/wt", "claude"))
        .set_environment("MY_VAR", "my_val")
        .build()
        .unwrap();

    let cmds = session.command_strings();
    assert!(
        cmds.iter()
            .any(|c| c.starts_with("tmux set-environment") && c.contains("MY_VAR my_val")),
        "dry-run output should include set-environment command"
    );
}

// -----------------------------------------------------------------------
// AC: `tmux-orchestration` — "Every pane-less session uses the agent grid".
// The bare builder emits the same grid `build_supervisor_session` does, so
// `add` / `remove` can re-tile it. The whole-window `select-layout tiled` and
// `main-horizontal` layouts are gone: neither can be extended incrementally,
// and `select-layout` reorders pane indices unpredictably.
// -----------------------------------------------------------------------

/// The agent pane indices a built session's `send-keys <cli>` commands target,
/// in emission order — the grid's row-major agent order.
fn agent_pane_indices(cmds: &[String], cli: &str) -> Vec<usize> {
    cmds.iter()
        .filter(|c| c.contains("send-keys") && c.ends_with(&format!("{cli} Enter")))
        .filter_map(|c| {
            let target = c.split_whitespace().nth(3)?;
            target.rsplit('.').next()?.parse().ok()
        })
        .collect()
}

/// Every agent split after the first one must target the immediately
/// preceding pane: tmux inserts a split's new pane right after its target in
/// the pane list, so a split off any earlier pane lands mid-list and shifts
/// every later pane's index (GP-81). Returns the `(target, new_pane)` pairs
/// that break the rule.
fn splits_off_a_non_preceding_pane(cmds: &[String], first_agent: usize) -> Vec<(usize, usize)> {
    let mut next_pane = first_agent + 1;
    let mut bad = Vec::new();
    for c in cmds.iter().filter(|c| c.contains("split-window")) {
        let target: usize = c
            .split_whitespace()
            .skip_while(|w| *w != "-t")
            .nth(1)
            .and_then(|t| t.rsplit('.').next())
            .and_then(|i| i.parse().ok())
            .expect("every split names a pane target");
        // The dashboard's own split (off pane 0, creating the first agent at
        // pane 1) is the one split that precedes the agent grid.
        if first_agent == 1 && target == 0 && next_pane == 2 && c.contains(" -l ") {
            continue;
        }
        if target + 1 != next_pane {
            bad.push((target, next_pane));
        }
        next_pane += 1;
    }
    bad
}

/// Scenario "Broker-less start uses the full height" — with no dashboard the
/// agents start at pane 0 and the rows share the whole window.
#[test]
fn a_bare_session_without_a_dashboard_puts_agents_from_pane_zero() {
    let mut builder = TmuxSessionBuilder::new("proj");
    for i in 0..6 {
        builder = builder.add_pane(make_pane(
            &format!("feat/{i}"),
            &format!("/tmp/{i}"),
            "claude",
        ));
    }
    let cmds = builder.build().unwrap().command_strings();

    assert_eq!(
        agent_pane_indices(&cmds, "claude"),
        vec![0, 1, 2, 3, 4, 5],
        "agents occupy panes 0-5 in row-major order, got: {cmds:#?}"
    );
    // Panes 0-4 are the first row (horizontal splits off their predecessor);
    // pane 5 starts the second row: a full-width vertical split off pane 4,
    // the last pane, so it lands at index 5 (GP-81).
    assert_eq!(
        cmds.iter()
            .filter(|c| c.contains("split-window -h"))
            .count(),
        4,
        "four horizontal splits fill the first row of five"
    );
    assert!(
        cmds.iter()
            .any(|c| c.contains("split-window -v -f -t paw-proj:0.4 -c /tmp/5")),
        "the sixth agent starts a full-width row off pane 4, got: {cmds:#?}"
    );
    assert_eq!(
        splits_off_a_non_preceding_pane(&cmds, 0),
        vec![],
        "every split must target the preceding pane, got: {cmds:#?}"
    );
    // The two rows share the full height: 50% each, and no top row is sized.
    assert!(
        cmds.iter()
            .any(|c| c == "tmux resize-pane -t paw-proj:0.0 -y 50%"),
        "first agent row takes half the window, got: {cmds:#?}"
    );
    assert!(
        cmds.iter()
            .any(|c| c == "tmux resize-pane -t paw-proj:0.5 -y 50%"),
        "second agent row takes the other half, got: {cmds:#?}"
    );
}

/// Scenario "Bare start builds the grid" — the dashboard is the full-width top
/// row at pane 0 and seven agents fill panes 1-5 then 6-7. The live proof
/// that each pane index really holds its agent's worktree is
/// `tests/add_remove_e2e.rs` (`a_seven_agent_bare_start_puts_every_agent_in_its_own_pane`);
/// this pins the command shape that gives it.
#[test]
fn a_bare_session_with_a_dashboard_builds_the_grid_below_it() {
    let mut builder = TmuxSessionBuilder::new("proj").dashboard(make_pane(
        "dashboard",
        "/tmp/repo",
        "git-paw __dashboard",
    ));
    for i in 0..7 {
        builder = builder.add_pane(make_pane(
            &format!("feat/{i}"),
            &format!("/tmp/{i}"),
            "claude",
        ));
    }
    let cmds = builder.build().unwrap().command_strings();

    assert_eq!(
        agent_pane_indices(&cmds, "claude"),
        vec![1, 2, 3, 4, 5, 6, 7],
        "agents occupy panes 1-7 below the dashboard, got: {cmds:#?}"
    );
    assert!(
        cmds.iter()
            .any(|c| c.contains("split-window -v -t paw-proj:0.0 -l 50% -c /tmp/0")),
        "the agent area is split off the dashboard at 50%, got: {cmds:#?}"
    );
    assert!(
        cmds.iter()
            .any(|c| c.contains("split-window -v -f -t paw-proj:0.5 -c /tmp/5")),
        "the sixth agent starts a full-width second row off pane 5, got: {cmds:#?}"
    );
    assert_eq!(
        splits_off_a_non_preceding_pane(&cmds, 1),
        vec![],
        "every agent split must target the preceding pane, got: {cmds:#?}"
    );
    assert!(
        cmds.iter()
            .any(|c| c == "tmux resize-pane -t paw-proj:0.0 -y 50%"),
        "the dashboard keeps the full-width top half, got: {cmds:#?}"
    );
    assert!(
        cmds.iter()
            .any(|c| c == "tmux resize-pane -t paw-proj:0.1 -y 25%"),
        "each of the two agent rows takes a quarter, got: {cmds:#?}"
    );
}

/// Scenario "Spec-driven start builds the grid" — three agents are one
/// equal-width row under the dashboard. (Spec-driven `start` builds through
/// the same `TmuxSessionBuilder`, so this is that path's geometry.)
#[test]
fn three_agents_under_a_dashboard_are_a_single_row() {
    let session = TmuxSessionBuilder::new("proj")
        .dashboard(make_pane("dashboard", "/tmp/repo", "git-paw __dashboard"))
        .add_pane(make_pane("feat/a", "/tmp/a", "claude"))
        .add_pane(make_pane("feat/b", "/tmp/b", "claude"))
        .add_pane(make_pane("feat/c", "/tmp/c", "claude"))
        .build()
        .unwrap();
    let cmds = session.command_strings();

    assert_eq!(agent_pane_indices(&cmds, "claude"), vec![1, 2, 3]);
    assert_eq!(
        cmds.iter()
            .filter(|c| c.contains("split-window -v"))
            .count(),
        1,
        "only the agent area is split off vertically — one row, got: {cmds:#?}"
    );
    assert!(
        cmds.iter()
            .any(|c| c == "tmux resize-pane -t paw-proj:0.1 -y 50%"),
        "the single agent row takes the half the dashboard leaves, got: {cmds:#?}"
    );
}

/// The top row comes from `TmuxSessionBuilder::dashboard` alone, never from a
/// branch name: a coding agent whose branch is literally `dashboard`, added as
/// an ordinary pane, is an agent at pane 0 of a grid with no top row.
#[test]
fn an_agent_branch_named_dashboard_is_not_a_top_row() {
    let cmds = TmuxSessionBuilder::new("proj")
        .add_pane(make_pane("dashboard", "/tmp/dash-agent", "claude"))
        .add_pane(make_pane("feat/b", "/tmp/b", "claude"))
        .build()
        .unwrap()
        .command_strings();

    assert_eq!(
        agent_pane_indices(&cmds, "claude"),
        vec![0, 1],
        "both agents run from pane 0 with no top row, got: {cmds:#?}"
    );
    assert!(
        !cmds.iter().any(|c| c.contains("split-window -v")),
        "no top row is split off, got: {cmds:#?}"
    );
    assert!(
        !cmds
            .iter()
            .any(|c| c.contains("resize-pane -t paw-proj:0.0 -y 50%")),
        "pane 0 is not sized as a top row, got: {cmds:#?}"
    );
}

/// The whole-window layouts are not emitted on any bare build — they are what
/// made a bare session un-re-tilable.
#[test]
fn the_bare_builder_never_emits_a_whole_window_layout() {
    for (with_dashboard, panes) in [
        (false, vec![make_pane("main", "/tmp/wt", "claude")]),
        (
            false,
            vec![
                make_pane("feat/a", "/tmp/a", "claude"),
                make_pane("feat/b", "/tmp/b", "codex"),
            ],
        ),
        (
            true,
            vec![
                make_pane("feat/a", "/tmp/a", "claude"),
                make_pane("feat/b", "/tmp/b", "codex"),
            ],
        ),
    ] {
        let mut builder = TmuxSessionBuilder::new("proj");
        if with_dashboard {
            builder = builder.dashboard(make_pane("dashboard", "/tmp/repo", "git-paw __dashboard"));
        }
        for pane in panes {
            builder = builder.add_pane(pane);
        }
        let cmds = builder.build().unwrap().command_strings();
        assert!(
            !cmds.iter().any(|c| c.contains("select-layout")),
            "no select-layout should be emitted, got: {cmds:#?}"
        );
        assert!(
            !cmds.iter().any(|c| c.contains("main-horizontal")),
            "no main-horizontal should be emitted, got: {cmds:#?}"
        );
    }
}

/// A single-pane session is a one-agent grid: nothing to split, nothing to
/// re-tile, and — unlike the layout it replaces — no whole-window
/// `select-layout tiled` to scramble the pane index.
#[test]
fn a_single_pane_session_is_a_bare_one_agent_grid() {
    let session = TmuxSessionBuilder::new("proj")
        .add_pane(make_pane("main", "/tmp/wt", "claude"))
        .build()
        .unwrap();
    let cmds = session.command_strings();

    assert!(
        !cmds.iter().any(|c| c.contains("split-window")),
        "a lone agent needs no split, got: {cmds:#?}"
    );
    assert!(
        !cmds.iter().any(|c| c.contains("select-layout")),
        "the lone agent's pane index must not be re-ordered, got: {cmds:#?}"
    );
    // Its one row takes the whole window — there is no top row to leave room
    // for.
    assert_eq!(
        cmds.iter()
            .filter(|c| c.contains("resize-pane"))
            .collect::<Vec<_>>(),
        vec!["tmux resize-pane -t paw-proj:0.0 -y 100%"],
        "the lone agent row fills the window, got: {cmds:#?}"
    );
    assert_eq!(agent_pane_indices(&cmds, "claude"), vec![0]);
}

/// The builder does not check the agent cap: the launching command does,
/// before any worktree exists, and recovery rebuilds a recorded session past
/// a since-lowered cap ("Recovery ignores a lowered cap"). So a plan above the
/// default cap still builds one row per five agents.
#[test]
fn the_bare_builder_builds_past_the_default_cap() {
    let count = git_paw_surface_max_agents() + 1;
    let mut builder = TmuxSessionBuilder::new("proj");
    for i in 0..count {
        builder = builder.add_pane(make_pane(
            &format!("feat/{i}"),
            &format!("/tmp/{i}"),
            "claude",
        ));
    }
    let cmds = builder
        .build()
        .expect("the builder leaves the cap to the command")
        .command_strings();
    assert_eq!(
        agent_pane_indices(&cmds, "claude"),
        (0..count).collect::<Vec<_>>(),
        "every agent gets its row-major pane"
    );
}

fn git_paw_surface_max_agents() -> usize {
    crate::surface::DEFAULT_MAX_AGENTS
}

// -----------------------------------------------------------------------
// AC: detach_client + kill_pane behave idempotently
// -----------------------------------------------------------------------

/// Helper that yields a unique detached test session name and cleans it
/// up on drop. Used to keep pause-related tmux tests hermetic.
struct PausePaneSession {
    name: String,
}

impl PausePaneSession {
    fn new(label: &str) -> Self {
        crate::test_support::assert_isolated();
        let pid = std::process::id();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let name = format!("paw-pause-test-{label}-{pid}-{nanos}");
        let output = std::process::Command::new("tmux")
            .args(["new-session", "-d", "-s", &name, "-x", "200", "-y", "50"])
            .output()
            .expect("create tmux test session");
        assert!(
            output.status.success(),
            "failed to create test session '{name}'"
        );
        Self { name }
    }
}

impl Drop for PausePaneSession {
    fn drop(&mut self) {
        let _ = kill_session(&self.name);
    }
}

#[test]
#[serial_test::serial]
fn detach_client_succeeds_on_attached_session() {
    // No client is actually attached in headless test, but a detached
    // session under tmux server is the closest the unit layer can get
    // without a pty; the public contract is "exit Ok" either way.
    let session = PausePaneSession::new("detach-attached");
    detach_client(&session.name).expect("detach should succeed");
    assert!(is_session_alive(&session.name).unwrap());
}

#[test]
#[serial_test::serial]
fn detach_client_is_noop_with_no_clients() {
    let session = PausePaneSession::new("detach-noop");
    // First call: no clients attached.
    detach_client(&session.name).expect("first detach should succeed");
    // Second call: also no clients (still alive).
    detach_client(&session.name).expect("second detach should succeed");
    assert!(is_session_alive(&session.name).unwrap());
}

/// Spec-aligned alias of `detach_client_is_noop_with_no_clients`
/// (task 9.11). A detached test session has no client attached;
/// `detach_client` must still return Ok(()).
#[test]
#[serial_test::serial]
fn detach_client_noop_when_no_clients_attached() {
    let session = PausePaneSession::new("detach-9-11");
    detach_client(&session.name).expect("detach with no clients should be Ok");
    assert!(is_session_alive(&session.name).unwrap());
}

#[test]
#[serial_test::serial]
fn kill_pane_removes_pane() {
    let session = PausePaneSession::new("killpane");
    // Add a second pane so the kill doesn't take down the whole session.
    let _ = std::process::Command::new("tmux")
        .args(["split-window", "-t", &session.name])
        .output();
    let pane_count_before = std::process::Command::new("tmux")
        .args(["list-panes", "-t", &session.name, "-F", "#{pane_index}"])
        .output()
        .map_or(0, |o| String::from_utf8_lossy(&o.stdout).lines().count());
    assert_eq!(pane_count_before, 2, "should have 2 panes before kill");

    kill_pane(&session.name, 1).expect("kill_pane should succeed");

    let pane_count_after = std::process::Command::new("tmux")
        .args(["list-panes", "-t", &session.name, "-F", "#{pane_index}"])
        .output()
        .map_or(0, |o| String::from_utf8_lossy(&o.stdout).lines().count());
    assert_eq!(pane_count_after, 1, "should have 1 pane after kill");
}

#[test]
#[serial_test::serial]
fn kill_pane_is_noop_for_missing_pane() {
    let session = PausePaneSession::new("killpane-missing");
    // Pane index 99 does not exist — should not error.
    kill_pane(&session.name, 99).expect("kill missing pane should be ok");
    assert!(is_session_alive(&session.name).unwrap());
}

#[test]
#[serial_test::serial]
fn built_session_can_be_executed_and_killed() {
    crate::test_support::assert_isolated();
    let project = "unit-test-execute";
    let session_name = format!("paw-{project}");
    cleanup_session(&session_name);

    let session = TmuxSessionBuilder::new(project)
        .add_pane(make_pane("main", "/tmp", "echo hello"))
        .build()
        .unwrap();

    session.execute().unwrap();
    assert!(is_session_alive(&session_name).unwrap());

    kill_session(&session_name).unwrap();
    assert!(!is_session_alive(&session_name).unwrap());
}

// -----------------------------------------------------------------------
// AC: Supervisor-mode initial prompt is injected as a paste + two Enters
// Behavioral: callers iterate the argv pair and run each as a separate
// `tmux send-keys` invocation. The pair shape is the public contract.
// -----------------------------------------------------------------------

#[test]
fn supervisor_submit_argv_pair_has_two_invocations() {
    let (first, second) = build_supervisor_submit_argv_pair("paw-proj", 3, "do the thing");
    // Both invocations are non-empty argv vectors.
    assert!(!first.is_empty(), "first send-keys argv must be non-empty");
    assert!(
        !second.is_empty(),
        "second send-keys argv must be non-empty"
    );
}

#[test]
fn supervisor_submit_first_invocation_sends_prompt_and_enter() {
    let (first, _second) = build_supervisor_submit_argv_pair("paw-proj", 3, "do the thing");
    assert_eq!(first[0], "send-keys");
    assert_eq!(first[1], "-t");
    assert_eq!(first[2], "paw-proj:0.3");
    assert_eq!(first[3], "do the thing");
    assert_eq!(first[4], "Enter");
}

#[test]
fn supervisor_submit_second_invocation_is_enter_only() {
    let (_first, second) = build_supervisor_submit_argv_pair("paw-proj", 3, "do the thing");
    assert_eq!(second[0], "send-keys");
    assert_eq!(second[1], "-t");
    assert_eq!(second[2], "paw-proj:0.3");
    assert_eq!(second[3], "Enter");
    assert_eq!(
        second.len(),
        4,
        "second invocation should be send-keys -t <target> Enter (no prompt)"
    );
}

#[test]
fn supervisor_submit_targets_same_pane_in_both_invocations() {
    let (first, second) = build_supervisor_submit_argv_pair("paw-proj", 7, "prompt");
    // The target (third positional arg after `send-keys -t`) must match
    // so the second Enter lands in the same pane the prompt was sent to.
    assert_eq!(first[2], second[2]);
    assert_eq!(first[2], "paw-proj:0.7");
}

#[test]
fn supervisor_submit_argv_pair_preserves_prompt_with_newlines_and_quotes() {
    let prompt = "line1\nline2 with \"quoted\" text";
    let (first, _second) = build_supervisor_submit_argv_pair("paw-proj", 1, prompt);
    // The prompt is passed verbatim as its own argv element; tmux's
    // send-keys treats it as literal text. No shell escaping needed.
    assert_eq!(first[3], prompt);
}

// Maps to scenario `Launch flow sends exactly one Enter per pane`
// (supervised-launch invariant) from prompt-submit-fix. The
// `submit_prompt_to_pane` helper in commands/launch.rs sends prompt + one Enter
// per pane and is shaped identically to the FIRST argv returned by
// `build_supervisor_submit_argv_pair`. We count Enter tokens across
// the first-argv portion of N=3 invocations to lock in the
// single-Enter-per-pane invariant. (test-coverage-v0-5-0 task 3.1)
#[test]
fn cmd_supervisor_inject_argv_has_single_enter_per_pane() {
    let panes: Vec<(usize, &str)> = vec![(2, "p2"), (3, "p3"), (4, "p4")];

    let mut total_enters = 0;
    for (pane_idx, prompt) in &panes {
        let (first, _second) = build_supervisor_submit_argv_pair("paw-proj", *pane_idx, prompt);
        let enter_positions: Vec<usize> = first
            .iter()
            .enumerate()
            .filter(|(_, tok)| tok.as_str() == "Enter")
            .map(|(i, _)| i)
            .collect();
        assert_eq!(
            enter_positions.len(),
            1,
            "each per-pane invocation must send exactly one Enter; got argv: {first:?}"
        );
        let enter_pos = enter_positions[0];
        assert!(
            enter_pos > 0,
            "Enter token must follow a prompt-string argument; got argv: {first:?}"
        );
        assert_eq!(
            first[enter_pos - 1].as_str(),
            *prompt,
            "Enter token must directly follow the prompt argument; got argv: {first:?}"
        );
        total_enters += enter_positions.len();
    }
    assert_eq!(
        total_enters, 3,
        "for N=3 panes the launch flow must send exactly N=3 Enters"
    );
}

// -----------------------------------------------------------------------
// build_supervisor_session — layout-shape contract (tasks 9.1–9.7)
//
// Behavioral: we inspect the emitted command strings to verify the layout
// shape. The exact tmux side effects are integration-tested elsewhere;
// here we lock in the deterministic command sequence the supervised pane
// assumptions depend on (dashboard=0, agents=1+).
// -----------------------------------------------------------------------

fn make_layout_panes(n: usize) -> (PaneSpec, Vec<PaneSpec>) {
    let dashboard = make_pane("dashboard", "/repo", "git-paw __dashboard");
    let agents = (0..n)
        .map(|i| make_pane(&format!("feat/b{i}"), &format!("/tmp/wt{i}"), "claude"))
        .collect();
    (dashboard, agents)
}

fn build_for(agent_count: usize) -> TmuxSession {
    let layout = crate::surface::supervisor_layout(
        agent_count,
        true,
        &crate::surface::GridSettings::default(),
    )
    .expect("layout computes");
    let (dashboard, agents) = make_layout_panes(agent_count);
    build_supervisor_session(
        "proj",
        None,
        &dashboard,
        &agents,
        layout,
        true,
        true,
        &[("GIT_PAW_BROKER_URL".to_string(), "http://x".to_string())],
    )
    .expect("session builds")
}

/// 9.1 — 5-agent layout: 1 agent row, top 50% / agent row 50%. Pane 0 is
/// the dashboard; panes 1-5 are the agents, in one row below it.
#[test]
fn supervisor_layout_5_agents_single_row() {
    let session = build_for(5);
    let cmds = session.command_strings();
    let send_keys: Vec<String> = commands_containing(&cmds, "send-keys")
        .into_iter()
        .filter(|c| !c.trim_end().ends_with("C-u"))
        .collect();
    assert_eq!(
        send_keys.len(),
        6,
        "5 agents → 1 dashboard + 5 agents = 6 send-keys, got {send_keys:#?}"
    );
    assert!(
        send_keys
            .iter()
            .any(|c| c.contains(":0.0 ") && c.contains("__dashboard")),
        "dashboard send-keys at pane :0.0; got {send_keys:#?}"
    );
    for pane in 1..=5 {
        let target = format!(":0.{pane} ");
        assert!(
            send_keys
                .iter()
                .any(|c| c.contains(&target) && c.contains("claude")),
            "agent at pane {pane}; got {send_keys:#?}"
        );
    }
    // Top row resize-pane uses 50%.
    let resizes = commands_containing(&cmds, "resize-pane");
    assert!(
        resizes
            .iter()
            .any(|c| c.contains(":0.0") && c.contains("-y 50%")),
        "top row resize to 50%, got resizes {resizes:#?}"
    );
    // Single agent row resize at pane :0.1 with the other 50%.
    assert!(
        resizes
            .iter()
            .any(|c| c.contains(":0.1") && c.contains("-y 50%")),
        "agent-row resize to 50% at :0.1, got resizes {resizes:#?}"
    );
}

/// 9.2 — 10-agent layout: 2 rows of 5, top 50% / each agent row 25%; the
/// first agent row holds panes 1-5, the second panes 6-10.
#[test]
fn supervisor_layout_10_agents_two_rows() {
    let session = build_for(10);
    let cmds = session.command_strings();
    let send_keys: Vec<String> = commands_containing(&cmds, "send-keys")
        .into_iter()
        .filter(|c| !c.trim_end().ends_with("C-u"))
        .collect();
    assert_eq!(
        send_keys.len(),
        11,
        "10 agents → 1 dashboard + 10 agents = 11 send-keys"
    );
    let resizes = commands_containing(&cmds, "resize-pane");
    assert!(
        resizes
            .iter()
            .any(|c| c.contains(":0.0") && c.contains("-y 50%"))
    );
    for row_first in [":0.1 ", ":0.6 "] {
        assert!(
            resizes
                .iter()
                .any(|c| c.contains(row_first.trim_end()) && c.contains("-y 25%")),
            "agent row starting at {row_first} sized 25%; got {resizes:#?}"
        );
    }
    let splits = commands_containing(&cmds, "split-window");
    assert!(
        splits
            .iter()
            .any(|c| c.contains("-v -f") && c.contains(":0.5 ") && c.ends_with("-c /tmp/wt5")),
        "the sixth agent starts a full-width row off pane 5, the last pane; got {splits:#?}"
    );
    assert_eq!(
        splits_off_a_non_preceding_pane(&cmds, 1),
        vec![],
        "every agent split must target the preceding pane; got {splits:#?}"
    );
}

/// 9.3 — 11-agent layout: 3 agent rows (5+5+1), top 50% / each agent row 16.7%.
#[test]
fn supervisor_layout_11_agents_three_rows() {
    let session = build_for(11);
    let cmds = session.command_strings();
    let resizes = commands_containing(&cmds, "resize-pane");
    assert!(
        resizes
            .iter()
            .any(|c| c.contains(":0.0") && c.contains("-y 50%"))
    );
    assert!(
        resizes.iter().filter(|c| c.contains("-y 16.7%")).count() >= 3,
        "three agent rows at 16.7% each, got {resizes:#?}"
    );
    // 11 agents start at pane 1 and run through pane 11.
    let send_keys: Vec<String> = commands_containing(&cmds, "send-keys")
        .into_iter()
        .filter(|c| !c.trim_end().ends_with("C-u"))
        .collect();
    assert_eq!(send_keys.len(), 12);
    assert!(send_keys.iter().any(|c| c.contains(":0.11 ")));
    assert!(!send_keys.iter().any(|c| c.contains(":0.12 ")));
}

/// 9.4 — 20-agent layout: 4 rows of 5, top 50% / each agent row 12.5%,
/// agents at panes 1-20 (5 dashboard-plus-agent rows in total).
#[test]
fn supervisor_layout_20_agents_four_rows() {
    let session = build_for(20);
    let cmds = session.command_strings();
    let resizes = commands_containing(&cmds, "resize-pane");
    assert!(
        resizes
            .iter()
            .any(|c| c.contains(":0.0") && c.contains("-y 50%"))
    );
    for row_first in [1, 6, 11, 16] {
        let target = format!(":0.{row_first} ");
        assert!(
            resizes
                .iter()
                .any(|c| c.contains(target.trim_end()) && c.contains("-y 12.5%")),
            "agent row starting at pane {row_first} sized 12.5%; got {resizes:#?}"
        );
    }
    let send_keys: Vec<String> = commands_containing(&cmds, "send-keys")
        .into_iter()
        .filter(|c| !c.trim_end().ends_with("C-u"))
        .collect();
    assert_eq!(send_keys.len(), 21, "1 dashboard + 20 agents");
    assert!(send_keys.iter().any(|c| c.contains(":0.20 ")));
}

/// 9.5 — 25-agent layout: 5 rows of 5, top 50% / each agent row 10%.
#[test]
fn supervisor_layout_25_agents_five_rows() {
    let session = build_for(25);
    let cmds = session.command_strings();
    let resizes = commands_containing(&cmds, "resize-pane");
    assert!(
        resizes
            .iter()
            .any(|c| c.contains(":0.0") && c.contains("-y 50%"))
    );
    assert!(
        resizes.iter().filter(|c| c.contains("-y 10%")).count() >= 5,
        "five agent rows at 10% each, got {resizes:#?}"
    );
}

/// 9.6 — 26-agent attempt errors before any tmux command runs.
#[test]
fn supervisor_layout_26_agents_rejected_by_layout_helper() {
    // The layout helper is the single gate for the hard cap; the tmux
    // builder is unreachable when supervisor_layout errors.
    let err = crate::surface::supervisor_layout(26, true, &crate::surface::GridSettings::default())
        .expect_err("26 agents rejected");
    let msg = err.to_string();
    assert!(msg.contains("26 agents requested"));
    assert!(msg.contains("maximum is 25"));
}

/// 9.7 — pane indices follow row-major order. With 7 agents, pane 1 is
/// the first agent (top-left), pane 5 is the fifth (top-right of row 1),
/// pane 6 is the sixth (start of row 2).
#[test]
fn supervisor_layout_7_agents_row_major_indices() {
    let session = build_for(7);
    let cmds = session.command_strings();
    let send_keys: Vec<String> = commands_containing(&cmds, "send-keys")
        .into_iter()
        .filter(|c| !c.trim_end().ends_with("C-u"))
        .collect();
    // Each agent's CLI goes to its row-major pane: agent i (0-based) at
    // pane i + 1.
    for (agent, pane) in [(0, 1), (4, 5), (5, 6), (6, 7)] {
        let target = format!(":0.{pane} ");
        assert!(
            send_keys
                .iter()
                .any(|c| c.contains(&target) && c.contains("claude")),
            "pane {pane} runs agent {agent}; send-keys {send_keys:#?}"
        );
    }
    // The sixth agent opens row 2 with a full-width vertical split off pane
    // 5, the last pane (GP-81); the fifth closes row 1 with a horizontal split.
    let splits = commands_containing(&cmds, "split-window");
    assert!(
        splits
            .iter()
            .any(|c| c.contains("-h") && c.contains(":0.4") && c.ends_with("-c /tmp/wt4")),
        "the fifth agent splits off the fourth; got {splits:#?}"
    );
    assert!(
        splits
            .iter()
            .any(|c| c.contains("-v -f") && c.contains(":0.5 ") && c.ends_with("-c /tmp/wt5")),
        "the sixth agent starts row 2; got {splits:#?}"
    );
}

// Scenario `Dashboard row spans the full width` (supervisor-launch): no
// horizontal split shares the top row — the only split off pane 0 is the
// vertical one that opens the agent grid.
#[test]
fn supervisor_top_row_is_the_dashboard_alone() {
    let session = build_for(3);
    let cmds = session.command_strings();
    let off_pane_zero: Vec<&String> = cmds
        .iter()
        .filter(|c| c.contains("split-window") && c.contains(":0.0"))
        .collect();
    assert_eq!(
        off_pane_zero.len(),
        1,
        "exactly one split off the dashboard; got {off_pane_zero:#?}"
    );
    assert!(
        off_pane_zero[0].contains("-v") && off_pane_zero[0].contains("-l 50%"),
        "the dashboard is split only vertically, at 50%; got: {}",
        off_pane_zero[0]
    );
}

/// AC: Supervisor splits use `-l <N>%` (tmux 3.1+ syntax), not the
/// deprecated `-p <N>` form. Headless Linux tmux 3.4 fails on `-p`
/// with `size missing` because the resolver consults pane geometry
/// (unresolved without an attached client) rather than window
/// geometry. Pin the convention so no future call site regresses.
#[test]
fn supervisor_splits_use_l_percent_not_p() {
    let session = build_for(4);
    let cmds = session.command_strings();
    for cmd in &cmds {
        if cmd.contains("split-window") {
            assert!(
                !cmd.contains(" -p "),
                "split-window must not use deprecated -p flag (fails on Linux tmux 3.4 headless); got: {cmd}"
            );
        }
    }
}

/// AC: Supervisor session passes -x/-y to new-session for headless
/// environments.
#[test]
fn supervisor_new_session_passes_explicit_x_and_y() {
    let session = build_for(2);
    let cmds = session.command_strings();
    let new_session_cmd = cmds
        .iter()
        .find(|c| c.contains("new-session"))
        .expect("supervisor build emits a new-session command");
    assert!(
        new_session_cmd.contains("-x 480"),
        "supervisor new-session must pass -x 480; got: {new_session_cmd}"
    );
    assert!(
        new_session_cmd.contains("-y 140"),
        "supervisor new-session must pass -y 140; got: {new_session_cmd}"
    );
}

/// AC: Supervisor session sets global default-size after new-session.
#[test]
fn supervisor_sets_default_size_after_new_session() {
    let session = build_for(2);
    let cmds = session.command_strings();
    let new_session_idx = cmds
        .iter()
        .position(|c| c.contains("new-session"))
        .expect("new-session in command list");
    let default_size_idx = cmds
        .iter()
        .position(|c| {
            c.contains("set-option") && c.contains("default-size") && c.contains("480x140")
        })
        .expect("set-option default-size 200x50 in command list");
    assert!(
        default_size_idx > new_session_idx,
        "set-option default-size must come AFTER new-session; got order new={new_session_idx}, default-size={default_size_idx}"
    );
}

// Maps to scenario `Broker enabled in bare-start mode adds dashboard as
// pane 0` from supervisor-as-pane. The bare-start tmux build makes the
// dashboard pane 0 through `TmuxSessionBuilder::dashboard(...)` when the
// broker is enabled; the agents follow via `add_pane` in source order. We
// mirror that in the test fixture so the pane-index contract is asserted.
// (test-coverage-v0-5-0 task 12.1)
#[test]
fn bare_start_with_broker_places_dashboard_at_pane_0() {
    // Mirror commands::start::start with broker enabled: dashboard first, then agents.
    let session = TmuxSessionBuilder::new("proj")
        .dashboard(make_pane("dashboard", "/repo", "git-paw __dashboard"))
        .add_pane(make_pane("feat/a", "/tmp/wt-a", "claude"))
        .add_pane(make_pane("feat/b", "/tmp/wt-b", "claude"))
        .add_pane(make_pane("feat/c", "/tmp/wt-c", "claude"))
        .build()
        .expect("session builds");

    let cmds = session.command_strings();
    let dashboard_send = cmds
        .iter()
        .find(|c| c.contains("send-keys") && c.contains("__dashboard"))
        .expect("dashboard send-keys present");
    assert!(
        dashboard_send.contains(":0.0 "),
        "dashboard pane must be index 0; got: {dashboard_send}"
    );
    // Each agent pane carries its worktree on the `split-window -c`
    // (the pane is created in the worktree directly to avoid the
    // `cd && cli` send-keys race) AND has a `select-pane -T` at the
    // expected pane index.
    for (pane_idx, branch_marker, worktree) in [
        (1, "feat/a", "/tmp/wt-a"),
        (2, "feat/b", "/tmp/wt-b"),
        (3, "feat/c", "/tmp/wt-c"),
    ] {
        let select_target = format!(":0.{pane_idx} ");
        assert!(
            cmds.iter()
                .any(|c| c.contains(&select_target) && c.contains(branch_marker)),
            "agent {branch_marker} should land at pane {pane_idx}; cmds:\n{cmds:#?}"
        );
        let split_marker = format!("-c {worktree}");
        assert!(
            cmds.iter()
                .any(|c| c.contains("split-window") && c.contains(&split_marker)),
            "agent {branch_marker} split should carry {split_marker}; cmds:\n{cmds:#?}"
        );
    }
}

// Maps to scenario `Broker disabled produces no dashboard pane` from
// supervisor-as-pane. (test-coverage-v0-5-0 task 12.2)
#[test]
fn broker_disabled_produces_no_dashboard_pane() {
    let session = TmuxSessionBuilder::new("proj")
        .add_pane(make_pane("feat/a", "/tmp/wt-a", "claude"))
        .add_pane(make_pane("feat/b", "/tmp/wt-b", "claude"))
        .add_pane(make_pane("feat/c", "/tmp/wt-c", "claude"))
        .build()
        .expect("session builds");

    let cmds = session.command_strings();
    assert!(
        !cmds.iter().any(|c| c.contains("__dashboard")),
        "broker disabled must not add a dashboard pane; got cmds:\n{cmds:#?}"
    );
    // Three send-keys (one per agent pane), no dashboard send-keys.
    let send_keys: Vec<&String> = cmds.iter().filter(|c| c.contains("send-keys")).collect();
    assert_eq!(
        send_keys.len(),
        3,
        "broker-disabled launch with 3 agents must emit 3 send-keys; got: {send_keys:#?}"
    );
}

// Maps to scenario `Dashboard pane title is dashboard` (supervisor-launch).
// (test-coverage-v0-5-0 task 12.3)
#[test]
fn dashboard_pane_has_title_dashboard() {
    // Use the supervisor layout (the dashboard-bearing argv builder).
    let session = build_for(2);
    let cmds = session.command_strings();
    let dashboard_select = cmds
        .iter()
        .find(|c| {
            c.contains("select-pane")
                && c.contains(":0.0")
                && c.contains("-T")
                && c.contains("dashboard")
        })
        .unwrap_or_else(|| panic!("expected select-pane -T dashboard at :0.0; cmds:\n{cmds:#?}"));
    // The shipped title shape is `<branch> → <cli_command>` with branch =
    // "dashboard". Confirm the title argument contains the bare word.
    assert!(
        dashboard_select.contains("dashboard"),
        "dashboard pane title must include `dashboard`; got: {dashboard_select}"
    );
}

/// Sanity: `env_vars` surface as set-environment commands BEFORE any
/// agent-pane send-keys, so coding agents inherit `GIT_PAW_BROKER_URL`.
#[test]
fn supervisor_layout_emits_env_before_agent_send_keys() {
    let session = build_for(3);
    let cmds = session.command_strings();
    let first_env = cmds
        .iter()
        .position(|c| c.contains("set-environment") && c.contains("GIT_PAW_BROKER_URL"))
        .expect("set-environment GIT_PAW_BROKER_URL present");
    let first_agent_send = cmds
        .iter()
        .position(|c| c.contains("send-keys") && c.contains(":0.1 ") && c.contains("claude"))
        .expect("first agent send-keys at :0.1");
    assert!(
        first_env < first_agent_send,
        "set-environment must come before agent-pane send-keys"
    );
}

// -----------------------------------------------------------------------
// Convention enforcement (cold-start-ci-parity §3): every `new-session`
// command produced by every builder in this module SHALL pass `-x`/`-y`
// (headless tmux needs explicit size) and `-c <cwd>` (avoid the
// send-keys cd race).
//
// Every new builder that emits `new-session` MUST be added to
// `every_new_session_command()` below so these tests cover it.
// -----------------------------------------------------------------------

/// Collect every `new-session` argv string produced by every public
/// builder in this module. Add the next builder's output here when a
/// new entry point is introduced.
fn every_new_session_command() -> Vec<(&'static str, String)> {
    let mut found: Vec<(&'static str, String)> = Vec::new();

    // Builder 1: basic TmuxSessionBuilder.
    let basic = TmuxSessionBuilder::new("conv-basic")
        .add_pane(make_pane("main", "/tmp/wt-basic", "claude"))
        .build()
        .expect("basic builder produces a session");
    for cmd in basic.command_strings() {
        if cmd.contains("new-session") {
            found.push(("TmuxSessionBuilder::build", cmd));
        }
    }

    // Builder 2: supervisor-mode layout. Build a small variant so the
    // sample is fast; the new-session shape doesn't depend on agent
    // count.
    let layout =
        crate::surface::supervisor_layout(2, true, &crate::surface::GridSettings::default())
            .expect("layout");
    let (dashboard, agents) = make_layout_panes(2);
    let supervisor_session = build_supervisor_session(
        "conv-supervisor",
        None,
        &dashboard,
        &agents,
        layout,
        true,
        true,
        &[],
    )
    .expect("supervisor builder produces a session");
    for cmd in supervisor_session.command_strings() {
        if cmd.contains("new-session") {
            found.push(("build_supervisor_session", cmd));
        }
    }

    assert!(
        !found.is_empty(),
        "expected at least one new-session command from the audited builders"
    );
    found
}

/// Every `new-session` argv SHALL carry `-x` and `-y` so tmux can size
/// the session without an attached client. Regression guard for the
/// v0.5.0 `Tmux error: size missing` cold-start bug.
#[test]
fn every_new_session_passes_x_and_y() {
    for (builder, cmd) in every_new_session_command() {
        assert!(
            cmd.contains(" -x ") || cmd.ends_with(" -x"),
            "{builder}: new-session must pass -x; got: {cmd}"
        );
        assert!(
            cmd.contains(" -y ") || cmd.ends_with(" -y"),
            "{builder}: new-session must pass -y; got: {cmd}"
        );
    }
}

/// Every `new-session` argv SHALL carry `-c <cwd>` so pane 0 starts in
/// the agent's worktree without a follow-up `cd` send-keys race. Bug B
/// regression guard from the v0.5.0 dogfood report.
#[test]
fn every_new_session_passes_c() {
    for (builder, cmd) in every_new_session_command() {
        assert!(
            cmd.contains(" -c "),
            "{builder}: new-session must pass -c <cwd>; got: {cmd}"
        );
    }
}

/// Bug B regression coverage: every agent pane SHALL be created with
/// `-c <agent.worktree>` on its split, and the follow-up `send-keys`
/// SHALL NOT use the `cd <worktree> && <cli>` race chain.
#[test]
fn supervisor_layout_agent_splits_carry_worktree_no_cd_chain() {
    let layout =
        crate::surface::supervisor_layout(2, true, &crate::surface::GridSettings::default())
            .expect("layout");
    let dashboard = make_pane("dashboard", "/repo", "git-paw __dashboard");
    let agent_a = make_pane("feat/a", "/tmp/wt-a", "claude");
    let agent_b = make_pane("feat/b", "/tmp/wt-b", "claude");
    let session = build_supervisor_session(
        "proj",
        None,
        &dashboard,
        &[agent_a, agent_b],
        layout,
        true,
        true,
        &[],
    )
    .expect("session builds");

    let cmds = session.command_strings();
    let splits = commands_containing(&cmds, "split-window");
    assert!(
        splits.iter().any(|c| c.contains("-c /tmp/wt-a")),
        "split for agent a should pass -c /tmp/wt-a; splits: {splits:#?}"
    );
    assert!(
        splits.iter().any(|c| c.contains("-c /tmp/wt-b")),
        "split for agent b should pass -c /tmp/wt-b; splits: {splits:#?}"
    );

    let send_keys: Vec<String> = commands_containing(&cmds, "send-keys")
        .into_iter()
        .filter(|c| !c.trim_end().ends_with("C-u"))
        .collect();
    for entry in &send_keys {
        assert!(
            !entry.contains("cd /tmp/wt-a &&"),
            "no send-keys should chain `cd /tmp/wt-a &&`; got: {entry}"
        );
        assert!(
            !entry.contains("cd /tmp/wt-b &&"),
            "no send-keys should chain `cd /tmp/wt-b &&`; got: {entry}"
        );
    }
}

// -- add/remove re-tile builders (git-paw-add D1/D6) --

#[test]
fn add_agent_same_row_splits_horizontally_from_previous_pane() {
    // 4 agents already present (single row, indices 1..=4); adding a 5th
    // (agent index 4) stays in the same row -> horizontal split from the
    // immediately-preceding pane (index 4), new pane at index 5.
    let layout = crate::surface::layout_for(5, true, &crate::surface::GridSettings::default())
        .expect("layout");
    let new_agent = make_pane("feat/fifth", "/tmp/wt5", "claude");
    let session = build_add_agent_commands("paw-x", &new_agent, 1, 4, layout, true);
    let cmds = session.command_strings();

    assert!(
        cmds.iter().any(|c| c.contains("split-window")
            && c.contains("-h")
            && c.contains(":0.4")
            && c.contains("-c /tmp/wt5")),
        "5th agent should -h split from pane 4 with -c worktree; cmds:\n{cmds:#?}"
    );
    // New pane is targeted at index 5 for title + launch.
    assert!(
        cmds.iter()
            .any(|c| c.contains("send-keys") && c.contains(":0.5") && c.contains("claude")),
        "new agent CLI should launch in pane 5; cmds:\n{cmds:#?}"
    );
}

#[test]
fn add_agent_new_row_splits_full_width_off_the_last_pane() {
    // 5 agents present (one full row, indices 1..=5); adding a 6th (agent
    // index 5) starts a new row -> a full-width vertical split off pane 5, the
    // last pane, so the new pane lands at index 6 and nothing is renumbered
    // (GP-81). A split off the row's first pane (index 1) would put the new
    // pane at index 2 and shift agents 2-5.
    let layout = crate::surface::layout_for(6, true, &crate::surface::GridSettings::default())
        .expect("layout");
    let new_agent = make_pane("feat/sixth", "/tmp/wt6", "claude");
    let session = build_add_agent_commands("paw-x", &new_agent, 1, 5, layout, false);
    let cmds = session.command_strings();

    let splits: Vec<&String> = cmds.iter().filter(|c| c.contains("split-window")).collect();
    assert_eq!(
        splits,
        vec!["tmux split-window -v -f -t paw-x:0.5 -c /tmp/wt6"],
        "the 6th agent's row is one full-width split off pane 5; cmds:\n{cmds:#?}"
    );
    assert!(
        cmds.iter()
            .any(|c| c.contains("send-keys") && c.contains(":0.6") && c.contains("claude")),
        "the new agent launches in pane 6; cmds:\n{cmds:#?}"
    );
}

/// Design D6: a live session an earlier binary built (agents from pane 2)
/// keeps its own offset — the add path splits and launches relative to the
/// first agent the session's layout record answers, not this binary's.
#[test]
fn add_agent_to_a_pre_relocation_session_uses_its_recorded_offset() {
    let layout = crate::surface::layout_for(3, true, &crate::surface::GridSettings::default())
        .expect("layout");
    let new_agent = make_pane("feat/third", "/tmp/wt3", "claude");
    let session = build_add_agent_commands("paw-x", &new_agent, 2, 2, layout, false);
    let cmds = session.command_strings();

    assert!(
        cmds.iter()
            .any(|c| c.contains("split-window") && c.contains("-h") && c.contains(":0.3")),
        "the third agent splits off pane 3 (the second agent); cmds:\n{cmds:#?}"
    );
    assert!(
        cmds.iter()
            .any(|c| c.contains("send-keys") && c.contains(":0.4") && c.contains("claude")),
        "the new agent launches in pane 4; cmds:\n{cmds:#?}"
    );
}

#[test]
fn add_agent_reapplies_row_height_resize_pass() {
    // The re-tile must end with the same per-row resize pass start uses:
    // one resize for the top row (:0.0) at top_row_pct, one per agent row.
    let layout = crate::surface::layout_for(5, true, &crate::surface::GridSettings::default())
        .expect("layout");
    let new_agent = make_pane("feat/fifth", "/tmp/wt5", "claude");
    let session = build_add_agent_commands("paw-x", &new_agent, 1, 4, layout, false);
    let cmds = session.command_strings();

    let top_pct = format!("{}%", layout.top_row_pct);
    assert!(
        cmds.iter()
            .any(|c| c.contains("resize-pane") && c.contains(":0.0") && c.contains(&top_pct)),
        "re-tile should resize the top row to {top_pct}; cmds:\n{cmds:#?}"
    );
}

/// The re-tile pass sizes a top row only when the session HAS one. On a
/// broker-less grid the agents start at pane 0, so resizing `:0.0` as a top
/// row would squash the first agent instead.
#[test]
fn add_agent_on_a_grid_without_a_top_row_resizes_no_top_row() {
    let layout = crate::surface::layout_for(6, false, &crate::surface::GridSettings::default())
        .expect("layout");
    let new_agent = make_pane("feat/sixth", "/tmp/wt6", "claude");
    let session = build_add_agent_commands("paw-x", &new_agent, 0, 5, layout, false);
    let cmds = session.command_strings();

    // The sixth agent starts a second row: a full-width split off pane 4, the
    // last pane (GP-81).
    assert!(
        cmds.iter()
            .any(|c| c == "tmux split-window -v -f -t paw-x:0.4 -c /tmp/wt6"),
        "the new row splits full width off pane 4; cmds:\n{cmds:#?}"
    );
    // Two agent rows, each half the window, and no separate top-row resize.
    let resizes: Vec<&String> = cmds.iter().filter(|c| c.contains("resize-pane")).collect();
    assert_eq!(
        resizes,
        vec![
            "tmux resize-pane -t paw-x:0.0 -y 50%",
            "tmux resize-pane -t paw-x:0.5 -y 50%",
        ],
        "one resize per agent row and nothing else; cmds:\n{cmds:#?}"
    );
}

#[test]
fn remove_retile_on_a_grid_without_a_top_row_resizes_no_top_row() {
    let layout = crate::surface::layout_for(4, false, &crate::surface::GridSettings::default())
        .expect("layout");
    let cmds = build_remove_retile_commands("paw-x", 0, 4, layout).command_strings();

    assert_eq!(
        cmds,
        vec!["tmux resize-pane -t paw-x:0.0 -y 100%"],
        "4 agents with no dashboard are one row filling the window; cmds:\n{cmds:#?}"
    );
}

#[test]
fn remove_retile_emits_resize_pass_for_remaining_count() {
    // After removing one of 5 agents, the grid re-tiles to the 4-agent
    // layout: a top-row resize plus one agent-row resize (single row).
    let layout = crate::surface::layout_for(4, true, &crate::surface::GridSettings::default())
        .expect("layout");
    let session = build_remove_retile_commands("paw-x", 1, 4, layout);
    let cmds = session.command_strings();

    let top_pct = format!("{}%", layout.top_row_pct);
    assert!(
        cmds.iter()
            .any(|c| c.contains("resize-pane") && c.contains(":0.0") && c.contains(&top_pct)),
        "remove re-tile should resize the top row; cmds:\n{cmds:#?}"
    );
    // 4 agents -> 1 agent row -> exactly one agent-row resize (pane :0.1).
    assert!(
        cmds.iter()
            .any(|c| c.contains("resize-pane") && c.contains(":0.1")),
        "remove re-tile should resize the first agent row (pane 1); cmds:\n{cmds:#?}"
    );
}

/// Design D6: `remove` on a live pre-relocation session (agents from pane
/// 2) re-tiles that session's own agent rows, never its pane 1 dashboard.
#[test]
fn remove_retile_on_a_pre_relocation_session_uses_its_recorded_offset() {
    let layout = crate::surface::layout_for(2, true, &crate::surface::GridSettings::default())
        .expect("layout");
    let session = build_remove_retile_commands("paw-x", 2, 2, layout);
    let cmds = session.command_strings();
    let resizes = commands_containing(&cmds, "resize-pane");
    assert!(
        resizes.iter().any(|c| c.contains(":0.2")),
        "the first agent row is pane 2; got {resizes:#?}"
    );
    assert!(
        !resizes.iter().any(|c| c.contains(":0.1")),
        "the legacy dashboard (pane 1) is never re-tiled; got {resizes:#?}"
    );
}

#[test]
fn remove_retile_with_zero_remaining_is_empty() {
    let layout = crate::surface::layout_for(1, true, &crate::surface::GridSettings::default())
        .expect("layout");
    let session = build_remove_retile_commands("paw-x", 1, 0, layout);
    assert!(
        session.command_strings().is_empty(),
        "removing the last agent leaves the top row untouched (no re-tile)"
    );
}

// -----------------------------------------------------------------------
// G3 — per-row equal-width rebalance arithmetic (design D4)
// -----------------------------------------------------------------------

/// A 3-agent single row resizes the first two agent panes to an equal
/// third, so the row is equal thirds — NOT the raw 50/25/25 a chain of `-h`
/// splits produces. At a 480-col window 478 columns remain after the two
/// separators: 159 each with a remainder of 1, which goes to the first pane,
/// so the row is 160/159/159.
#[test]
fn agent_row_widths_three_agents_equal_thirds() {
    let targets = agent_row_widths(480, 1, 3, crate::surface::DEFAULT_AGENTS_PER_ROW);
    // Panes :0.1 and :0.2 resized; :0.3 omitted (absorbs remainder).
    assert_eq!(targets, vec![(1, 160), (2, 159)]);
}

/// A full 5-agent row targets an equal fifth per pane (resizing the first
/// four). At 480 cols: 476 / 5 = 95 each, the remainder of 1 on the first.
#[test]
fn agent_row_widths_five_agents_equal_fifths() {
    let targets = agent_row_widths(480, 1, 5, crate::surface::DEFAULT_AGENTS_PER_ROW);
    assert_eq!(targets, vec![(1, 96), (2, 95), (3, 95), (4, 95)]);
}

/// The targets are counted from the session's first agent pane, so a live
/// pre-relocation session (agents from pane 2) rebalances its own rows.
#[test]
fn agent_row_widths_count_from_the_given_first_agent() {
    assert_eq!(
        agent_row_widths(480, 2, 3, crate::surface::DEFAULT_AGENTS_PER_ROW),
        vec![(2, 160), (3, 159)]
    );
}

/// A single agent needs no rebalance; two rows (6 agents = 5 + 1) rebalance
/// only the full first row — the lone second-row pane (:0.6) is omitted.
#[test]
fn agent_row_widths_skips_single_pane_rows() {
    assert!(
        agent_row_widths(480, 1, 1, crate::surface::DEFAULT_AGENTS_PER_ROW).is_empty(),
        "a lone agent needs no width rebalance"
    );
    let targets = agent_row_widths(480, 1, 6, crate::surface::DEFAULT_AGENTS_PER_ROW);
    // Row 1 panes :0.1..:0.4 resized (4); row 2's lone pane :0.6 omitted.
    assert_eq!(targets.len(), 4, "only the full first row rebalances");
    assert!(
        targets.iter().all(|(idx, _)| *idx >= 1 && *idx <= 4),
        "no second-row pane resized; got {targets:?}"
    );
}

/// Scenario "Row rebalance leaves the dashboard row full width": the
/// rebalance never targets the top row (pane 0), so the full-width
/// dashboard is untouched (spec 4.3 / D4).
#[test]
fn agent_row_widths_never_touch_top_row() {
    for n in 1..=crate::surface::DEFAULT_MAX_AGENTS {
        for (idx, _) in agent_row_widths(480, 1, n, crate::surface::DEFAULT_AGENTS_PER_ROW) {
            assert!(idx >= 1, "rebalance must skip pane 0 for n={n}");
        }
    }
}

/// No agent row exceeds 5 panes, so the smallest equal-width target stays
/// at ~20% of the window (design D5). At a 480-col window every per-pane
/// target is >= floor(480/5)-ish; assert none drops below 20% of width.
#[test]
fn agent_row_widths_minimum_is_one_fifth() {
    let window = 480usize;
    let floor = window / 5; // 96 cols = 20%
    for n in 1..=crate::surface::DEFAULT_MAX_AGENTS {
        for (idx, cols) in agent_row_widths(window, 1, n, crate::surface::DEFAULT_AGENTS_PER_ROW) {
            assert!(
                cols + 1 >= floor,
                "pane {idx} width {cols} below the ~20% floor ({floor}) for n={n}"
            );
        }
    }
}

/// A zero-width window (no live geometry) yields no resize targets.
#[test]
fn agent_row_widths_zero_window_is_empty() {
    assert!(agent_row_widths(0, 1, 5, crate::surface::DEFAULT_AGENTS_PER_ROW).is_empty());
}

// -----------------------------------------------------------------------
// 6.5 — JSON↔tmux reconciliation (design D3, G2b)
// -----------------------------------------------------------------------

#[test]
fn reconcile_reports_agent_with_no_live_pane() {
    let agents = vec![
        ("feat/a".to_string(), PathBuf::from("/tmp/wt-a")),
        ("feat/b".to_string(), PathBuf::from("/tmp/wt-b")),
        ("feat/c".to_string(), PathBuf::from("/tmp/wt-c")),
    ];
    // Live panes map only to a and c; b's pane was dropped.
    let live = vec![PathBuf::from("/tmp/wt-a"), PathBuf::from("/tmp/wt-c")];
    let missing = agents_without_live_pane(&agents, &live);
    assert_eq!(
        missing,
        vec!["feat/b".to_string()],
        "only b has no live pane"
    );
}

#[test]
fn reconcile_passes_when_every_agent_maps() {
    let agents = vec![
        ("feat/a".to_string(), PathBuf::from("/tmp/wt-a")),
        ("feat/b".to_string(), PathBuf::from("/tmp/wt-b")),
    ];
    let live = vec![
        PathBuf::from("/tmp/wt-b"),
        PathBuf::from("/tmp/wt-a"),
        PathBuf::from("/tmp/wt-supervisor"),
    ];
    assert!(
        agents_without_live_pane(&agents, &live).is_empty(),
        "all agents map to a live pane → no divergence"
    );
}

// -----------------------------------------------------------------------
// 6.6 — launch-readiness gate (design D1, G1)
// -----------------------------------------------------------------------

fn test_budget() -> ReadinessBudget {
    // Tiny budget so the IO-free generic core runs instantly: timeout =
    // 2 poll intervals, one relaunch attempt.
    ReadinessBudget {
        poll_interval: Duration::from_millis(1),
        timeout: Duration::from_millis(2),
        relaunch_attempts: 1,
    }
}

/// Classifies `captured` the way a Claude-family pane is classified.
fn classify(captured: &str) -> PaneReadiness {
    classify_pane_readiness(captured, claude_prompt_profile(), DEFAULT_DIALOG_MARKERS)
}

#[test]
fn classify_distinguishes_ready_bareshell_indeterminate() {
    assert_eq!(
        classify("some banner\n? for shortcuts\n"),
        PaneReadiness::Ready
    );
    assert_eq!(classify("user@host ~/repo % "), PaneReadiness::BareShell);
    assert_eq!(
        classify("\n\n   \n"),
        PaneReadiness::Indeterminate,
        "a blank/clearing screen is not yet a bare shell"
    );
}

/// `cli-prompt-profiles` capability, "Detection uses the pane's CLI profile":
/// a CLI with a `[clis.<name>].prompt_profile` override readiness marker is
/// gated on THAT marker, not Claude's, and does not match Claude's markers.
#[test]
fn gate_pane_for_injection_uses_the_resolved_cli_profile() {
    let mut clis: std::collections::HashMap<String, crate::config::CustomCli> =
        std::collections::HashMap::new();
    clis.insert(
        "mycli".to_string(),
        crate::config::CustomCli {
            command: "mycli".to_string(),
            display_name: None,
            submit_delay_ms: None,
            settings_path: None,
            approval_args: std::collections::HashMap::new(),
            prompt_profile: Some(crate::config::CliPromptProfileOverride {
                readiness_markers: Some(vec!["mycli-ready>".to_string()]),
                ..Default::default()
            }),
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
    let profile = crate::config::resolve_prompt_profile("mycli", &clis);

    // Claude's own readiness marker never matches the overridden profile.
    assert_eq!(
        classify_pane_readiness("? for shortcuts", &profile, DEFAULT_DIALOG_MARKERS),
        PaneReadiness::Indeterminate
    );
    // The CLI's own configured marker does.
    assert_eq!(
        classify_pane_readiness("mycli-ready> ", &profile, DEFAULT_DIALOG_MARKERS),
        PaneReadiness::Ready
    );
}

/// `cli-resolution` capability, "Readiness gate uses the identity's prompt
/// profile": with `[clis.claude-oss] command = "claude"` plus a
/// `prompt_profile.readiness_markers` override, the gate SHALL classify
/// readiness using the override's markers (resolved from the IDENTITY) and a
/// bare-shell relaunch SHALL send the LAUNCH COMMAND. Resolving the profile
/// from the launch string instead would silently fall back to Claude's
/// markers, and relaunching the identity would type a non-existent binary.
#[test]
fn gate_pane_resolves_profile_by_identity_and_relaunches_command() {
    let mut clis: std::collections::HashMap<String, crate::config::CustomCli> =
        std::collections::HashMap::new();
    clis.insert(
        "claude-oss".to_string(),
        crate::config::CustomCli {
            command: "claude".to_string(),
            display_name: None,
            submit_delay_ms: None,
            settings_path: None,
            approval_args: std::collections::HashMap::new(),
            prompt_profile: Some(crate::config::CliPromptProfileOverride {
                readiness_markers: Some(vec!["oss-ready>".to_string()]),
                ..Default::default()
            }),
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

    // `gate_pane_with` is the real wiring `gate_pane_for_injection` uses:
    // it is handed BOTH strings and makes the identity-vs-command choice
    // itself. Swapping the two inside it would fail this test.
    let cli_id = "claude-oss";
    let cli_command = crate::config::launch_command(cli_id, &clis);
    assert_eq!(cli_command, "claude");

    // The pane shows ONLY the identity's overridden marker. Claude's own
    // markers are absent, so a profile resolved from the launch command
    // ("claude", which has no entry and so falls back to Claude's default)
    // would never classify this pane ready.
    let mut relaunched: Vec<String> = Vec::new();
    let outcome = gate_pane_with(
        test_budget(),
        &PaneCli {
            cli_id,
            cli_command: &cli_command,
            clis: &clis,
        },
        || Some("oss-ready> ".to_string()),
        |command| relaunched.push(command.to_string()),
        |_| {},
        |_| {},
    );
    assert_eq!(
        outcome,
        ReadinessOutcome::Ready,
        "the profile must come from the identity, not the launch command"
    );
    assert!(relaunched.is_empty(), "a ready pane is never relaunched");

    // Confirms the above is a real discriminator and not a coincidence: the
    // same capture under the launch command's profile is NOT ready.
    let wrong_profile = crate::config::resolve_prompt_profile(&cli_command, &clis);
    assert_eq!(
        classify_pane_readiness("oss-ready> ", &wrong_profile, DEFAULT_DIALOG_MARKERS),
        PaneReadiness::Indeterminate,
        "resolving by launch command must be the broken behaviour this split prevents"
    );

    // A persistent bare shell relaunches the COMMAND, never the identity.
    let mut relaunched: Vec<String> = Vec::new();
    let outcome = gate_pane_with(
        test_budget(),
        &PaneCli {
            cli_id,
            cli_command: &cli_command,
            clis: &clis,
        },
        || Some("user@host:~$ ".to_string()),
        |command| relaunched.push(command.to_string()),
        |_| {},
        |_| {},
    );
    assert_eq!(outcome, ReadinessOutcome::FellBack);
    assert_eq!(
        relaunched,
        vec!["claude".to_string()],
        "the [clis] key is not a binary and must never be typed into the pane"
    );
}

#[test]
fn gate_returns_ready_without_relaunch_when_marker_present() {
    let mut relaunches = 0;
    let outcome = gate_pane_generic(
        test_budget(),
        claude_prompt_profile(),
        DEFAULT_DIALOG_MARKERS,
        || Some("welcome\n? for shortcuts".to_string()),
        || relaunches += 1,
        |_| {},
        |_| {},
    );
    assert_eq!(outcome, ReadinessOutcome::Ready);
    assert_eq!(relaunches, 0, "a ready pane is never relaunched");
}

#[test]
fn gate_relaunches_a_persistent_bare_shell_then_falls_back() {
    let mut relaunches = 0;
    let outcome = gate_pane_generic(
        test_budget(),
        claude_prompt_profile(),
        DEFAULT_DIALOG_MARKERS,
        || Some("user@host:~$ ".to_string()),
        || relaunches += 1,
        |_| {},
        |_| {},
    );
    assert_eq!(
        outcome,
        ReadinessOutcome::FellBack,
        "a never-ready bare shell falls back after the relaunch budget"
    );
    assert_eq!(
        relaunches, 1,
        "exactly one relaunch fires (relaunch_attempts = 1)"
    );
}

#[test]
fn gate_does_not_relaunch_an_unrecognised_cli() {
    let mut relaunches = 0;
    // Content that is neither a known marker nor an obvious shell prompt.
    let outcome = gate_pane_generic(
        test_budget(),
        claude_prompt_profile(),
        DEFAULT_DIALOG_MARKERS,
        || Some("custom-cli interactive session — type a command".to_string()),
        || relaunches += 1,
        |_| {},
        |_| {},
    );
    assert_eq!(outcome, ReadinessOutcome::FellBack);
    assert_eq!(
        relaunches, 0,
        "an unrecognised (indeterminate) CLI falls back without relaunching"
    );
}

#[test]
fn gate_becomes_ready_after_a_relaunch() {
    let mut captures = 0;
    let mut relaunches = 0;
    let outcome = gate_pane_generic(
        test_budget(),
        claude_prompt_profile(),
        DEFAULT_DIALOG_MARKERS,
        || {
            captures += 1;
            // Bare shell until the relaunch fires (~4 captures for the
            // first attempt's poll loop + final classification), then the
            // CLI marker appears.
            if captures > 4 {
                Some("? for shortcuts".to_string())
            } else {
                Some("user@host:~$ ".to_string())
            }
        },
        || relaunches += 1,
        |_| {},
        |_| {},
    );
    assert_eq!(outcome, ReadinessOutcome::Ready);
    assert_eq!(
        relaunches, 1,
        "the bare shell was relaunched once before going ready"
    );
}

// --- First-run acceptance/trust dialog (GP-03b) -----------------------------

/// A Claude Code bypass-permissions acceptance dialog capture whose DEFAULT-
/// highlighted option is `No, exit` (option 1) — the boot-exit failure mode
/// GP-03 fixes. `Yes, I accept` is option 2.
fn bypass_permissions_dialog() -> String {
    "WARNING: Claude Code running in Bypass Permissions mode\n\
     Are you sure you want to enable bypass permissions mode?\n\
     \u{276f} 1. No, exit\n  \
     2. Yes, I accept"
        .to_string()
}

#[test]
fn classify_recognises_bypass_permissions_dialog_and_selects_by_text() {
    match classify(&bypass_permissions_dialog()) {
        PaneReadiness::Dialog(Some(digit)) => assert_eq!(
            digit, 2,
            "must select 'Yes, I accept' by text, not the defaulted option 1"
        ),
        other => panic!("expected Dialog(Some(2)), got {other:?}"),
    }
}

/// Spec scenario "The readiness gate answers a dialog drawn with an
/// overridden glyph": the cursor glyph comes from the profile, so a `»`
/// cursor is skipped for a profile that names it, and not for one that
/// does not.
#[test]
fn classify_answers_a_dialog_drawn_with_an_overridden_cursor_glyph() {
    let cap = "WARNING: Claude Code running in Bypass Permissions mode\n\
               Are you sure you want to enable bypass permissions mode?\n  \
               1. No, exit\n\
               \u{bb} 2. Yes, I accept";
    let mut profile = claude_prompt_profile().clone();
    profile.menu_cursor_glyphs = vec!["\u{bb}".to_string()];
    assert_eq!(
        classify_pane_readiness(cap, &profile, DEFAULT_DIALOG_MARKERS),
        PaneReadiness::Dialog(Some(2))
    );
    assert_eq!(classify(cap), PaneReadiness::Dialog(None));
}

#[test]
fn classify_recognises_trust_folder_dialog() {
    let cap = "Do you trust the files in this folder?\n\u{276f} 1. Yes, proceed\n  2. No, exit";
    match classify(cap) {
        PaneReadiness::Dialog(Some(digit)) => assert_eq!(digit, 1),
        other => panic!("expected Dialog(Some(1)), got {other:?}"),
    }
}

#[test]
fn classify_returns_dialog_none_when_affirmative_option_is_not_found() {
    let cap = "WARNING: Claude Code running in Bypass Permissions mode\n\u{276f} 1. Maybe";
    assert_eq!(classify(cap), PaneReadiness::Dialog(None));
}

/// Spec scenario "First-run bypass acceptance dialog is answered, not
/// relaunched": the gate answers the dialog (selecting the affirmative
/// option by text) and, once the pane transitions to ready, returns `Ready`
/// without ever relaunching the CLI into the dialog.
#[test]
fn gate_answers_dialog_and_becomes_ready_without_relaunch() {
    let mut relaunches = 0;
    let mut answers = Vec::new();
    let mut polls = 0;
    let outcome = gate_pane_generic(
        test_budget(),
        claude_prompt_profile(),
        DEFAULT_DIALOG_MARKERS,
        || {
            polls += 1;
            if polls > 1 {
                Some("? for shortcuts".to_string())
            } else {
                Some(bypass_permissions_dialog())
            }
        },
        || relaunches += 1,
        |_| {},
        |digit| answers.push(digit),
    );
    assert_eq!(outcome, ReadinessOutcome::Ready);
    assert_eq!(answers, vec![2], "must answer with the affirmative digit");
    assert_eq!(relaunches, 0, "a dialog must never be relaunched");
}

/// Spec scenario "A pane stuck on an acceptance dialog is not reported
/// healthy": a dialog that is answered but never reaches `Ready` before the
/// budget elapses returns `DialogStuck`, not `FellBack` — and is never
/// relaunched.
#[test]
fn gate_reports_dialog_stuck_when_never_answered_ready() {
    let mut relaunches = 0;
    let mut answers = Vec::new();
    let outcome = gate_pane_generic(
        test_budget(),
        claude_prompt_profile(),
        DEFAULT_DIALOG_MARKERS,
        || Some(bypass_permissions_dialog()),
        || relaunches += 1,
        |_| {},
        |digit| answers.push(digit),
    );
    assert_eq!(outcome, ReadinessOutcome::DialogStuck);
    assert_eq!(answers, vec![2], "answered exactly once, not on every poll");
    assert_eq!(relaunches, 0, "a dialog must never be relaunched");
}

/// A dialog whose affirmative option cannot be located fails loudly
/// immediately, without waiting out the budget or relaunching.
#[test]
fn gate_reports_dialog_stuck_immediately_when_digit_unresolvable() {
    let mut relaunches = 0;
    let mut answers: Vec<u8> = Vec::new();
    let cap = "WARNING: Claude Code running in Bypass Permissions mode\n\u{276f} 1. Maybe";
    let outcome = gate_pane_generic(
        test_budget(),
        claude_prompt_profile(),
        DEFAULT_DIALOG_MARKERS,
        || Some(cap.to_string()),
        || relaunches += 1,
        |_| {},
        |digit| answers.push(digit),
    );
    assert_eq!(outcome, ReadinessOutcome::DialogStuck);
    assert!(answers.is_empty(), "no digit to answer with");
    assert_eq!(relaunches, 0);
}

/// Runs the launch gate on a pane launched for `cli_id` (running
/// `cli_command`) that shows `screen`, returning the outcome and the dialog
/// digits it answered.
fn gate_cli_on_screen(
    cli_id: &str,
    cli_command: &str,
    clis: &std::collections::HashMap<String, crate::config::CustomCli>,
    screen: &str,
) -> (ReadinessOutcome, Vec<u8>) {
    let mut answers = Vec::new();
    let outcome = gate_pane_with(
        test_budget(),
        &PaneCli {
            cli_id,
            cli_command,
            clis,
        },
        || Some(screen.to_string()),
        |_| {},
        |_| {},
        |digit| answers.push(digit),
    );
    (outcome, answers)
}

/// Spec scenario "Claude's dialogs are recognised for a Claude-family pane"
/// (`tmux-orchestration`): a custom entry declaring `family = "claude"`,
/// whose key differs from its command, has the trust dialog answered by its
/// affirmative option's text.
#[test]
fn a_claude_family_pane_answers_the_trust_dialog_from_its_provider() {
    let mut clis = std::collections::HashMap::new();
    clis.insert(
        "claude-oss".to_string(),
        crate::config::CustomCli {
            command: "claude".to_string(),
            display_name: None,
            submit_delay_ms: None,
            settings_path: None,
            approval_args: std::collections::HashMap::new(),
            prompt_profile: None,
            session_id_args: None,
            resume_args: None,
            mcp: None,
            headless_args: None,
            family: Some("claude".to_string()),
            args: None,
            sandbox: None,
            sandbox_args: None,
            inherit_operator_config: false,
        },
    );
    let screen = "Do you trust the files in this folder?\n\u{276f} 1. Yes, proceed\n  2. No, exit";
    let (_, answers) = gate_cli_on_screen("claude-oss", "claude", &clis, screen);
    assert_eq!(answers, vec![1]);
}

/// Spec scenario "A generic CLI keeps today's dialog handling": a
/// `generic`-family CLI inherits the embedded default dialogs, so the
/// bypass-permissions dialog is answered exactly as before.
#[test]
fn a_generic_pane_keeps_the_default_dialog_handling() {
    let (_, answers) = gate_cli_on_screen(
        "aider",
        "aider",
        &std::collections::HashMap::new(),
        &bypass_permissions_dialog(),
    );
    assert_eq!(answers, vec![2], "selects 'Yes, I accept' by text");
}

/// Spec scenario "A profile cannot declare a dialog": an override carrying
/// dialog-shaped text in every marker field it has still yields no dialog —
/// the profile has no dialog field, and the provider's set is compiled.
#[test]
fn a_profile_override_cannot_declare_a_dialog() {
    let heading = "Accept the custom terms?";
    let mut clis = std::collections::HashMap::new();
    clis.insert(
        "mycli".to_string(),
        crate::config::CustomCli {
            command: "mycli".to_string(),
            display_name: None,
            submit_delay_ms: None,
            settings_path: None,
            approval_args: std::collections::HashMap::new(),
            prompt_profile: Some(crate::config::CliPromptProfileOverride {
                approval_markers: Some(vec![heading.to_string()]),
                live_prompt_markers: Some(vec![heading.to_string()]),
                mode_interactive_markers: Some(vec![heading.to_string()]),
                ..Default::default()
            }),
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
    let screen = format!("{heading}\n\u{276f} 1. Yes, I accept\n  2. No");
    let (outcome, answers) = gate_cli_on_screen("mycli", "mycli", &clis, &screen);
    assert!(answers.is_empty(), "no dialog answered: {answers:?}");
    assert_eq!(outcome, ReadinessOutcome::FellBack);
}

/// Spec scenario "Unrecognised CLI acceptance dialog falls back to prior
/// behaviour": content that matches no known dialog marker falls back to the
/// existing indeterminate handling — `FellBack`, no relaunch, no answer.
#[test]
fn gate_falls_back_for_an_unrecognised_dialog() {
    let mut relaunches = 0;
    let mut answers: Vec<u8> = Vec::new();
    let outcome = gate_pane_generic(
        test_budget(),
        claude_prompt_profile(),
        DEFAULT_DIALOG_MARKERS,
        || Some("custom-cli: accept the new terms? [y/N]".to_string()),
        || relaunches += 1,
        |_| {},
        |digit| answers.push(digit),
    );
    assert_eq!(outcome, ReadinessOutcome::FellBack);
    assert!(answers.is_empty());
    assert_eq!(relaunches, 0);
}

// ---------------------------------------------------------------------------
// Runtime path behind the `CommandRunner` seam (code-analysis-refactor R3)
//
// The session/readiness/layout operations shell out to a live tmux server, so
// before the seam their argv and their success/failure branches were only
// reachable end-to-end. These assert the exact argv git-paw emits plus each
// documented reaction to tmux's output — no live server involved.
// ---------------------------------------------------------------------------

use crate::command_runner::CommandOutput;
use crate::command_runner::test_support::FakeCommandRunner;

/// A scripted tmux result: exit 0 with the given stdout.
fn ok_out(stdout: &str) -> CommandOutput {
    CommandOutput {
        success: true,
        code: Some(0),
        stdout: stdout.as_bytes().to_vec(),
        stderr: Vec::new(),
        ..Default::default()
    }
}

/// A scripted tmux result: exit 1 with the given stderr.
fn err_out(stderr: &str) -> CommandOutput {
    CommandOutput {
        success: false,
        code: Some(1),
        stdout: Vec::new(),
        stderr: stderr.as_bytes().to_vec(),
        ..Default::default()
    }
}

/// The argv of the single call the fake recorded.
fn only_call(fake: &FakeCommandRunner) -> (String, Vec<String>) {
    let calls = fake.calls();
    assert_eq!(calls.len(), 1, "expected exactly one tmux invocation");
    calls.into_iter().next().unwrap()
}

#[test]
fn is_session_alive_probes_has_session_and_maps_exit_status() {
    let alive = FakeCommandRunner::succeeding("");
    assert!(is_session_alive_with(&alive, "paw-proj").unwrap());
    assert_eq!(
        only_call(&alive),
        (
            "tmux".to_string(),
            vec![
                "has-session".to_string(),
                "-t".to_string(),
                "paw-proj".to_string()
            ]
        )
    );

    let gone = FakeCommandRunner::failing("can't find session");
    assert!(
        !is_session_alive_with(&gone, "paw-proj").unwrap(),
        "a non-zero has-session exit means the session is not alive"
    );
}

#[test]
fn is_session_alive_surfaces_a_spawn_failure_as_an_error() {
    let broken = FakeCommandRunner::scripted(|_, _| {
        Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "tmux missing",
        ))
    });
    let err = is_session_alive_with(&broken, "paw-proj").unwrap_err();
    assert!(
        matches!(&err, PawError::TmuxError(m) if m.contains("failed to run tmux")),
        "unexpected error: {err:?}"
    );
}

#[test]
fn session_liveness_distinguishes_alive_stale_and_indeterminate() {
    let alive = FakeCommandRunner::succeeding("");
    assert_eq!(
        session_liveness_with(&alive, "paw-proj"),
        SessionLiveness::Alive
    );

    let stale = FakeCommandRunner::failing("can't find session");
    assert_eq!(
        session_liveness_with(&stale, "paw-proj"),
        SessionLiveness::Stale
    );

    // A probe that could not run at all is NOT evidence the session died.
    let unspawnable = FakeCommandRunner::scripted(|_, _| {
        Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "tmux missing",
        ))
    });
    assert_eq!(
        session_liveness_with(&unspawnable, "paw-proj"),
        SessionLiveness::Indeterminate
    );
}

// --- Agent-pane liveness probe (GP-03c) -------------------------------------

/// A runner scripting `has-session` success and `list-panes` returning
/// `panes` (already formatted as
/// `"#{pane_index}|#{pane_current_command}|#{@paw_role}"` lines). A row with
/// an empty role models a session launched without border affordances, where
/// the probe falls back to the positional rule.
fn runner_with_panes(panes: &str) -> FakeCommandRunner {
    let panes = panes.to_string();
    FakeCommandRunner::scripted(move |_program, args| {
        if args.contains(&"list-panes") {
            Ok(CommandOutput {
                success: true,
                code: Some(0),
                stdout: panes.clone().into_bytes(),
                stderr: Vec::new(),
                ..Default::default()
            })
        } else {
            Ok(CommandOutput {
                success: true,
                code: Some(0),
                stdout: Vec::new(),
                stderr: Vec::new(),
                ..Default::default()
            })
        }
    })
}

#[test]
fn has_live_agent_pane_true_when_an_agent_pane_runs_its_cli() {
    let runner = runner_with_panes("0|bash|\n1|node|\n2|claude|\n");
    assert!(has_live_agent_pane_with(&runner, "paw-proj", 2));
}

#[test]
fn has_live_agent_pane_false_when_every_agent_pane_reverted_to_a_shell() {
    // Panes before the offset (supervisor/dashboard) are never consulted,
    // even if they run a non-shell process.
    let runner = runner_with_panes("0|bash|\n1|node|\n2|bash|\n3|zsh|\n");
    assert!(!has_live_agent_pane_with(&runner, "paw-proj", 2));
}

/// Roles, not pane indices, decide which panes are coding agents. `git paw
/// pause` kills the dashboard pane and tmux renumbers the rest, so the
/// surviving agent lands at index 0 — below `agent_pane_offset`. The probe
/// must still see it, or a paused session with a live agent reads as
/// "agent panes exited" and `start` tears it down.
#[test]
fn has_live_agent_pane_true_for_a_renumbered_agent_pane_after_pause() {
    let runner = runner_with_panes("0|node|feat/auth\n");
    assert!(has_live_agent_pane_with(&runner, "paw-proj", 1));
}

/// `[layout].border_affordances = false` must not cost liveness accuracy. The
/// builder labels every pane with `@paw_role` regardless (the option renders
/// nothing on its own), so after `git paw pause` kills the dashboard pane and
/// tmux renumbers the survivors, the probe still recognises the agent pane
/// that slid into the dashboard's index — the layout tmux reports is the one
/// asserted on here.
#[test]
fn affordances_off_panes_are_still_labelled_so_pause_renumbering_is_safe() {
    let layout =
        crate::surface::supervisor_layout(1, true, &crate::surface::GridSettings::default())
            .expect("layout");
    let dashboard = make_pane("dashboard", "/repo", "git-paw __dashboard");
    let agent = make_pane("feat/foo", "/tmp/wt", "claude");
    let session = build_supervisor_session(
        "sup-off",
        None,
        &dashboard,
        &[agent],
        layout,
        true,
        false, // border affordances OFF
        &[],
    )
    .expect("session builds");
    let cmds = session.command_strings();
    for role in ["dashboard", "feat/foo"] {
        assert!(
            cmds.iter()
                .any(|c| c.contains("@paw_role") && c.ends_with(role)),
            "an affordances-off session must still label its panes; missing {role}"
        );
    }

    // Post-pause: the dashboard pane is gone and the agent pane (which the
    // builder labelled above) has been renumbered down to index 0, below the
    // supervisor-mode agent offset.
    let runner = runner_with_panes("0|claude|feat/foo\n");
    assert!(has_live_agent_pane_with(
        &runner,
        "sup-off",
        crate::surface::SUPERVISOR_PANE_OFFSET
    ));
}

/// The dashboard and supervisor panes are infrastructure: a non-shell process
/// in one of them is never evidence that a coding agent is alive, whatever
/// index it sits at.
#[test]
fn has_live_agent_pane_ignores_dashboard_and_supervisor_roles() {
    let runner = runner_with_panes("0|node|supervisor\n1|node|dashboard\n2|bash|feat/auth\n");
    assert!(!has_live_agent_pane_with(&runner, "paw-proj", 2));
}

/// Each pane is classified on its own, so a mixed session — panes launched
/// before and after a `border_affordances` change — stays correct: a role-less
/// pane at or past the offset still falls back to the positional rule and can
/// prove the session alive, rather than being ignored because a sibling pane
/// happens to carry a role.
#[test]
fn has_live_agent_pane_true_for_a_roleless_pane_in_a_mixed_session() {
    let runner = runner_with_panes("0|node|dashboard\n1|bash|feat/auth\n2|claude|\n");
    assert!(has_live_agent_pane_with(&runner, "paw-proj", 1));
}

/// The positional fallback only applies to the role-less pane itself: one
/// below the offset is still not an agent.
#[test]
fn has_live_agent_pane_false_for_a_roleless_pane_below_the_offset() {
    let runner = runner_with_panes("0|claude|\n1|bash|feat/auth\n");
    assert!(!has_live_agent_pane_with(&runner, "paw-proj", 1));
}

#[test]
fn has_live_agent_pane_false_when_list_panes_fails() {
    let runner = FakeCommandRunner::failing("no server running");
    assert!(!has_live_agent_pane_with(&runner, "paw-proj", 2));
}

/// The pane probe is receipt-blind: a window with no coding-agent pane reads
/// as "agents exited". Whether that means an emptied session or one whose
/// panes were all closed is decided from the receipt
/// (`Session::reconcile_liveness`), not here.
#[test]
fn session_liveness_for_reports_agents_exited_when_no_agent_pane_is_left() {
    let now = SystemTime::now();
    let created_at = now - Duration::from_secs(120);
    for panes in [
        "0|node|dashboard\n",
        "0|node|dashboard\n1|node|supervisor\n",
        "0|node|\n",
    ] {
        let runner = runner_with_panes(panes);
        assert_eq!(
            session_liveness_for_with(&runner, "paw-proj", created_at, 1, now),
            SessionLiveness::AgentsExited,
            "panes {panes:?}"
        );
    }
}

/// One agent pane back at its shell beside the dashboard is "agents exited".
#[test]
fn an_agent_pane_at_its_shell_beside_the_dashboard_is_still_agents_exited() {
    let runner = runner_with_panes("0|node|dashboard\n1|zsh|feat/auth\n");
    let now = SystemTime::now();
    let created_at = now - Duration::from_secs(120);
    assert_eq!(
        session_liveness_for_with(&runner, "paw-proj", created_at, 1, now),
        SessionLiveness::AgentsExited
    );
}

/// Spec scenario "Exited agent panes are a distinct liveness outcome from an
/// absent session" — past the launch grace period, bare-shell agent panes give
/// [`SessionLiveness::AgentsExited`], not `Stale`.
#[test]
fn session_liveness_for_reports_agents_exited_when_all_agent_panes_are_bare_shells() {
    let runner = runner_with_panes("0|bash|\n1|node|\n2|bash|\n");
    let now = SystemTime::now();
    let created_at = now - Duration::from_secs(120);
    assert_eq!(
        session_liveness_for_with(&runner, "paw-proj", created_at, 2, now),
        SessionLiveness::AgentsExited
    );
}

/// Spec scenario "A session with at least one live agent pane remains
/// Active".
#[test]
fn session_liveness_for_reports_alive_when_an_agent_pane_is_live() {
    let runner = runner_with_panes("0|bash|\n1|node|\n2|claude|\n");
    let now = SystemTime::now();
    let created_at = now - Duration::from_secs(120);
    assert_eq!(
        session_liveness_for_with(&runner, "paw-proj", created_at, 2, now),
        SessionLiveness::Alive
    );
}

/// The probe tolerates the brief launch window: a just-created session with
/// no live agent pane yet is still reported alive, so it never flaps to
/// `Stale` before the CLI has had a chance to start.
#[test]
fn session_liveness_for_tolerates_the_launch_window() {
    let runner = runner_with_panes("0|bash|\n1|node|\n2|bash|\n");
    let now = SystemTime::now();
    let created_at = now - Duration::from_secs(2);
    assert_eq!(
        session_liveness_for_with(&runner, "paw-proj", created_at, 2, now),
        SessionLiveness::Alive
    );
}

/// A tmux session that does not exist at all stays `Stale` regardless of the
/// agent-pane check (the base `has-session` probe still gates everything) —
/// the absent-session half of the spec scenario "Exited agent panes are a
/// distinct liveness outcome from an absent session".
#[test]
fn session_liveness_for_reports_stale_when_the_session_does_not_exist() {
    let runner = FakeCommandRunner::failing("can't find session");
    let now = SystemTime::now();
    assert_eq!(
        session_liveness_for_with(&runner, "paw-proj", now, 2, now),
        SessionLiveness::Stale
    );
}

#[test]
fn attach_sends_attach_session_and_names_the_session_on_failure() {
    let ok = FakeCommandRunner::succeeding("");
    assert!(attach_with(&ok, "paw-proj").is_ok());
    assert_eq!(
        only_call(&ok),
        (
            "tmux".to_string(),
            vec![
                "attach-session".to_string(),
                "-t".to_string(),
                "paw-proj".to_string()
            ]
        )
    );

    let gone = FakeCommandRunner::failing("no such session");
    let err = attach_with(&gone, "paw-proj").unwrap_err();
    assert!(
        matches!(&err, PawError::TmuxError(m) if m.contains("paw-proj")),
        "the failure must name the session: {err:?}"
    );
}

#[test]
fn detach_client_targets_the_session_and_treats_no_clients_as_a_no_op() {
    let ok = FakeCommandRunner::succeeding("");
    assert!(detach_client_with(&ok, "paw-proj").is_ok());
    assert_eq!(
        only_call(&ok),
        (
            "tmux".to_string(),
            vec![
                "detach-client".to_string(),
                "-s".to_string(),
                "paw-proj".to_string()
            ]
        )
    );

    for benign in ["no clients attached", "no current client"] {
        let idempotent = FakeCommandRunner::failing(benign);
        assert!(
            detach_client_with(&idempotent, "paw-proj").is_ok(),
            "'{benign}' is the already-detached no-op case"
        );
    }

    let real = FakeCommandRunner::failing("  server exited unexpectedly  ");
    let err = detach_client_with(&real, "paw-proj").unwrap_err();
    assert!(
        matches!(&err, PawError::TmuxError(m) if m == "server exited unexpectedly"),
        "a genuine failure surfaces trimmed stderr: {err:?}"
    );
}

#[test]
fn kill_pane_addresses_session_window_pane_and_tolerates_a_missing_pane() {
    let ok = FakeCommandRunner::succeeding("");
    assert!(kill_pane_with(&ok, "paw-proj", 3).is_ok());
    assert_eq!(
        only_call(&ok),
        (
            "tmux".to_string(),
            vec![
                "kill-pane".to_string(),
                "-t".to_string(),
                "paw-proj:0.3".to_string()
            ]
        )
    );

    for benign in ["can't find pane", "no such pane", "pane not found"] {
        let idempotent = FakeCommandRunner::failing(benign);
        assert!(
            kill_pane_with(&idempotent, "paw-proj", 3).is_ok(),
            "'{benign}' is the already-gone no-op case"
        );
    }

    let real = FakeCommandRunner::failing("permission denied");
    assert!(kill_pane_with(&real, "paw-proj", 3).is_err());
}

#[test]
fn kill_pane_by_id_targets_the_pane_id_and_tolerates_a_missing_pane() {
    let ok = FakeCommandRunner::succeeding("");
    assert!(kill_pane_by_id_with(&ok, "%7").is_ok());
    assert_eq!(
        only_call(&ok),
        (
            "tmux".to_string(),
            vec!["kill-pane".to_string(), "-t".to_string(), "%7".to_string()]
        )
    );

    let gone = FakeCommandRunner::failing("can't find pane %7");
    assert!(
        kill_pane_by_id_with(&gone, "%7").is_ok(),
        "a pane that has already gone is an idempotent no-op"
    );
}

#[test]
fn kill_session_targets_the_session_and_surfaces_trimmed_stderr() {
    let ok = FakeCommandRunner::succeeding("");
    assert!(kill_session_with(&ok, "paw-proj").is_ok());
    assert_eq!(
        only_call(&ok),
        (
            "tmux".to_string(),
            vec![
                "kill-session".to_string(),
                "-t".to_string(),
                "paw-proj".to_string()
            ]
        )
    );

    let gone = FakeCommandRunner::failing("  can't find session: paw-proj\n");
    let err = kill_session_with(&gone, "paw-proj").unwrap_err();
    assert!(
        matches!(&err, PawError::TmuxError(m) if m == "can't find session: paw-proj"),
        "unexpected error: {err:?}"
    );
}

#[test]
fn list_panes_requests_the_id_path_format_and_parses_the_pairs() {
    let fake = FakeCommandRunner::scripted(|_, _| Ok(ok_out("%0 /repo\n%1 /repo/wt-a\n")));
    let panes = list_panes_with_paths_with(&fake, "paw-proj").unwrap();
    assert_eq!(
        panes,
        vec![
            ("%0".to_string(), "/repo".to_string()),
            ("%1".to_string(), "/repo/wt-a".to_string()),
        ]
    );
    assert_eq!(
        only_call(&fake),
        (
            "tmux".to_string(),
            vec![
                "list-panes".to_string(),
                "-t".to_string(),
                // The agent window, not the current one (the broker host has
                // its own window).
                "paw-proj:0".to_string(),
                "-F".to_string(),
                "#{pane_id} #{pane_current_path}".to_string(),
            ]
        )
    );
}

#[test]
fn list_panes_degrades_to_empty_when_the_session_or_server_is_gone() {
    for benign in ["can't find session", "no such window", "no server running"] {
        let fake = FakeCommandRunner::failing(benign);
        assert_eq!(
            list_panes_with_paths_with(&fake, "paw-proj").unwrap(),
            Vec::new(),
            "'{benign}' degrades to no live panes rather than failing"
        );
    }

    let real = FakeCommandRunner::failing("  bad -F format  ");
    let err = list_panes_with_paths_with(&real, "paw-proj").unwrap_err();
    assert!(
        matches!(&err, PawError::TmuxError(m) if m == "bad -F format"),
        "a genuine tmux failure still surfaces: {err:?}"
    );
}

#[test]
fn list_panes_skips_lines_without_a_space_separator() {
    let fake = FakeCommandRunner::scripted(|_, _| Ok(ok_out("%0 /repo\ngarbage\n\n%1 /repo/wt\n")));
    assert_eq!(
        list_panes_with_paths_with(&fake, "paw-proj").unwrap(),
        vec![
            ("%0".to_string(), "/repo".to_string()),
            ("%1".to_string(), "/repo/wt".to_string()),
        ]
    );
}

#[test]
fn resolve_session_name_returns_the_base_when_it_is_free() {
    // has-session fails => nothing occupies the name.
    let free = FakeCommandRunner::failing("can't find session");
    assert_eq!(
        resolve_session_name_with(&free, "proj").unwrap(),
        "paw-proj"
    );
}

#[test]
fn resolve_session_name_walks_past_occupied_names() {
    // `paw-proj` and `paw-proj-2` are taken; `paw-proj-3` is free.
    let fake = FakeCommandRunner::scripted(|_, args| {
        let target = args.last().copied().unwrap_or_default();
        if target == "paw-proj" || target == "paw-proj-2" {
            Ok(ok_out(""))
        } else {
            Ok(err_out("can't find session"))
        }
    });
    assert_eq!(
        resolve_session_name_with(&fake, "proj").unwrap(),
        "paw-proj-3"
    );
}

#[test]
fn resolve_session_name_gives_up_after_too_many_collisions() {
    // Every candidate is occupied.
    let all_taken = FakeCommandRunner::succeeding("");
    let err = resolve_session_name_with(&all_taken, "proj").unwrap_err();
    assert!(
        matches!(&err, PawError::TmuxError(m) if m.contains("too many session name collisions")),
        "unexpected error: {err:?}"
    );
}

#[test]
fn list_panes_with_indices_requests_the_index_path_format_and_parses_the_pairs() {
    let fake =
        FakeCommandRunner::scripted(|_, _| Ok(ok_out("0 /repo\n1 /repo/wt-a\n2 /repo/wt-b\n")));
    let panes = list_panes_with_indices_with(&fake, "paw-proj").unwrap();
    assert_eq!(
        panes,
        vec![
            (0, "/repo".to_string()),
            (1, "/repo/wt-a".to_string()),
            (2, "/repo/wt-b".to_string()),
        ]
    );
    assert_eq!(
        only_call(&fake),
        (
            "tmux".to_string(),
            vec![
                "list-panes".to_string(),
                "-t".to_string(),
                "paw-proj:0".to_string(),
                "-F".to_string(),
                "#{pane_index} #{pane_current_path}".to_string(),
            ]
        )
    );
}

#[test]
fn list_panes_with_indices_skips_malformed_lines_and_degrades_when_gone() {
    // A blank line, an unparseable index, an index with no path, and a path
    // with no index must not take the whole listing down with them.
    let fake =
        FakeCommandRunner::scripted(|_, _| Ok(ok_out("\nnotanumber /repo\n3\n4 \n5 /repo/wt\n")));
    assert_eq!(
        list_panes_with_indices_with(&fake, "paw-proj").unwrap(),
        vec![(5, "/repo/wt".to_string())]
    );

    for benign in ["can't find session", "no such window", "no server running"] {
        let gone = FakeCommandRunner::failing(benign);
        assert_eq!(
            list_panes_with_indices_with(&gone, "paw-proj").unwrap(),
            Vec::new(),
            "'{benign}' degrades to no live panes rather than failing"
        );
    }

    let real = FakeCommandRunner::failing("  bad -F format  ");
    let err = list_panes_with_indices_with(&real, "paw-proj").unwrap_err();
    assert!(
        matches!(&err, PawError::TmuxError(m) if m == "bad -F format"),
        "a genuine tmux failure still surfaces: {err:?}"
    );
}

#[test]
fn resolve_pane_id_matches_the_worktree_path_and_reports_none_otherwise() {
    let tmp = tempfile::tempdir().unwrap();
    let wt = tmp.path().join("wt-a");
    std::fs::create_dir(&wt).unwrap();
    let listing = format!("%0 /elsewhere\n%4 {}\n", wt.display());

    let fake = FakeCommandRunner::scripted(move |_, _| Ok(ok_out(&listing)));
    assert_eq!(
        resolve_pane_id_for_worktree_with(&fake, "paw-proj", &wt).unwrap(),
        Some("%4".to_string())
    );

    let none = FakeCommandRunner::scripted(|_, _| Ok(ok_out("%0 /elsewhere\n")));
    assert_eq!(
        resolve_pane_id_for_worktree_with(&none, "paw-proj", &wt).unwrap(),
        None,
        "no live pane for the worktree makes removal an idempotent no-op"
    );
}

#[test]
fn reconcile_reports_only_agents_whose_worktree_has_no_live_pane() {
    let tmp = tempfile::tempdir().unwrap();
    let live = tmp.path().join("wt-live");
    let dead = tmp.path().join("wt-dead");
    std::fs::create_dir(&live).unwrap();
    std::fs::create_dir(&dead).unwrap();

    let listing = format!("%1 {}\n", live.display());
    let fake = FakeCommandRunner::scripted(move |_, _| Ok(ok_out(&listing)));
    let agents = vec![
        ("feat/live".to_string(), live.clone()),
        ("feat/dead".to_string(), dead.clone()),
    ];
    assert_eq!(
        reconcile_agents_to_panes_with(&fake, "paw-proj", &agents).unwrap(),
        vec!["feat/dead".to_string()]
    );
}

#[test]
fn relaunch_clears_the_input_line_before_sending_the_cli_command() {
    let fake = FakeCommandRunner::succeeding("");
    relaunch_cli_into_pane(
        &fake,
        "paw-proj:0.2",
        "claude --dangerously-skip-permissions",
    );
    assert_eq!(
        fake.calls(),
        vec![
            (
                "tmux".to_string(),
                vec![
                    "send-keys".to_string(),
                    "-t".to_string(),
                    "paw-proj:0.2".to_string(),
                    "C-u".to_string(),
                ]
            ),
            (
                "tmux".to_string(),
                vec![
                    "send-keys".to_string(),
                    "-t".to_string(),
                    "paw-proj:0.2".to_string(),
                    "claude --dangerously-skip-permissions".to_string(),
                    "Enter".to_string(),
                ]
            ),
        ]
    );
}

#[test]
fn relaunch_swallows_tmux_failures_so_the_fallback_injection_proceeds() {
    let failing = FakeCommandRunner::failing("can't find pane");
    // Best-effort: no panic, and both sends are still attempted.
    relaunch_cli_into_pane(&failing, "paw-proj:0.9", "claude");
    assert_eq!(failing.calls().len(), 2);
}

#[test]
fn rebalance_queries_the_window_width_then_resizes_all_but_the_last_pane_in_a_row() {
    // 80 columns, 2 agents => one row of 2 panes; only the first is resized,
    // to (80 - 1 separator) / 2 = 39 columns.
    let fake = FakeCommandRunner::scripted(|_, args| {
        if args.first() == Some(&"display-message") {
            Ok(ok_out("80\n"))
        } else {
            Ok(ok_out(""))
        }
    });
    rebalance_agent_rows_with(
        &fake,
        "paw-proj",
        1,
        2,
        crate::surface::DEFAULT_AGENTS_PER_ROW,
    )
    .unwrap();

    let calls = fake.calls();
    assert_eq!(
        calls[0],
        (
            "tmux".to_string(),
            vec![
                "display-message".to_string(),
                "-p".to_string(),
                "-t".to_string(),
                "paw-proj:0".to_string(),
                "#{window_width}".to_string(),
            ]
        )
    );
    let resizes: Vec<Vec<String>> = calls[1..].iter().map(|(_, args)| args.clone()).collect();
    assert_eq!(
        resizes,
        vec![vec![
            "resize-pane".to_string(),
            "-t".to_string(),
            "paw-proj:0.1".to_string(),
            "-x".to_string(),
            "40".to_string(),
        ]],
        "exactly the panes agent_row_widths names are resized"
    );
}

#[test]
fn rebalance_is_a_no_op_when_the_window_is_gone() {
    let gone = FakeCommandRunner::failing("can't find window");
    rebalance_agent_rows_with(
        &gone,
        "paw-proj",
        1,
        3,
        crate::surface::DEFAULT_AGENTS_PER_ROW,
    )
    .unwrap();
    assert_eq!(
        gone.calls().len(),
        1,
        "only the width query runs; no pane is resized"
    );
}

#[test]
fn rebalance_is_a_no_op_for_a_single_agent() {
    let fake = FakeCommandRunner::scripted(|_, args| {
        if args.first() == Some(&"display-message") {
            Ok(ok_out("80\n"))
        } else {
            Ok(ok_out(""))
        }
    });
    rebalance_agent_rows_with(
        &fake,
        "paw-proj",
        1,
        1,
        crate::surface::DEFAULT_AGENTS_PER_ROW,
    )
    .unwrap();
    assert_eq!(
        fake.calls().len(),
        1,
        "a lone agent already spans the row; nothing to rebalance"
    );
}

// -----------------------------------------------------------------------
// Spec: safe-process-invocation — "Session names are sanitized to a
// tmux-safe form". Reproducing tests for the unsanitized-session-name bug:
// a project directory named `My Project` or `my.app` produced a session
// name tmux either refuses or whose `session:0.N` pane targets are
// ambiguous (`.` and `:` are tmux's window/pane separators).
// -----------------------------------------------------------------------

#[test]
fn awkward_project_names_yield_tmux_safe_session_names_and_pane_targets() {
    for (project, expected) in [
        ("My Project", "paw-My-Project"),
        ("my.app", "paw-my-app"),
        // Behavior-preserving: a well-formed name is byte-identical.
        ("git-paw", "paw-git-paw"),
    ] {
        let session = TmuxSessionBuilder::new(project)
            .add_pane(make_pane("main", "/tmp/wt0", "claude"))
            .add_pane(make_pane("feat/api", "/tmp/wt1", "codex"))
            .build()
            .unwrap();

        assert_eq!(session.name, expected, "project: {project}");
        assert!(
            !session
                .name
                .contains(|c: char| c == '.' || c == ':' || c.is_whitespace()),
            "session name '{}' must be a valid tmux target (no . : or whitespace)",
            session.name
        );

        // Every pane target derived from the name is unambiguous.
        let cmds = session.command_strings();
        for pane in 0..2 {
            let target = format!("{expected}:0.{pane}");
            assert!(
                cmds.iter().any(|c| c.contains(&target)),
                "pane target '{target}' missing from commands for project '{project}'"
            );
        }
    }
}

#[test]
#[serial_test::serial]
fn a_session_for_an_awkward_project_name_resolves_its_pane_targets() {
    // A `.` in the session name makes tmux read `paw-my.app` as
    // session `paw-my` + pane `app`, so `split-window`/`select-layout`
    // fail with "can't find pane: app" and the second pane is never
    // created. Sanitizing the name to `paw-my-app` fixes it.
    crate::test_support::assert_isolated();
    for project in ["my.app", "My Project"] {
        let session = TmuxSessionBuilder::new(project)
            .add_pane(make_pane("main", "/tmp", "echo one"))
            .add_pane(make_pane("feat/api", "/tmp", "echo two"))
            .build()
            .unwrap();
        let name = session.name.clone();
        cleanup_session(&name);

        session
            .execute()
            .unwrap_or_else(|e| panic!("project '{project}' must build a live session: {e}"));
        assert!(is_session_alive(&name).unwrap(), "project: {project}");

        // Each `session:0.N` target addresses a real pane.
        for pane in 0..2 {
            let target = format!("{name}:0.{pane}");
            let probe = std::process::Command::new("tmux")
                .args(["display-message", "-t", &target, "-p", "#{pane_index}"])
                .output()
                .expect("probe pane target");
            assert!(
                probe.status.success(),
                "pane target '{target}' did not resolve: {}",
                String::from_utf8_lossy(&probe.stderr)
            );
        }

        cleanup_session(&name);
    }
}

// -----------------------------------------------------------------------
// Spec: safe-process-invocation — "Paths interpolated into shell contexts
// are quoted". tmux expands `pipe-pane`'s argument as a format and through
// `strftime`, then runs it via `/bin/sh -c`, so each path is shell-quoted and
// its `#` and `%` doubled. The real-tmux halves of these scenarios live in
// `tests/session_recorder_tmux.rs`, which needs the built binary.
// -----------------------------------------------------------------------

/// The one `pipe-pane` command a session queues for `exe` and `log`.
fn pipe_pane_body(exe: &str, log: &str) -> String {
    let mut session = TmuxSessionBuilder::new("proj")
        .add_pane(make_pane("main", "/tmp/wt", "claude"))
        .build()
        .unwrap();
    session.pipe_pane("paw-proj:0.0", Path::new(exe), Path::new(log));
    let cmds = session.command_strings();
    let pipe = commands_containing(&cmds, "pipe-pane");
    assert_eq!(pipe.len(), 1);
    pipe[0].clone()
}

#[test]
fn pipe_pane_quotes_paths_and_escapes_format_characters() {
    for (exe, log, words) in [
        // Logging to a path with a space.
        (
            "/opt/bin/git-paw",
            "/repo/My Project/.git-paw/logs/main.cast",
            "'/opt/bin/git-paw' __record '/repo/My Project/.git-paw/logs/main.cast'",
        ),
        // Binary path with a space.
        (
            "/Users/me/My Tools/git-paw",
            "/repo/main.cast",
            "'/Users/me/My Tools/git-paw' __record '/repo/main.cast'",
        ),
        // Path containing a format character.
        (
            "/opt/bin/git-paw",
            "/repo/issue#2/%Y/main.cast",
            "'/opt/bin/git-paw' __record '/repo/issue##2/%%Y/main.cast'",
        ),
        // A single quote in a path.
        (
            "/opt/bin/git-paw",
            "/repo/it's/main.cast",
            r"'/opt/bin/git-paw' __record '/repo/it'\''s/main.cast'",
        ),
    ] {
        assert_eq!(
            pipe_pane_body(exe, log),
            format!(
                "tmux pipe-pane -o -t paw-proj:0.0 {words} --cols #{{pane_width}} --rows #{{pane_height}}"
            ),
        );
    }
}

/// Plain path is behavior-equivalent: with nothing to quote or escape, each
/// word is the bare path inside quotes, which the shell strips.
#[test]
fn pipe_pane_plain_paths_are_only_wrapped_in_quotes() {
    assert!(
        pipe_pane_body("/opt/bin/git-paw", "/repo/.git-paw/logs/r/main.cast")
            .contains("'/opt/bin/git-paw' __record '/repo/.git-paw/logs/r/main.cast' ")
    );
}

/// Every pane-less session drops the orchestrator actor marker from the
/// session environment before any agent pane is created.
#[test]
fn a_session_unsets_the_actor_marker_before_creating_panes() {
    let session = TmuxSessionBuilder::new("proj")
        .add_pane(make_pane("main", "/tmp/wt", "claude"))
        .add_pane(make_pane("second", "/tmp/wt2", "claude"))
        .build()
        .unwrap();
    let cmds = session.command_strings();
    let unset = cmds
        .iter()
        .position(|c| c == "tmux set-environment -t paw-proj -r GIT_PAW_ACTOR")
        .expect("the marker is unset");
    let first_split = cmds
        .iter()
        .position(|c| c.contains("split-window"))
        .expect("a second pane is split");
    assert!(unset < first_split, "{cmds:#?}");
}

// -- configurable grid columns (configurable-agent-grid 3.2) --

fn three_columns() -> crate::surface::GridSettings {
    crate::surface::GridSettings {
        agents_per_row: 3,
        ..crate::surface::GridSettings::default()
    }
}

/// Scenario "Configured columns change the row split": with three columns,
/// 7 agents open a new full-width row at agents 4 and 7 (panes 4 and 7, each
/// split off the pane before it), the height pass sizes the first pane of
/// each of the 3 agent rows to `50 / 3` percent, and no `swap-pane` is
/// emitted.
#[test]
fn three_columns_split_seven_agents_into_rows_of_three() {
    let layout = crate::surface::supervisor_layout(7, true, &three_columns()).expect("layout");
    let (dashboard, agents) = make_layout_panes(7);
    let cmds = build_supervisor_session("proj", None, &dashboard, &agents, layout, true, true, &[])
        .expect("session builds")
        .command_strings();

    let splits = commands_containing(&cmds, "split-window");
    let new_rows: Vec<&String> = splits.iter().filter(|c| c.contains("-v -f")).collect();
    assert_eq!(
        new_rows.len(),
        2,
        "two new rows below the first; got {splits:#?}"
    );
    for (prev_pane, worktree) in [(3, "/tmp/wt3"), (6, "/tmp/wt6")] {
        assert!(
            new_rows
                .iter()
                .any(|c| c.contains(&format!(":0.{prev_pane} ")) && c.ends_with(worktree)),
            "a row opens off pane {prev_pane} into {worktree}; got {new_rows:#?}"
        );
    }

    let heights: Vec<String> = commands_containing(&cmds, "resize-pane")
        .into_iter()
        .filter(|c| c.contains(" -y "))
        .collect();
    for pane in [1, 4, 7] {
        assert!(
            heights
                .iter()
                .any(|c| c.contains(&format!(":0.{pane} ")) && c.ends_with("16.7%")),
            "agent row starting at pane {pane} is 50/3 %; got {heights:#?}"
        );
    }
    assert!(
        !cmds.iter().any(|c| c.contains("swap-pane")),
        "no swap-pane is emitted"
    );
}

/// Scenario "Re-tile uses the recorded column count": with three recorded
/// columns, adding a fourth agent to three opens a second row off the last
/// pane instead of splitting the full row horizontally.
#[test]
fn add_with_three_columns_opens_a_new_row_at_the_fourth_agent() {
    let layout = crate::surface::layout_for(4, true, &three_columns()).expect("layout");
    let new_agent = make_pane("feat/fourth", "/tmp/wt4", "claude");
    let cmds = build_add_agent_commands("paw-x", &new_agent, 1, 3, layout, false).command_strings();
    let splits = commands_containing(&cmds, "split-window");
    assert_eq!(splits.len(), 1, "one split; got {splits:#?}");
    assert!(
        splits[0].contains("-v -f") && splits[0].contains(":0.3 "),
        "the fourth agent starts row 2 off pane 3; got {splits:#?}"
    );
    assert!(
        commands_containing(&cmds, "resize-pane")
            .iter()
            .any(|c| c.contains(":0.4 ") && c.ends_with("25%")),
        "the new row is half the agent area; got {cmds:#?}"
    );
}

/// The remove re-tile sizes each row's first pane counted in the recorded
/// columns: 4 survivors in rows of three start their rows at panes 1 and 4.
#[test]
fn remove_retile_with_three_columns_targets_each_rows_first_pane() {
    let layout = crate::surface::layout_for(4, true, &three_columns()).expect("layout");
    let cmds = build_remove_retile_commands("paw-x", 1, 4, layout).command_strings();
    let rows: Vec<String> = commands_containing(&cmds, "resize-pane")
        .into_iter()
        .filter(|c| !c.contains(":0.0 "))
        .collect();
    assert_eq!(rows.len(), 2, "two agent rows; got {rows:#?}");
    assert!(
        rows[0].contains(":0.1 ") && rows[1].contains(":0.4 "),
        "got {rows:#?}"
    );
}

/// The equal-width rebalance splits each row by the recorded column count:
/// with three columns, 5 agents in a 302-column window are a row of three
/// (two resized to 100 columns) and a row of two, whose 301 usable columns
/// split 151/150.
#[test]
fn row_widths_follow_the_column_count() {
    assert_eq!(
        agent_row_widths(302, 1, 5, 3),
        vec![(1, 100), (2, 100), (4, 151)]
    );
}

/// A wide row sizes each in-row split for the panes still to come, so the
/// split pane keeps one equal share instead of halving. A row of 12 on the
/// 480-column canvas has 39-column shares: the first split gives the new
/// pane 11 shares and their separators (439 columns), the last one share (39).
#[test]
fn in_row_splits_leave_one_share_in_the_split_pane() {
    let grid = crate::surface::GridSettings {
        agents_per_row: 12,
        ..crate::surface::GridSettings::default()
    };
    let layout = crate::surface::supervisor_layout(12, true, &grid).expect("layout");
    let (dashboard, agents) = make_layout_panes(12);
    let cmds = build_supervisor_session("proj", None, &dashboard, &agents, layout, true, true, &[])
        .expect("session builds")
        .command_strings();
    let sizes: Vec<String> = commands_containing(&cmds, "split-window -h")
        .iter()
        .filter_map(|c| {
            let mut words = c.split_whitespace();
            words.find(|w| *w == "-l")?;
            words.next().map(str::to_string)
        })
        .collect();
    assert_eq!(
        sizes,
        [
            "439", "399", "359", "319", "279", "239", "199", "159", "119", "79", "39"
        ],
        "got {cmds:#?}"
    );
}

/// Very wide rows still size every in-row split: at 120 per row the shares
/// are 3 columns, so each split leaves the split pane 3 columns and the last
/// split creates a 3-column pane — where a percentage would round to 100%.
#[test]
fn a_very_wide_row_sizes_every_split_in_columns() {
    let grid = crate::surface::GridSettings {
        max_agents: 120,
        agents_per_row: 120,
        ..Default::default()
    };
    let layout = crate::surface::supervisor_layout(120, true, &grid).expect("layout");
    let (dashboard, agents) = make_layout_panes(120);
    let cmds = build_supervisor_session("proj", None, &dashboard, &agents, layout, true, true, &[])
        .expect("session builds")
        .command_strings();
    let sizes: Vec<usize> = commands_containing(&cmds, "split-window -h")
        .iter()
        .filter_map(|c| {
            let mut words = c.split_whitespace();
            words.find(|w| *w == "-l")?;
            words.next()?.parse().ok()
        })
        .collect();
    assert_eq!(sizes.len(), 119, "one sized split per pane after the first");
    assert_eq!(
        sizes.first(),
        Some(&(119 * 4 - 1)),
        "the first split keeps one share"
    );
    assert_eq!(sizes.last(), Some(&3), "the last split creates one share");
    assert!(
        sizes.windows(2).all(|w| w[0] == w[1] + 4),
        "each split leaves the split pane one 3-column share and a separator"
    );
}

/// The liveness rule: a foreground process outside the shell names is a live
/// agent; a shell (with or without surrounding whitespace) is not.
#[test]
fn liveness_rule_reads_process_names() {
    let cases = [
        ("claude", true),
        ("node", true),
        ("opencode", true),
        ("python3", true),
        ("bash", false),
        ("zsh", false),
        ("sh", false),
        ("dash", false),
        ("fish", false),
        ("ksh", false),
        ("csh", false),
        ("tcsh", false),
        (" zsh ", false),
    ];
    for (name, live) in cases {
        assert_eq!(super::is_live_agent_process(name), live, "{name:?}");
    }
}

// ---------------------------------------------------------------------------
// Start-up notices and blocking dialogs (tmux-orchestration, synthetic data)
// ---------------------------------------------------------------------------

mod startup_dialogs {
    use super::*;
    use crate::agent_cli::{BlockingMarker, NoticeMarker};
    use crate::terminal::Key;
    use crate::tmux::readiness::{StartupData, gate_pane_startup};
    use std::cell::RefCell;

    const NOTICE: &[NoticeMarker] = &[NoticeMarker {
        heading: "What's new in 9.9",
        dismiss: Key::Escape,
    }];
    const BLOCKING: &[BlockingMarker] = &[BlockingMarker {
        heading: "Free usage limit reached",
    }];

    #[derive(Default)]
    struct Log {
        keys: Vec<Key>,
        answers: Vec<u8>,
        relaunches: usize,
    }

    /// Runs the gate over `screens` (the last repeats) with the synthetic
    /// notice and blocking dialog, recording every action.
    fn gate(screens: &[&str]) -> (ReadinessOutcome, Log) {
        let log = RefCell::new(Log::default());
        let queue = RefCell::new(screens.iter().map(ToString::to_string).collect::<Vec<_>>());
        let outcome = gate_pane_startup(
            test_budget(),
            claude_prompt_profile(),
            DEFAULT_DIALOG_MARKERS,
            StartupData {
                notices: NOTICE,
                blocking: BLOCKING,
            },
            || {
                let mut q = queue.borrow_mut();
                Some(if q.len() > 1 {
                    q.remove(0)
                } else {
                    q[0].clone()
                })
            },
            || log.borrow_mut().relaunches += 1,
            |_| {},
            |d| log.borrow_mut().answers.push(d),
            |k| log.borrow_mut().keys.push(k),
        );
        (outcome, log.into_inner())
    }

    /// Spec scenario "A notice is dismissed and the boot block follows": the
    /// key goes once, nothing else is sent, and readiness follows (the caller
    /// injects the boot block only on `Ready`).
    #[test]
    fn a_notice_is_dismissed_then_ready() {
        let (outcome, log) = gate(&["What's new in 9.9\n  press esc", "? for shortcuts"]);
        assert_eq!(outcome, ReadinessOutcome::Ready);
        assert_eq!(log.keys, [Key::Escape]);
        assert!(log.answers.is_empty() && log.relaunches == 0);
    }

    /// Spec scenario "A notice that does not clear fails the launch".
    #[test]
    fn a_notice_that_does_not_clear_fails() {
        let (outcome, log) = gate(&["What's new in 9.9"]);
        assert_eq!(outcome, ReadinessOutcome::DialogStuck);
        assert_eq!(log.keys, [Key::Escape], "sent exactly once");
        let err = crate::commands::launch::dialog_stuck_result(
            &outcome,
            &crate::domain::SessionName::from_recorded("paw-x".to_string()),
            2,
            "opencode",
        )
        .unwrap_err()
        .to_string();
        assert!(
            err.contains("pane 2") && err.contains("tmux attach -t paw-x"),
            "{err}"
        );
    }

    /// Spec scenario "A notice drawn over the ready screen still comes first".
    #[test]
    fn a_notice_over_the_ready_screen_comes_first() {
        let (outcome, log) = gate(&["? for shortcuts\nWhat's new in 9.9", "? for shortcuts"]);
        assert_eq!(outcome, ReadinessOutcome::Ready);
        assert_eq!(log.keys, [Key::Escape]);
    }

    /// Spec scenario "A blocking dialog is never answered".
    #[test]
    fn a_blocking_dialog_is_never_answered() {
        let (outcome, log) =
            gate(&["  Free usage limit reached. Upgrade to continue.\n? for shortcuts"]);
        let line = "Free usage limit reached. Upgrade to continue.";
        assert_eq!(outcome, ReadinessOutcome::Blocked(line.to_string()));
        assert!(log.keys.is_empty() && log.answers.is_empty() && log.relaunches == 0);
        let err = crate::commands::launch::dialog_stuck_result(
            &outcome,
            &crate::domain::SessionName::from_recorded("paw-x".to_string()),
            1,
            "opencode",
        )
        .unwrap_err()
        .to_string();
        assert!(
            err.contains("reports it is unavailable") && err.contains(line),
            "{err}"
        );
    }

    /// Spec scenarios "Another CLI's notice text is not acted on" and "A
    /// profile cannot declare a notice": a family that declares no notice,
    /// even with a profile override carrying the notice's text, gets no key.
    #[test]
    fn notice_text_without_provider_data_is_not_acted_on() {
        let mut clis = std::collections::HashMap::new();
        clis.insert(
            "claude-oss".to_string(),
            crate::config::CustomCli {
                command: "claude".to_string(),
                prompt_profile: Some(crate::config::CliPromptProfileOverride {
                    readiness_markers: Some(vec!["What's new in 9.9".to_string()]),
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
        for cli_id in ["claude", "claude-oss", "aider"] {
            let keys = RefCell::new(Vec::new());
            let _ = crate::tmux::readiness::gate_pane_with_dismiss(
                test_budget(),
                &crate::tmux::readiness::pane_cli(cli_id, cli_id, &clis),
                || Some("What's new in 9.9\nFree usage limit reached".to_string()),
                |_| {},
                |_| {},
                |_| {},
                |k| keys.borrow_mut().push(k),
            );
            assert!(keys.borrow().is_empty(), "{cli_id}: {:?}", keys.borrow());
        }
    }
}
