//! Skill-content assertions for the `coding-agent-commit-discipline` change.
//!
//! These are WHEN-the-skill-is-read / THEN-the-prose-SHALL-state requirements
//! pinning three pieces of commit-discipline guidance into the bundled skills so
//! a future edit can't silently regress them:
//!
//! - the **stand-by-after-commit** protocol in `coordination.md`
//!   (`Coordination skill — stand-by after final commit`),
//! - the **releasable-unit + amend-fixups** commit-cadence guidance in
//!   `coordination.md` (`releasable-unit commit discipline with amend fixups`),
//! - the **commit-message-format deferral** to the project's `AGENTS.md`
//!   (`Coordination skill defers commit-message format to the project AGENTS.md`),
//! - the **supervisor cross-reference** in `supervisor.md`
//!   (`supervisor relies on agents standing by` post-commit).

fn coordination_skill() -> String {
    git_paw::skills::bundled_package("coordination")
        .map(|p| p.skill_md.content.to_string())
        .expect("coordination.md is at the expected path")
}

fn supervisor_skill() -> String {
    git_paw::skills::bundled_package("orchestrator")
        .map(git_paw::skills::package_text)
        .expect("orchestrator.md is at the expected path")
}

/// Extract the section starting at `heading` and running until the next
/// top-level (`### `) heading, lower-cased with whitespace collapsed so
/// substring scans are robust to line wrapping.
fn section_after(skill: &str, heading: &str) -> String {
    let start = skill
        .find(heading)
        .unwrap_or_else(|| panic!("skill has a `{heading}` section"));
    let rest = &skill[start..];
    let end = rest[1..].find("\n### ").map_or(rest.len(), |idx| idx + 1);
    rest[..end]
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

// ---------------------------------------------------------------------------
// 3.1 — Stand-by after the final commit
// ---------------------------------------------------------------------------

// Requirement: Coordination skill — stand-by after final commit /
// Scenario: Coordination skill instructs standing by after the final commit.
#[test]
fn coordination_instructs_standby_after_final_commit() {
    let section = section_after(
        &coordination_skill(),
        "### Terminal action: commit then publish, never archive",
    );
    assert!(
        section.contains("stand by"),
        "Terminal action section must tell the agent to stand by after the final commit"
    );
    // What the agent waits *for*: all three supervisor messages.
    for msg in ["agent.verified", "agent.feedback", "agent.intent"] {
        assert!(
            section.contains(msg),
            "stand-by guidance must name `{msg}` as something the agent waits for"
        );
    }
}

// Requirement: Coordination skill — stand-by after final commit /
// Scenario: Stand-by protocol forbids self-verify and self-archive.
#[test]
fn standby_forbids_self_verify_and_archive_in_generic_terms() {
    let section = section_after(
        &coordination_skill(),
        "### Terminal action: commit then publish, never archive",
    );
    assert!(
        section.contains("shall not verify or archive"),
        "stand-by guidance must state the agent SHALL NOT verify or archive the change"
    );
    // The always-rendered Terminal-action prose stays engine-generic: the
    // `/opsx:*` literals live ONLY inside the `opsx-role-gating` sentinel
    // block below it, which is stripped for non-OpenSpec backends.
    assert!(
        !section.contains("/opsx:"),
        "un-gated Terminal-action prose must not name /opsx:* commands"
    );
    // Cross-references the supervisor-only guidance rather than re-deriving
    // its own enforcement. (Must NOT reproduce the literal `Commands you must
    // not run` heading, which lives inside the `opsx-role-gating` sentinel
    // block stripped for non-OpenSpec backends.)
    assert!(
        section.contains("orchestrator-only"),
        "stand-by guidance must cross-reference the orchestrator-only rule"
    );
}

// ---------------------------------------------------------------------------
// 3.2 — Releasable-unit commit discipline with amend fixups
// ---------------------------------------------------------------------------

fn commit_cadence_section() -> String {
    section_after(&coordination_skill(), "### Commit cadence")
}

// Scenario: Commit cadence requires each commit to be a releasable unit.
#[test]
fn commit_cadence_requires_releasable_units() {
    let section = commit_cadence_section();
    assert!(
        section.contains("must build and pass its own gates"),
        "Commit cadence must state each commit builds and passes its own gates"
    );
    assert!(
        section.contains("releasable unit"),
        "Commit cadence must describe a commit as a releasable unit"
    );
}

// Scenario: Commit cadence prefers amend for just-made-commit fixups.
#[test]
fn commit_cadence_prefers_amend_for_just_made_fixups() {
    let section = commit_cadence_section();
    assert!(
        section.contains("git commit --amend"),
        "Commit cadence must mention `git commit --amend` for fixups"
    );
    assert!(
        section.contains("micro-commit"),
        "Commit cadence must contrast amend against a separate micro-commit"
    );
}

// Scenario: Commit cadence forbids amending verified or earlier commits.
#[test]
fn commit_cadence_forbids_amending_verified_or_earlier_commits() {
    let section = commit_cadence_section();
    assert!(
        section.contains("already been verified") || section.contains("already-verified"),
        "Commit cadence must forbid amending an already-verified commit"
    );
    assert!(
        section.contains("earlier commit from a previous group")
            || section.contains("earlier commit"),
        "Commit cadence must forbid amending an earlier commit from a previous group"
    );
}

// ---------------------------------------------------------------------------
// 3.3 — Commit-message-format deferral to the project AGENTS.md
// ---------------------------------------------------------------------------

// Scenario: Coordination skill defers commit-message format to the project AGENTS.md.
#[test]
fn commit_cadence_defers_message_format_to_project_agents_md() {
    let section = commit_cadence_section();
    assert!(
        section.contains("commit-message conventions"),
        "Commit cadence must defer to the project's commit-message conventions"
    );
    assert!(
        section.contains("agents.md"),
        "Commit cadence must reference the project's AGENTS.md for message format"
    );
    // The de-opinionated prose must NOT mandate a specific format. The removed
    // prescription read "Use the project's conventional-commit prefix per group";
    // assert it is gone and that the skill explicitly disclaims mandating a format.
    assert!(
        !section.contains("use the project's conventional-commit prefix"),
        "the mandatory Conventional-Commits prescription must be removed"
    );
    assert!(
        section.contains("does not mandate"),
        "Commit cadence must state it does not mandate a commit-message format"
    );
    // Commit-message format now defers ENTIRELY to the project's `AGENTS.md`:
    // the bundled skill SHALL NOT present a Conventional-Commits prefix as
    // git-paw's example, default, or recommendation. Any commit example shown
    // uses a format-neutral subject. (Conventional Commits is git-paw's own repo
    // convention; it lives in git-paw's injected `AGENTS.md`, not the export.)
    let has_conventional_prefix = ["feat(", "fix(", "docs(", "test(", "chore("]
        .iter()
        .any(|p| section.contains(p));
    assert!(
        !has_conventional_prefix,
        "Commit cadence must NOT present a Conventional-Commits prefix (feat(/fix(/…) — \
         it defers message format to the project's AGENTS.md and uses only \
         format-neutral commit examples"
    );
}

// ---------------------------------------------------------------------------
// 3.4 — Supervisor cross-reference (supervisor relies on agents standing by)
// ---------------------------------------------------------------------------

// Requirement: Reliable commit-cadence nudge /
// Scenario: Skill states the supervisor relies on agents standing by post-commit.
#[test]
fn supervisor_states_it_verifies_and_archives_post_commit() {
    let skill = supervisor_skill().to_lowercase();
    assert!(
        skill.contains("standing by"),
        "supervisor skill must state the workflow depends on agents standing by"
    );
    // The supervisor — not the agent — runs verify/archive after the final commit.
    assert!(
        skill.contains("/opsx:verify") && skill.contains("/opsx:archive"),
        "supervisor skill must name /opsx:verify and /opsx:archive as the supervisor's job"
    );
    assert!(
        skill.contains("orchestrator, not the agent") || skill.contains("not the agent"),
        "supervisor skill must state the supervisor (not the agent) verifies/archives"
    );
    // Cross-references the agent-side stand-by protocol in coordination.md.
    assert!(
        skill.contains("coordination.md"),
        "supervisor skill must cross-reference the coordination.md stand-by protocol"
    );
}

// ---------------------------------------------------------------------------
// verification-lifecycle — change complete and the freeze
// ---------------------------------------------------------------------------

fn terminal_action() -> String {
    section_after(
        &coordination_skill(),
        "### Terminal action: commit then publish, never archive",
    )
}

// Requirement: Coordination skill — stand-by after final commit /
// Scenario: The skill names done as the change-complete signal.
#[test]
fn coordination_names_done_as_the_change_complete_signal() {
    let section = terminal_action();
    assert!(
        section.contains(r#"agent.artifact { status: "done" }"#),
        "the skill must name the done artifact as the change-complete signal"
    );
    assert!(
        section.contains("for code changes and code-less work alike"),
        "done must be published for code changes too"
    );
    assert!(
        section.contains("artifact"),
        "the skill must point at the helper's artifact subcommand"
    );
    assert!(
        section.contains("not** the change-complete signal")
            || section.contains("not the change-complete signal"),
        "the automatic committed artifact must not be described as the done signal"
    );
    assert!(
        !section.contains("canonical \"done\" signal"),
        "the committed event is no longer called the done signal"
    );
    assert!(
        section.contains("do not start work the orchestrator did not route to you"),
        "stand-by must forbid unrouted work"
    );
}

// Requirement: Coordination skill — a frozen branch takes no commits /
// Scenario: Skill explains the freeze.
#[test]
fn coordination_explains_the_freeze() {
    let section = terminal_action();
    assert!(section.contains("orchestrator.freeze"));
    assert!(
        section.contains("shall not commit, amend, rebase or reset"),
        "the freeze must forbid commits, amends, rebases and resets"
    );
    for verdict in ["agent.verified", "agent.feedback"] {
        assert!(
            section.contains(verdict),
            "the freeze guidance must name {verdict} as lifting it"
        );
    }
}

// Requirement: The orchestrator skill freezes a branch before its gates and
// gates on change complete / Scenario: Skill orders freeze before gates.
#[test]
fn orchestrator_skill_freezes_before_gates_and_gates_on_complete() {
    let skill = supervisor_skill()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    assert!(skill.contains("`sweep.sh freeze <agent>` **before the first gate starts**"));
    assert!(
        skill.contains(r#"**`trigger: "complete"`**"#)
            && skill.contains("**MUST** start a branch's five-gate sweep when this nudge arrives"),
        "a complete nudge runs the full gates"
    );
    assert!(
        skill.contains("**optional early check**"),
        "a commit nudge is an optional early check"
    );
    assert!(
        skill.contains("`sweep.sh verified <agent> <message>`")
            && skill.contains("`sweep.sh feedback-gate <agent> <gate> <message>`")
            && skill.contains("The freeze is lifted **only** by your verdict"),
        "the freeze is lifted by verified or feedback-gate"
    );
    assert!(
        skill.contains("`[merge-check]`"),
        "the skill explains [merge-check] questions"
    );
}
