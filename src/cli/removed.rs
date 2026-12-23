//! What replaces each removed v0.23.0 command, and each later release's
//! command: one line, exit 2.

use std::ffi::OsString;

use crate::error::PawError;

const HARNESS: &str = "start agents with your harness's own worktree or background command (see https://bearicorn.github.io/git-paw/user-guide/harness-hooks.html), and point the session at `git paw help agents`";

/// The replacement for a command this release doesn't have.
pub fn replacement(name: &str) -> Option<String> {
    let s = match name {
        "start" => format!(
            "`git paw start` is gone: {HARNESS}; land their branches with `git paw land`. `git paw orchestrate` opens an orchestrator session once a release ships it"
        ),
        "finish" => "`git paw finish` is now `git paw land`, then `git paw clean`".into(),
        "purge" => "`git paw purge` is now `git paw clean --all`".into(),
        "forget" => "`git paw forget` is gone with tmux sessions: `git paw clean` removes worktrees, and `git paw doctor --fix` clears what v0.23.0 left behind".into(),
        "pause" => "`git paw pause` is gone: v0.24.0 starts no agents, and v0.25.0's headless workers save and resume on their own".into(),
        "add" => format!(
            "`git paw add` comes back in v0.25.0, for tasks in a run; until then {HARNESS}, and `git paw provision` sets up the worktree"
        ),
        "remove" => "`git paw remove` comes back in v0.25.0; until then stop the agent in your harness and run `git paw provision --remove <path> --delete`".into(),
        "attach" => "`git paw attach` comes back in v0.25.0; until then open your agent in the branch's worktree".into(),
        "stop" => "`git paw stop` comes back in v0.25.0, for a run; v0.24.0 starts no agents, so stop them in your harness".into(),
        "run" | "logs" | "wait" | "answer" | "instruct" => {
            format!("`git paw {name}` comes in v0.25.0, with unattended runs; until then {HARNESS}")
        }
        "orchestrate" => format!("`git paw orchestrate` comes in a later release; until then {HARNESS}"),
        "mcp" => "`git paw mcp` comes back in v0.25.x as a thin server over the new commands; a desktop app's own file and git tools cover v0.23.0's tools".into(),
        "list-clis" | "add-cli" | "remove-cli" | "setup-cli" => {
            format!("`git paw {name}` is gone: from v0.25.0 agents are config (`[agents.*]` and presets), with nothing built in")
        }
        "delegate" => "`git paw delegate` is gone: v0.25.0 brings `git paw add --prompt <text> --worker <agent>`, a one-off task on any agent".into(),
        "approvals" => "`git paw approvals` is gone: v0.25.0's `git paw logs --summary` counts denied actions per run".into(),
        "selftest" => "`git paw selftest` is gone: `git paw doctor` checks git, the config and its commands".into(),
        "dashboard" | "broker" | "broker-url" | "authority" | "record" | "replay" | "prompt-profile"
        | "send" | "capture-fixture" | "pane" | "sweep" => format!(
            "`git paw {name}` is gone with tmux and the broker; https://bearicorn.github.io/git-paw/user-guide/migration.html says what replaces each part"
        ),
        _ => return None,
    };
    Some(s)
}

/// The refusal for an unknown command line.
pub fn refusal(words: &[OsString]) -> PawError {
    let name = words
        .first()
        .map(|w| w.to_string_lossy().into_owned())
        .unwrap_or_default();
    match replacement(&name) {
        Some(msg) => PawError::refused(msg),
        None => PawError::refused(format!("unknown command `{name}`; run `git paw --help`")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_v023_command_names_its_replacement() {
        for name in [
            "start",
            "finish",
            "purge",
            "forget",
            "pause",
            "add",
            "remove",
            "attach",
            "stop",
            "list-clis",
            "add-cli",
            "remove-cli",
            "setup-cli",
            "dashboard",
            "broker",
            "delegate",
            "replay",
            "approvals",
            "mcp",
            "selftest",
            "record",
            "pane",
            "send",
        ] {
            let msg = replacement(name).unwrap_or_else(|| panic!("{name} has no replacement"));
            assert!(msg.contains('`'), "{name}: {msg}");
        }
        assert!(replacement("finish").unwrap().contains("git paw land"));
        assert!(replacement("purge").unwrap().contains("clean --all"));
    }

    #[test]
    fn unknown_commands_exit_2() {
        assert_eq!(refusal(&[OsString::from("frobnicate")]).code(), 2);
        assert_eq!(refusal(&[OsString::from("start")]).code(), 2);
    }
}
