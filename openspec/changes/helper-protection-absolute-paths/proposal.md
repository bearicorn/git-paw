## Why

The v0.21 live check of auto mode (2026-11-27, Claude Code 2.1.332, finding W6-07) showed that a worker can rewrite the orchestrator's helper scripts without a prompt.

- The helpers live only in the main checkout (`.git-paw/skills/**`, `.git-paw/scripts/**`); worker worktrees hold empty placeholders.
- `setup-cli`'s protection rules are relative patterns, `Edit(**/.git-paw/skills/**)` and `Edit(**/.git-paw/scripts/**)`. Claude Code resolves them against the session's working directory, so they guard nothing under a worker's own worktree and miss the main checkout's files.
- A worker in auto mode used the Edit tool on `<main>/.git-paw/skills/coordination/scripts/broker.sh` by absolute path: "Allowed by auto mode", no prompt. The orchestrator runs these helpers, some of them granted without a prompt, so a worker could have a granted call run code of its choosing.

The same check, with the rules written as absolute paths (`Edit(//<main>/.git-paw/skills/**)`), refused both the Edit tool and a shell `echo … >>` redirect against that file, with no prompt.

## What Changes

- **The allowlist item also writes absolute-path deny rules.** Beside the relative rules, `setup-cli claude --allowlist` SHALL add `Edit(//<main-checkout>/.git-paw/skills/**)` and `Edit(//<main-checkout>/.git-paw/scripts/**)` to `permissions.deny`, where `<main-checkout>` is the main checkout's absolute path without its leading `/` (Claude Code's `//` prefix marks an absolute path). They are recorded and undone like every other entry.
- **An applied allowlist without them is out of date.** `git paw doctor` SHALL report an applied allowlist that lacks either absolute rule as out of date and name the command that adds them (`git paw setup-cli claude --allowlist --yes`), as it already does for a missing grant.
- **The fact row records the new evidence.** The Claude fact row's comment records F7: on 2.1.332 at `--permission-mode auto`, the absolute rules refuse the Edit tool and a shell redirect from a worker against the main checkout's helpers, and the relative rules alone do not.
- **A moved checkout is detected.** If the main checkout moves, the recorded absolute rules no longer match it; doctor SHALL report the allowlist out of date in that case too.

## Capabilities

### Modified Capabilities

- `cli-setup`: MODIFIED the allowlist item guards the granted helpers against silent modification (absolute-path deny rules; out of date without them).

## Impact

- **Code:** `src/cli_setup/facts.rs` (protection rules gain entries computed from the main checkout's path; fact comment F7), `src/cli_setup/plan.rs` (plan the computed rules), `src/cli_setup/doctor.rs` (out of date when missing or for another path), `src/cli_setup/render.rs` (golden plan), `src/cli_setup/undo.rs` if it matches rules by value.
- **Tests:** planning lists both absolute rules for the checkout's path; an applied record without them (or with another checkout's path) is out of date; undo removes them; the goldens change.
- **Docs:** `docs/src/user-guide/cli-setup.md` (the protection list and why absolute paths are needed), `docs/src/user-guide/security-posture.md` if it lists the rules, CHANGELOG (Security: re-run `git paw setup-cli claude --allowlist --yes`).
- **Users:** anyone who applied the allowlist before this change sees doctor report it out of date until they re-run `setup-cli`.
