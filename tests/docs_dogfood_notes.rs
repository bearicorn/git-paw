//! Content tests for the dogfood notes in the user guide: the approve ask rule
//! (`supervisor.md`), replacing a stopped empty session and reading a kept
//! branch (`session-lifecycle.md`), and the `OpenSpec` telemetry opt-out
//! (`spec-driven-launch.md`). Each pins a short phrase, so a later edit or
//! reorganisation of a page fails here instead of dropping the note.

use std::fs;
use std::path::Path;

/// The guide page `name` under `docs/src/user-guide/`.
fn page(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("docs/src/user-guide")
        .join(name);
    fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

/// The section of `name` opened by the heading line `heading`, up to the next
/// heading of the same or a higher level, whitespace-collapsed and lower-cased
/// so phrase checks survive line wrapping.
fn section(name: &str, heading: &str) -> String {
    let text = page(name);
    let level = heading.chars().take_while(|c| *c == '#').count();
    let mut out = Vec::new();
    let mut inside = false;
    let mut in_fence = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
        }
        if !in_fence && line.starts_with('#') {
            let this = line.chars().take_while(|c| *c == '#').count();
            if inside && this <= level {
                break;
            }
            if line.trim() == heading {
                inside = true;
            }
        }
        if inside {
            out.push(line);
        }
    }
    assert!(!out.is_empty(), "{name} has a `{heading}` section");
    out.join(" ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Collapsed, lower-cased text split at `. ` sentence boundaries.
fn sentences(text: &str) -> Vec<String> {
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
        .split(". ")
        .map(str::to_string)
        .collect()
}

/// A sentence that forbids what it names.
fn forbids(sentence: &str) -> bool {
    sentence.contains("never") || sentence.contains("do not")
}

// skill-agent: every tmux command the supervisor guide tells the reader to run
// carries the `command` prefix, and the guide says why once.
#[test]
fn supervisor_guide_prefixes_tmux_commands() {
    let text = page("supervisor.md");
    let mut prose = String::new();
    let mut in_fence = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
        } else if in_fence {
            assert!(
                !line.trim().starts_with("tmux "),
                "a code-block tmux command lacks the `command` prefix: {line}"
            );
        } else {
            prose.push_str(line);
            prose.push('\n');
        }
    }
    for sentence in sentences(&prose) {
        let unprefixed = sentence
            .split('`')
            .skip(1)
            .step_by(2)
            .any(|span| span.starts_with("tmux "));
        assert!(
            !unprefixed || forbids(&sentence),
            "an inline tmux command lacks the `command` prefix: {sentence}"
        );
    }
    let s = section(
        "supervisor.md",
        "## Resolve Pane to Agent via `pane_current_path`",
    );
    assert!(s.contains("command tmux display-message"));
    assert!(s.contains("command tmux list-panes"));
    assert!(s.contains("bypasses a shell alias or function named `tmux`"));
    assert!(s.contains("oh-my-zsh"));
}

// skill-agent / Scenario: Neither text suggests allowing approve
#[test]
fn supervisor_guide_names_the_approve_ask_rule() {
    let s = section("supervisor.md", "### The explicit approve action");
    assert!(s.contains("**ask** rule for `sweep.sh approve`"));
    assert!(s.contains("git paw setup-cli"));
    assert!(s.contains("(cli-setup.md)"));
    assert!(!s.contains("permissions.allow"));
    for sentence in sentences(&s) {
        if sentence.contains("approve") && sentence.contains("allow") {
            assert!(
                forbids(&sentence),
                "approve is paired with an allow outside a prohibition: {sentence}"
            );
        }
    }
}

// skill-agent / Scenario: The guide gives the way past a refused purge
#[test]
fn session_lifecycle_replaces_a_stopped_empty_session_without_purge() {
    let s = section("session-lifecycle.md", "### Refilling an emptied session");
    assert!(s.contains("needs no `git paw purge`"));
    assert!(s.contains("`git paw start --specs …`"));
    assert!(s.contains("refuses `git paw purge --force`"));
}

// skill-agent / Scenario: The guide explains the kept line as a signal
#[test]
fn session_lifecycle_reads_a_kept_branch_as_not_landed() {
    let s = section(
        "session-lifecycle.md",
        "### `git paw remove` — detach a single agent",
    );
    let safety = s
        .find("**branch safety:**")
        .expect("the branch-safety step");
    let note = s[safety..]
        .find("a `kept branch` line is also a signal")
        .map(|i| &s[safety + i..])
        .expect("the kept-branch note in the branch-safety step");
    assert!(note.contains("believed merged"));
    assert!(note.contains("not in <branch>"));
    assert!(note.contains("did not land"));
    assert!(note.contains("committed after it"));
}

// spec-providers / Scenario: The guide names the opt-out variable
// spec-providers / Scenario: The advice reaches worker panes
#[test]
fn spec_driven_launch_documents_the_openspec_telemetry_opt_out() {
    let s = section("spec-driven-launch.md", "### OpenSpec Format (default)");
    assert!(s.contains("openspec_telemetry=0"));
    assert!(s.contains("`openspec` cli"));
    assert!(s.contains("git-paw, which sends none"));
    assert!(s.contains("shell profile"));
    assert!(s.contains("worker panes"));
    assert!(s.contains("https://github.com/fission-ai/openspec"));
}

// skill-agent / Scenario: The guide names forget for an emptied stopped session
#[test]
fn session_lifecycle_names_forget_for_an_emptied_stopped_session() {
    let s = section("session-lifecycle.md", "### Refilling an emptied session");
    assert!(s.contains("when no new wave follows"));
    assert!(s.contains("`git paw forget` drops a stopped session that records no agents"));
    assert!(s.contains("keeps every worktree and branch"));
}
