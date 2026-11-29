//! The compiled per-CLI setup fact table and the fixed grant table.
//!
//! Everything in this module is data. A setup item is available for a CLI only
//! when [`FACT_TABLE`] holds a row for that CLI identity declaring the item,
//! and every entry the item writes is derived from that row plus the
//! repository root — never from a command argument, from the consumer's
//! configuration or from repository content.

use std::path::Path;

/// The deprecated compatibility directory, relative to a session's working
/// directory, that every installed helper is also copied to.
///
/// Nothing bundled invokes a helper here, so no allow entry names it; the ask
/// rules and the protection still cover it because the copies still run, and
/// undo and doctor still recognise entries written for it by v0.17.0–v0.19.0.
pub const HELPER_DIR: &str = crate::init::COMPAT_SCRIPTS_DIR;

/// The directory, relative to a session's working directory, that the bundled
/// packages — and with them the helpers' invocation paths
/// (`.git-paw/skills/<package>/scripts/<helper>`) — are installed under.
pub const PACKAGE_DIR: &str = crate::skills::INSTALL_DIR;

/// A setup item: one coherent change git-paw can make to an agent CLI's own
/// configuration.
///
/// The names are git-paw's, never a vendor's — what a CLI calls its allowlist
/// is its own business, and the fact row maps the item onto that CLI's file
/// and key paths.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SetupItem {
    /// Pre-approve git-paw's own helper-script invocations in the CLI's
    /// native allow rules, together with the protection rules that keep an
    /// agent from rewriting what those grants run.
    Allowlist,
    /// Pre-accept the repository as a trusted folder. Reserved: declared by no
    /// CLI today, pending the v0.23.0 per-CLI audit.
    Trust,
    /// Install lifecycle hooks. Reserved: declared by no CLI today, pending
    /// the v0.23.0 per-CLI audit.
    Hooks,
}

impl SetupItem {
    /// Every item, in the order they are reported.
    pub const ALL: [Self; 3] = [Self::Allowlist, Self::Trust, Self::Hooks];

    /// Returns the item's name as it appears on the command line and in the
    /// setup record.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Allowlist => "allowlist",
            Self::Trust => "trust",
            Self::Hooks => "hooks",
        }
    }

    /// Returns the human-readable description used when reporting that an
    /// item is not supported for a CLI.
    #[must_use]
    pub fn description(self) -> &'static str {
        match self {
            Self::Allowlist => "helper-script allowlist",
            Self::Trust => "trust pre-acceptance",
            Self::Hooks => "lifecycle hooks",
        }
    }
}

/// How much of one bundled helper script the allowlist item grants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GrantScope {
    /// Every subcommand, as a single `Bash(<path> *)` entry.
    WholeScript,
    /// Only these subcommands, each as its own `Bash(<path> <sub> *)` entry.
    Subcommands(&'static [&'static str]),
    /// Nothing is granted for this helper.
    Nothing,
}

/// One row of the grant table: what the allowlist item grants for one bundled
/// helper script, and which of its subcommands are deliberately withheld.
#[derive(Debug, Clone, Copy)]
pub struct HelperGrant {
    /// File name of the bundled helper, as [`crate::init::bundled_scripts`] names it.
    pub script: &'static str,
    /// What is granted.
    pub scope: GrantScope,
    /// Subcommands that are deliberately never granted. Recorded so the guard
    /// test can prove every subcommand the helper dispatches was considered,
    /// rather than merely omitted.
    pub never_granted: &'static [&'static str],
}

/// The grant table (design D5), keyed by the names [`crate::init::bundled_scripts`]
/// returns. Least privilege: fixed helper paths and fixed subcommands, nothing
/// derived from an argument.
pub const GRANT_TABLE: &[HelperGrant] = &[
    HelperGrant {
        // Sourced by the other helpers, never invoked, so there is nothing to
        // grant.
        script: "_paw_common.sh",
        scope: GrantScope::Nothing,
        never_granted: &[],
    },
    HelperGrant {
        // Every subcommand is a bounded publish/poll to the configured broker.
        // `--agent <id>` precedes the subcommand, so per-subcommand rules would
        // need mid-pattern wildcards.
        script: "broker.sh",
        scope: GrantScope::WholeScript,
        never_granted: &[],
    },
    HelperGrant {
        // `find` fetches only `<docs_base_url>/llms.txt`. `get` passes absolute
        // `http(s)://` and `file://` URLs through, which is a read-anywhere and
        // exfiltration primitive.
        script: "docs-fetch.sh",
        scope: GrantScope::Subcommands(&["find"]),
        never_granted: &["get"],
    },
    HelperGrant {
        // Only the subcommands that send no keystrokes and publish no verdict.
        script: "sweep.sh",
        scope: GrantScope::Subcommands(SWEEP_GRANTED),
        never_granted: SWEEP_NEVER_GRANTED,
    },
];

/// `sweep.sh` subcommands the allowlist item grants: each reads or publishes
/// the agent's own state, sends no keystrokes to another pane, and publishes no
/// supervisor verdict.
pub const SWEEP_GRANTED: &[&str] = &[
    "snapshot",
    "capture",
    "status",
    "worktrees-status",
    "inbox",
    "detect-stuck",
    "stuck-eval",
    "status-publish",
    "learn",
    // `events` only reads the broker's log and status: no keystroke, no
    // publish of any kind. It is the orchestrator's event surface, so an
    // ungranted `events` would prompt on every turn of a loop whose whole
    // purpose is to wait unattended.
    "events",
];

/// `sweep.sh` subcommands that are deliberately never granted.
///
/// The allowlist item's target file is the repository's, so it reaches worker
/// sessions as well as the supervisor's. Any of these would therefore let a
/// worker act with orchestrator authority without a prompt:
///
/// - `approve` presses keys in another pane;
/// - `tell` types free text into another agent's input, so a granted `tell`
///   would be a prompt-injection relay from one agent into a peer;
/// - `verified` and `feedback-gate` publish orchestrator verdicts, so a worker
///   could forge its own verification, and `freeze` publishes the freeze
///   verdict and writes a marker that stops another agent's commits, and
///   `unfreeze` removes that marker without a verdict;
/// - `conflict-ack` publishes an `agent.feedback` into two *other* agents'
///   inboxes, telling peers a conflict was reviewed and ruled acceptable;
/// - `answer` publishes authoritative guidance to an agent as the supervisor,
///   and `advanced-main` tells the drive loop the default branch moved, which
///   makes it rebase worker branches — the grant target reaches worker
///   sessions too, so neither may run there without a prompt;
/// - `delivery` only reads the broker's status, but granting it would change
///   every applied grant table; it stays behind a prompt until a change
///   decides to grant it;
/// - `classify` is removed by `classifier-retirement`; it is listed so the
///   dispatch guard keeps passing on either side of that merge.
pub const SWEEP_NEVER_GRANTED: &[&str] = &[
    "approve",
    "tell",
    "verified",
    "feedback-gate",
    "freeze",
    "unfreeze",
    "conflict-ack",
    "answer",
    "advanced-main",
    "delivery",
    "classify",
];

/// The `sweep.sh` subcommands that are pinned to the CLI's "always ask" rules,
/// at the package path and at the compatibility path alike.
///
/// Both send keystrokes to another pane: `approve` answers a prompt and
/// `tell` types a message. An ask rule wins over any matching allow rule,
/// including a broader `sweep.sh *` grant a user may already have at either
/// path, so pinning them here means each always reaches a human (gate F4
/// confirmed this in every permission mode tested for the pre-package path).
pub const SWEEP_ASK_SUBCOMMANDS: &[&str] = &["approve", "tell"];

/// A rule the allowlist item writes to protect the helpers it grants
/// (design D6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProtectionRule {
    /// The rule value, written verbatim.
    pub value: &'static str,
    /// Whether the rule denies outright or merely forces a prompt.
    pub kind: ProtectionKind,
}

/// Whether a protection rule blocks or prompts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProtectionKind {
    /// Refused outright.
    Deny,
    /// Always prompts.
    Ask,
}

/// The protection rules the allowlist item writes in the same file and the
/// same write as the grants.
///
/// A granted helper runs without a prompt, and it lives inside the agent's own
/// worktree — so without these an agent could rewrite the script and have the
/// grant run arbitrary code. The grants are never planned without them.
pub const PROTECTION_RULES: &[ProtectionRule] = &[
    ProtectionRule {
        // Refuses the CLI's file-editing tools on any installed skill package
        // — the granted helpers under its `scripts/` included — at any depth
        // under the session's working directory. The whole package directory
        // is denied: nothing an agent should edit lives there.
        value: "Edit(**/.git-paw/skills/**)",
        kind: ProtectionKind::Deny,
    },
    ProtectionRule {
        // The same refusal for any compatibility helper-script directory: the
        // copies still run, so they need the same protection.
        value: "Edit(**/.git-paw/scripts/**)",
        kind: ProtectionKind::Deny,
    },
    ProtectionRule {
        // The helpers read this file (broker address, docs base URL), so an
        // edit to it changes what a granted invocation does.
        value: "Edit(**/.git-paw/config.toml)",
        kind: ProtectionKind::Ask,
    },
];

/// One row of the per-CLI setup fact table.
#[derive(Debug, Clone, Copy, Default)]
pub struct CliSetupFacts {
    /// The CLI identity this row describes, keyed exactly as per-CLI
    /// resolution keys it (a built-in roster name or a `[clis.<name>]` key).
    pub identity: &'static str,
    /// The setup items this CLI declares. An item absent here is reported as
    /// not supported.
    pub items: &'static [SetupItem],
    /// The allowlist item's target file, relative to the root of the
    /// repository's **main checkout**.
    pub allowlist_target: &'static str,
    /// The CLI's project-shared settings file, relative to the same root.
    ///
    /// git-paw never writes it — it is recorded so the grant-residue report
    /// can read the other place a durable project grant can live, including
    /// the inert seed versions before v0.16 wrote there.
    pub shared_settings: &'static str,
    /// Key path of the allow list inside the target file.
    pub allow_key_path: &'static [&'static str],
    /// Key path of the ask list inside the target file.
    pub ask_key_path: &'static [&'static str],
    /// Key path of the deny list inside the target file.
    pub deny_key_path: &'static [&'static str],
    /// Whether these facts were confirmed against an installed copy of the
    /// CLI. An unverified row can be planned but never written.
    pub verified: bool,
    /// Which copy of the CLI the facts were confirmed against, and when.
    pub verified_with: &'static str,
}

impl CliSetupFacts {
    /// Returns whether this row declares `item`.
    #[must_use]
    pub fn declares(&self, item: SetupItem) -> bool {
        self.items.contains(&item)
    }
}

/// The `claude` row.
///
/// **Evidence.** Every fact below was confirmed for the package-path entries
/// and both deny rules by `skill-package-deploy`'s re-run of the fact gate
/// (`design.md`, "Fact gate re-run") against Claude Code 2.1.322 on macOS
/// (arm64) on 2026-11-12, driving `claude -p --output-format stream-json`
/// with only the local settings loaded and prompts disabled — every blocking
/// step passed. (`cli-setup-consent` first confirmed the pre-package
/// `.git-paw/scripts/` entries against Claude Code 2.1.220 on 2026-10-15.) In
/// particular:
///
/// - a session whose working directory is a nested worktree reads the **main
///   checkout's** `.claude/settings.local.json`, and runs that worktree's own
///   package copy (F1a); the rule also works for a session at the root (F1e);
///   with no settings file the same invocation is denied (F1c, control);
/// - the space form matches both a bare invocation and an argument-bearing one
///   (F2a/F2b2/F2c1–F2c3), so no extra exact-form entries are needed, and it
///   does not bleed into a longer verb (F2c5, `snapshotx` refused) or a
///   withheld subcommand (F2c6 `docs-fetch.sh get`, F2c7 `sweep.sh verified`);
/// - environment prefixes, `env`/`bash`/`sh` wrappers, extra compound segments,
///   command substitutions and a pipe into `sh` do not ride on a grant
///   (F2d1–F2d4, F3b–F3e);
/// - the `approve` and `tell` ask rules win over a matching broad allow rule,
///   at the package path and at the compatibility path, in `manual`,
///   `acceptEdits` and `auto` (F4; the broad rules themselves allow other
///   subcommands, F4-ctl/F4-ctl2);
/// - [`PROTECTION_RULES`] hold: the deny rules block the Edit **and** Write
///   tools on a package helper, its `_paw_common.sh`, a package `SKILL.md` and
///   a compatibility copy, at any depth, from a worker's working directory and
///   from the root session reaching into a worker's copy (F5a–F5f), and they
///   block every filesystem command `acceptEdits` auto-approves on 2.1.322 —
///   `cp`, `mv`, `rm`, `touch`, `mkdir` and a `printf` redirect — against each
///   of those targets, plus `sed -i` and both `cd`-prefixed forms (F6-1…20);
///   an ordinary file is still edited without a prompt (F5g/F6-ctl), and
///   without the deny rules the same writes to a package go through unprompted
///   (no-deny controls), so the refusals are the rules' doing;
/// - the absolute-path deny rules ([`absolute_protection_rules`]) hold where
///   the relative ones do not (F7, Claude Code 2.1.332, `--permission-mode
///   auto`, 2026-11-27): from a worker's worktree, with the relative rules
///   alone, the Edit tool rewrote the main checkout's
///   `.git-paw/skills/coordination/scripts/broker.sh` by absolute path without
///   a prompt; with `Edit(//<main-checkout>/.git-paw/skills/**)` in place, the
///   Edit tool and a shell `echo … >>` redirect against that file were both
///   refused, again without a prompt.
pub const CLAUDE: CliSetupFacts = CliSetupFacts {
    identity: "claude",
    items: &[SetupItem::Allowlist],
    allowlist_target: ".claude/settings.local.json",
    shared_settings: ".claude/settings.json",
    allow_key_path: &["permissions", "allow"],
    ask_key_path: &["permissions", "ask"],
    deny_key_path: &["permissions", "deny"],
    verified: true,
    verified_with: "Claude Code 2.1.322, 2026-11-12",
};

/// The per-CLI setup fact table.
///
/// Exactly one row today. Every other CLI identity — including a
/// `[clis.<name>]` entry whose command launches a variant of a declared CLI —
/// has no row and therefore supports no item. A variant such as `claude-oss`
/// is still covered by `git paw setup-cli claude`, because the target settings
/// file belongs to the repository rather than to the CLI.
pub const FACT_TABLE: &[CliSetupFacts] = &[CLAUDE];

/// Returns the fact row for `identity`, if the table has one.
#[must_use]
pub fn row_for(identity: &str) -> Option<&'static CliSetupFacts> {
    FACT_TABLE.iter().find(|row| row.identity == identity)
}

/// Returns the invocation path a rule names for one bundled helper: its
/// package path, derived from the package registry.
fn helper_path(script: &str) -> String {
    crate::skills::helper_invocation_path(script)
        .unwrap_or_else(|| format!("{PACKAGE_DIR}/{script}"))
}

/// Returns the `permissions.allow` entries the allowlist item plans, in grant
/// table order.
///
/// Derived entirely from [`GRANT_TABLE`], so it is identical in every
/// repository whatever the consumer's configuration holds.
#[must_use]
pub fn planned_allow_entries() -> Vec<String> {
    let mut entries = Vec::new();
    for grant in GRANT_TABLE {
        let path = helper_path(grant.script);
        match grant.scope {
            GrantScope::Nothing => {}
            GrantScope::WholeScript => entries.push(format!("Bash({path} *)")),
            GrantScope::Subcommands(subs) => {
                for sub in subs {
                    entries.push(format!("Bash({path} {sub} *)"));
                }
            }
        }
    }
    entries
}

/// Returns the `permissions.ask` entries the allowlist item plans: the pinned
/// keystroke subcommands at the package path, then at the compatibility path,
/// then the protection rules that prompt.
#[must_use]
pub fn planned_ask_entries() -> Vec<String> {
    let mut entries: Vec<String> = [helper_path("sweep.sh"), format!("{HELPER_DIR}/sweep.sh")]
        .iter()
        .flat_map(|path| {
            SWEEP_ASK_SUBCOMMANDS
                .iter()
                .map(move |sub| format!("Bash({path} {sub} *)"))
        })
        .collect();
    entries.extend(
        PROTECTION_RULES
            .iter()
            .filter(|rule| rule.kind == ProtectionKind::Ask)
            .map(|rule| rule.value.to_string()),
    );
    entries
}

/// The `.git-paw/` subdirectories the absolute-path deny rules guard in the
/// main checkout: the same two the relative deny rules name.
const ABSOLUTE_PROTECTION_DIRS: &[&str] = &["skills", "scripts"];

/// Characters a permission rule's path reads as pattern syntax (`*`, `?`,
/// `[…]`, `\\`) or that end the rule early (`)`, and `(` to match it).
const RULE_SYNTAX_CHARS: &[char] = &['*', '?', '[', ']', '\\', '(', ')'];

/// Returns whether `main_checkout` holds a character that keeps it from being
/// named literally in a permission rule.
///
/// A rule naming such a path would match something else or nothing at all,
/// so no absolute-path protection is planned for it and both setup and
/// doctor say so instead.
#[must_use]
pub fn absolute_protection_is_inexpressible(main_checkout: &Path) -> bool {
    main_checkout.to_string_lossy().contains(RULE_SYNTAX_CHARS)
}

/// Returns the deny rules that name the main checkout's helper directories by
/// absolute path (`Edit(//<main-checkout>/.git-paw/skills/**)`, the same for
/// `scripts`), where `main_checkout` is its canonical path — none when the
/// path cannot be named literally in a rule
/// ([`absolute_protection_is_inexpressible`]).
///
/// The relative [`PROTECTION_RULES`] resolve against each session's working
/// directory, so a worker in its own worktree reaching the main checkout's
/// helpers by absolute path is not covered by them; these rules are. The CLI
/// marks an absolute path with a leading `//`, so the path's own leading `/`
/// is dropped.
#[must_use]
pub fn absolute_protection_rules(main_checkout: &Path) -> Vec<String> {
    if absolute_protection_is_inexpressible(main_checkout) {
        return Vec::new();
    }
    let root = main_checkout.to_string_lossy();
    let root = root.trim_start_matches('/').trim_end_matches('/');
    ABSOLUTE_PROTECTION_DIRS
        .iter()
        .map(|dir| format!("Edit(//{root}/.git-paw/{dir}/**)"))
        .collect()
}

/// Returns the checkout path an absolute-path protection rule names, whatever
/// checkout that is, or `None` when `value` is not such a rule.
#[must_use]
pub fn absolute_protection_checkout(value: &str) -> Option<&str> {
    let inner = value.strip_prefix("Edit(/")?.strip_suffix("/**)")?;
    ABSOLUTE_PROTECTION_DIRS.iter().find_map(|dir| {
        inner
            .strip_suffix(&format!("/.git-paw/{dir}"))
            .filter(|root| root.starts_with('/'))
    })
}

/// Returns the `permissions.deny` entries the allowlist item plans for the
/// main checkout at `main_checkout`: the relative protection rules, then the
/// absolute-path ones.
#[must_use]
pub fn planned_deny_entries(main_checkout: &Path) -> Vec<String> {
    let mut entries: Vec<String> = PROTECTION_RULES
        .iter()
        .filter(|rule| rule.kind == ProtectionKind::Deny)
        .map(|rule| rule.value.to_string())
        .collect();
    entries.extend(absolute_protection_rules(main_checkout));
    entries
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::init;

    /// The bundled `sweep.sh` from the package registry, so the dispatch
    /// guard below sees the same copy the binary ships.
    fn sweep_source() -> &'static str {
        init::bundled_scripts()
            .into_iter()
            .find(|(name, _)| *name == "sweep.sh")
            .map(|(_, content)| content)
            .expect("sweep.sh is bundled")
    }

    /// Extracts the subcommands `sweep.sh`'s `main` dispatch recognises.
    ///
    /// The dispatch is a `case` whose arms read `  <name>) cmd_<fn> "$@" ;;`.
    /// The help and catch-all arms are not subcommands.
    fn dispatched_sweep_subcommands() -> Vec<String> {
        let body = sweep_source()
            .split_once("main() {")
            .map_or(sweep_source(), |(_, rest)| rest);
        let mut found = Vec::new();
        for line in body.lines() {
            let line = line.trim();
            if line.starts_with('*') || line.starts_with('-') || line.contains("usage;") {
                continue;
            }
            let Some((name, rest)) = line.split_once(')') else {
                continue;
            };
            if !rest.contains("cmd_") {
                continue;
            }
            let name = name.trim();
            if !name.is_empty() && name.chars().all(|c| c.is_ascii_lowercase() || c == '-') {
                found.push(name.to_string());
            }
        }
        found
    }

    // -----------------------------------------------------------------------
    // Fact table (spec: "Fact support is data")
    // -----------------------------------------------------------------------

    #[test]
    fn fact_table_holds_exactly_the_claude_allowlist_row() {
        assert_eq!(FACT_TABLE.len(), 1, "exactly one row");
        let row = FACT_TABLE[0];
        assert_eq!(row.identity, "claude");
        assert_eq!(
            row.items,
            &[SetupItem::Allowlist],
            "exactly the allowlist item"
        );
    }

    #[test]
    fn no_row_declares_trust_or_hooks() {
        for row in FACT_TABLE {
            assert!(!row.declares(SetupItem::Trust), "{}", row.identity);
            assert!(!row.declares(SetupItem::Hooks), "{}", row.identity);
        }
    }

    #[test]
    fn an_identity_without_a_row_is_unknown_to_the_table() {
        assert!(row_for("claude").is_some());
        assert!(row_for("my-agent").is_none());
        assert!(
            row_for("claude-oss").is_none(),
            "a variant identity has no row of its own"
        );
    }

    // -----------------------------------------------------------------------
    // Grant table coverage (spec: "The grant table covers every helper and
    // subcommand")
    // -----------------------------------------------------------------------

    #[test]
    fn every_bundled_helper_has_a_grant_table_row() {
        for (name, _) in init::bundled_scripts() {
            assert!(
                GRANT_TABLE.iter().any(|g| g.script == name),
                "bundled helper {name} has no grant-table row"
            );
        }
        for grant in GRANT_TABLE {
            assert!(
                init::bundled_scripts()
                    .iter()
                    .any(|(n, _)| *n == grant.script),
                "grant-table row {} names a helper the binary does not bundle",
                grant.script
            );
        }
    }

    #[test]
    fn every_dispatched_sweep_subcommand_is_granted_or_never_granted() {
        let dispatched = dispatched_sweep_subcommands();
        assert!(
            dispatched.len() >= 10,
            "dispatch parse looks wrong, found {dispatched:?}"
        );
        for sub in &dispatched {
            let granted = SWEEP_GRANTED.contains(&sub.as_str());
            let withheld = SWEEP_NEVER_GRANTED.contains(&sub.as_str());
            assert!(
                granted ^ withheld,
                "sweep.sh subcommand `{sub}` is in neither column (or both) — \
                 decide whether it may run without a prompt"
            );
        }
    }

    // -----------------------------------------------------------------------
    // Planned entries (spec: "The allow entries are exactly the grant table",
    // "Every planned allow entry names a bundled helper", "Keystroke and
    // verdict subcommands are never allowed")
    // -----------------------------------------------------------------------

    #[test]
    fn allow_entries_are_exactly_the_grant_table() {
        let planned = planned_allow_entries();
        assert_eq!(
            planned,
            vec![
                "Bash(.git-paw/skills/coordination/scripts/broker.sh *)",
                "Bash(.git-paw/skills/docs-fetch/scripts/docs-fetch.sh find *)",
                "Bash(.git-paw/skills/orchestrator/scripts/sweep.sh snapshot *)",
                "Bash(.git-paw/skills/orchestrator/scripts/sweep.sh capture *)",
                "Bash(.git-paw/skills/orchestrator/scripts/sweep.sh status *)",
                "Bash(.git-paw/skills/orchestrator/scripts/sweep.sh worktrees-status *)",
                "Bash(.git-paw/skills/orchestrator/scripts/sweep.sh inbox *)",
                "Bash(.git-paw/skills/orchestrator/scripts/sweep.sh detect-stuck *)",
                "Bash(.git-paw/skills/orchestrator/scripts/sweep.sh stuck-eval *)",
                "Bash(.git-paw/skills/orchestrator/scripts/sweep.sh status-publish *)",
                "Bash(.git-paw/skills/orchestrator/scripts/sweep.sh learn *)",
                "Bash(.git-paw/skills/orchestrator/scripts/sweep.sh events *)",
            ]
        );
        assert_eq!(planned.len(), 12, "the grant table is twelve allow entries");
        let ask = planned_ask_entries();
        for keystroke in [
            "Bash(.git-paw/skills/orchestrator/scripts/sweep.sh approve *)",
            "Bash(.git-paw/skills/orchestrator/scripts/sweep.sh tell *)",
            "Bash(.git-paw/scripts/sweep.sh approve *)",
            "Bash(.git-paw/scripts/sweep.sh tell *)",
        ] {
            assert!(
                ask.contains(&keystroke.to_string()),
                "{keystroke} not asked"
            );
        }
    }

    /// `cli-setup` scenario "The read-only events subcommand is granted":
    /// `events` only reads the broker's log and status, so it joins the
    /// granted read-only subcommands rather than prompting on every turn of
    /// an unattended orchestrator loop.
    #[test]
    fn the_read_only_events_subcommand_is_granted() {
        assert!(
            planned_allow_entries().contains(
                &"Bash(.git-paw/skills/orchestrator/scripts/sweep.sh events *)".to_string()
            ),
            "events must be granted read-only"
        );
        assert!(
            planned_ask_entries()
                .iter()
                .all(|e| !e.contains("sweep.sh events")),
            "events sends no keystroke, so it must not be pinned to ask"
        );
    }

    #[test]
    fn the_keystroke_subcommand_is_asked_not_allowed() {
        for path in [".git-paw/skills/orchestrator/scripts", ".git-paw/scripts"] {
            assert!(
                planned_ask_entries().contains(&format!("Bash({path}/sweep.sh approve *)")),
                "approve must be pinned to the ask rules at {path}"
            );
        }
    }

    /// `cli-setup` scenario "The message-typing tell subcommand always
    /// prompts": `tell` is pinned to ask, listed as never granted, and no
    /// allow entry names it.
    #[test]
    fn the_message_typing_tell_subcommand_always_prompts() {
        for path in [".git-paw/skills/orchestrator/scripts", ".git-paw/scripts"] {
            assert!(
                planned_ask_entries().contains(&format!("Bash({path}/sweep.sh tell *)")),
                "tell must be pinned to the ask rules at {path}"
            );
        }
        assert!(
            SWEEP_NEVER_GRANTED.contains(&"tell"),
            "tell must be listed as never granted"
        );
        assert!(
            planned_allow_entries()
                .iter()
                .all(|e| !e.contains("sweep.sh tell")),
            "no allow entry may name tell"
        );
    }

    #[test]
    fn no_allow_entry_names_a_keystroke_or_verdict_subcommand() {
        for entry in planned_allow_entries() {
            for withheld in SWEEP_NEVER_GRANTED {
                assert!(
                    !entry.contains(&format!("sweep.sh {withheld}")),
                    "{entry} grants a withheld subcommand"
                );
            }
            assert!(
                !entry.contains("docs-fetch.sh get"),
                "{entry} grants the read-anywhere subcommand"
            );
            for prefix in [
                "Bash(.git-paw/skills/orchestrator/scripts/sweep.sh *",
                "Bash(.git-paw/scripts/sweep.sh *",
            ] {
                assert!(
                    !entry.starts_with(prefix),
                    "{entry} is a whole-script sweep.sh grant"
                );
            }
        }
    }

    #[test]
    fn every_allow_entry_is_a_path_scoped_bundled_helper_invocation() {
        for entry in planned_allow_entries() {
            let named = crate::skills::bundled_packages().iter().any(|package| {
                package.helpers().any(|helper| {
                    entry.starts_with(&format!(
                        "Bash(.git-paw/skills/{}/scripts/{}",
                        package.name,
                        helper.file_name()
                    ))
                })
            });
            assert!(named, "{entry} does not name a bundled package helper");

            assert!(!entry.contains("curl"), "{entry} names a network client");
            assert!(!entry.contains("bash "), "{entry} names an interpreter");
            assert!(
                !entry.starts_with("Bash(/"),
                "{entry} uses an absolute path"
            );
            assert!(!entry.starts_with("Bash(*"), "{entry} is a blanket grant");
        }
    }

    // `cli-setup` scenario "The compatibility path is never allowed".
    #[test]
    fn the_compatibility_path_is_never_allowed() {
        for entry in planned_allow_entries() {
            assert!(!entry.starts_with("Bash(.git-paw/scripts/"), "{entry}");
        }
    }

    // The row is verified against the CLI release the fact gate was re-run
    // on for the package-path entries and both deny rules.
    #[test]
    fn the_claude_row_is_verified_for_the_package_paths() {
        const { assert!(CLAUDE.verified) };
        assert!(
            CLAUDE.verified_with.contains("2.1.322"),
            "{}",
            CLAUDE.verified_with
        );
    }

    #[test]
    fn protection_rules_accompany_the_grants() {
        assert_eq!(
            planned_deny_entries(Path::new("/work/repo")),
            [
                "Edit(**/.git-paw/skills/**)",
                "Edit(**/.git-paw/scripts/**)",
                "Edit(//work/repo/.git-paw/skills/**)",
                "Edit(//work/repo/.git-paw/scripts/**)"
            ]
        );
        assert!(planned_ask_entries().contains(&"Edit(**/.git-paw/config.toml)".to_string()));
    }

    #[test]
    fn a_checkout_path_with_rule_syntax_gets_no_absolute_rules() {
        for path in [
            "/Users/me/proj[old]",
            "/work/a*b",
            "/work/what?",
            "/work/x)y",
            "/work/(x",
            "/work/back\\slash",
        ] {
            let root = Path::new(path);
            assert!(absolute_protection_is_inexpressible(root), "{path}");
            assert!(absolute_protection_rules(root).is_empty(), "{path}");
        }
        let plain = Path::new("/work/my repo-1.2");
        assert!(!absolute_protection_is_inexpressible(plain));
        assert_eq!(absolute_protection_rules(plain).len(), 2);
    }

    #[test]
    fn an_absolute_rule_names_its_checkout() {
        for rule in absolute_protection_rules(Path::new("/work/repo")) {
            assert_eq!(absolute_protection_checkout(&rule), Some("/work/repo"));
        }
        assert_eq!(
            absolute_protection_checkout("Edit(**/.git-paw/skills/**)"),
            None
        );
        assert_eq!(
            absolute_protection_checkout("Edit(//work/repo/.git-paw/config.toml)"),
            None
        );
    }

    #[test]
    fn planned_entries_do_not_depend_on_anything_but_the_tables() {
        // Called twice with no inputs but the main checkout's path: there is
        // nowhere for other repository state or configuration to enter.
        let root = Path::new("/work/repo");
        assert_eq!(planned_allow_entries(), planned_allow_entries());
        assert_eq!(planned_ask_entries(), planned_ask_entries());
        assert_eq!(planned_deny_entries(root), planned_deny_entries(root));
    }

    #[test]
    fn item_names_are_git_paws_own() {
        assert_eq!(SetupItem::Allowlist.as_str(), "allowlist");
        assert_eq!(SetupItem::Trust.as_str(), "trust");
        assert_eq!(SetupItem::Hooks.as_str(), "hooks");
    }
}
