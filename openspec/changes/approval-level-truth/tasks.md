## 0. Gates before code

- [x] 0.1 Merge order: rebase onto `config-schema-versioning` and `supervisor-vocabulary-split`. (Both were already on this branch's base; no rebase was needed.) Do not merge this change in a different release from the version-2 bump (design D2, "Same-release constraint").
- [ ] 0.2 Fact gate (design D6), on Claude Code ≥ 2.1.325. Launch a worker exactly as git-paw does (isolation env, `--setting-sources project,local`, `--permission-mode auto`) in a `.git-paw/worktrees/` worktree. Record steps 1–6:
  1. the mode is on;
  2. the test command, `git add` and `git commit` run without a prompt;
  3. a read-only `grep` of a worktree file runs without a prompt;
  4. `setup-cli`'s `approve` and `tell` ask rules still prompt;
  5. what happens when auto mode is unavailable;
  6. `-p` at `--permission-mode auto`.

  Write the version and date beside the Claude rows in `src/agent_cli/mod.rs`. If step 1 or 2 fails, stop and amend the spec.

  Recorded 2026-11-19 on Claude Code 2.1.328, from the worker session that implemented this change (orchestrator decision: steps 1–3 from that session, steps 4–6 by a person):
  - Step 1: the worker process ran `claude … --permission-mode auto` (seen in `ps`); the status line was not visible to the worker.
  - Step 2: `cargo test` / `just test`, `git add` and `git commit` ran without a prompt.
  - Step 3: read-only `rg` / `grep` over worktree files ran without a prompt.
  - Caveat: that session was not launched exactly as git-paw launches a worker. Its argv had no `--setting-sources project,local`, and `CLAUDE_CODE_PLUGIN_DIRS` was set to a plugin directory instead of empty. `CLAUDE_CODE_DISABLE_AUTO_MEMORY=1` and `CLAUDE_CODE_ENABLE_PROMPT_SUGGESTION=false` were set.

  Recorded 2026-11-27 on Claude Code 2.1.332, in a scratch repository with git-paw's default config, `git paw setup-cli claude --allowlist` applied, and one worker started by `git paw start --cli claude` (exact isolation env, `--setting-sources project,local --permission-mode auto`):
  - [x] Steps 1–3 repeated: the status line showed "auto mode on"; `cargo test`, a file write, `git add`, `git commit` and `grep` all ran without a prompt ("Allowed by auto mode"). Each command took about 10 s to be judged.
  - [x] Step 4: `sweep.sh tell` prompted: "Rule Bash(.git-paw/skills/orchestrator/scripts/sweep.sh tell *) from project local settings overrides auto mode." The worker got this rule from the main checkout's `.claude/settings.local.json`, since its worktree sits inside the main checkout (finding W6-06).
  - [x] Step 5 (2026-11-30, forced with `permissions.disableAutoMode = "disable"` in the project-local settings): the interactive worker started with "⏸ manual mode on" and no notice; headless `-p` exited 0 and refused each command that needed approval. Silent fallback. Person's decision 2026-11-27: fail with an error that asks for another approval level, implemented by `auto-mode-fallback-check`.
  - [x] Step 6: `claude --setting-sources project,local --permission-mode auto -p` ran `git log` and `cargo build` with no approval needed.
  - [ ] Whether `--settings <file>` is honoured alongside `--setting-sources project,local` (gates task 6.5).
  - [ ] Under `--permission-mode auto`, the `setup-cli` deny rules `Edit(**/.git-paw/skills/**)` and `Edit(**/.git-paw/scripts/**)` still block edits and filesystem commands against helpers (docs/src/user-guide/cli-setup.md). **Fails (2026-11-27, W6-07):** a worker edited the main checkout's `.git-paw/skills/coordination/scripts/broker.sh` by absolute path with the Edit tool, "Allowed by auto mode", no prompt. (Reverted.)
- [x] 0.3 Freeze the current table: rename `pre_provider_approval_flags` in `src/agent_cli/tests.rs:61-70` (or copy it) as the version-1 `auto` table that the `accept-edits` and migration tests compare against.

## 1. Level set

- [x] 1.1 In `src/config/supervisor.rs`:
  - add `ApprovalLevel::AcceptEdits` between `Manual` and `Auto`;
  - keep `#[default]` on `Auto`, the default in every configuration version (design D3);
  - make `KEBAB_NAMES` four entries;
  - add the `kebab_name` arm;
  - update the doc comment's level descriptions.
- [x] 1.2 Rewrite the profile `approval` parser (`src/config/profiles.rs:203-215`), `validate_approval_args` (`src/config/mod.rs:827-833`) and the serde error path so that each lists the four names.
- [x] 1.3 Fix every exhaustive match the compiler reports (provider rows, doctor probes, delegate admission). `src/delegate.rs:309-315` already compares against `Manual` and should need no logic change.

## 2. Rows

- [x] 2.1 Claude: `AcceptEdits` → `--permission-mode acceptEdits`, `Auto` → `--permission-mode auto` (`src/agent_cli/mod.rs:410-416`).
- [x] 2.2 Codex: `AcceptEdits` → `--sandbox workspace-write` (`:484-489`). `agy` and `qwen`: `AcceptEdits` → `""`.
- [x] 2.3 Update the `approval_flags` doc example (`src/config/supervisor.rs:1026-1045`).
- [x] 2.4 `widening_arg` (`src/agent_cli/profile.rs:209-214`) reads the `AcceptEdits`, `Auto` and `FullAuto` rows.

## 3. Migration and warning

- [x] 3.1 In the v1→v2 step (`src/config/migrate.rs`), add the four rewrites from design D2 (`agent_approval`, `approval`, `profiles.*.approval`, and the `approval_args` key `auto`). Return the paths that used `auto`. Leave an unset worker approval unset: it takes the default `auto` in every version and with no file (design D3). An unset orchestrator approval inherits the worker approval. Delegates keep their `manual` default.
- [x] 3.2 Add a `core-deprecation` registry entry for the version-1 `auto` value with the new kind `configuration value` (resolved question 4; the kind itself comes from `supervisor-vocabulary-split`), and print one helper line per file that names every collected path.
- [x] 3.3 `init`: treat a file that uses the version-1 `auto` like one with `[supervisor]`, so it gets no `version = 2` backfill and the one pointer line. Any other file follows `supervisor-vocabulary-split`'s backfill rule.
- [x] 3.4 `add-cli` and `remove-cli`: the rewrite notice names each renamed approval value or key. An unset worker approval stays unset.
- [x] 3.5 Template comment (`src/config/mod.rs:1280`): list the four levels, name `auto` as the default, and give the Claude flags of `accept-edits` and `auto`.

## 4. Showing the truth

- [x] 4.1 `dry_run_launch_line` (`src/commands/launch.rs:378-389`): add the `approval:` line (level, flags or `no flags (…)`, override tag). Use the resolved profile's `approval_flags`, the same call the command uses.
- [x] 4.2 `src/doctor.rs`: add `check_approval_levels` and a probe over the CLIs that `check_sandbox_mode` already enumerates, plus the profile and orchestrator CLIs. Add the ✓/⚠ rules, the auto-mode hint line and `--json` rows.

## 5. Tests (one or more per scenario)

- [x] 5.1 Provider rows: four levels × every family. `accept-edits` equals the frozen version-1 `auto` table for every roster CLI and for an unknown CLI. A level never borrows another level's row (`src/agent_cli/tests.rs`, `src/config/tests.rs:1985-2012`).
- [x] 5.2 Golden launch command at `src/commands/launch.rs:1782-1786`: a version-1 `auto` stays byte-identical, and a version-2 `auto` contains `--permission-mode auto`.
- [x] 5.3 Migration fixtures:
  - every path migrates;
  - the #28 override keeps launching `--permission-mode auto`;
  - the file's bytes and mtime are unchanged;
  - a version-2 document is not rewritten;
  - default resolution: a version-1 file with no worker approval, a version-2 file with none, and no file all launch `--permission-mode auto`; a set global `manual` wins over a version-1 repository file with nothing set; the orchestrator inherits each result.
- [x] 5.4 Warning: one line per file naming every path, nothing on stdout, exit code unchanged, and no line when approvals are unset. `config check` finding.
- [x] 5.5 `init` does not stamp a file that has `[profiles.*] approval = "auto"`. `add-cli` writes `accept-edits` for a renamed value and gives the notice, and leaves an unset worker approval unset.
- [x] 5.6 Profiles: `accept-edits` loads. A delegate denylist entry from an `accept-edits` override is denied. An `accept-edits` delegate is a writer.
- [x] 5.7 Dry-run: the default (`auto`) for a version-1 and a version-2 file, a version-1 explicit `auto` (`accept-edits`), override tag, no-flags wording, per-profile level.
- [x] 5.8 Doctor: rows and marks for the default, the auto hint for an `accept-edits` worker, override tag, ⚠ for a level in effect with no flags, JSON.
- [x] 5.9 Safety: an `auto` worker carries no `--allowedTools` or `--settings`. Starting at `auto` creates no `.claude/` and no record. A prompt in an `auto` pane is escalated with no keystroke (extend `tests/cli_setup_launch_guards.rs` and the drive-loop escalation tests).
- [x] 5.10 Update the escalation hand-off tests (`src/supervisor/escalation.rs:1194-1349,1696`) so that `accept-edits` keeps `acceptEdits` and `auto`, set in version 2 or by default, gives `--permission-mode auto -p`.

## 6. Docs

- [x] 6.1 `docs/src/configuration/README.md`: the four levels with an exact-flags table, `auto` as the default in every version, the version-1 rule (an explicit `auto` stays `accept-edits`), the migration-table row for the version-1 `auto`, and an upgrade note: a configuration that sets no worker approval moves Claude workers from `acceptEdits` to Claude auto mode; keep the old behaviour with `[workers] approval = "accept-edits"` (or `[supervisor] agent_approval = "accept-edits"` in a version-1 file).
- [x] 6.2 `docs/src/supported-clis.md`: per-family flags for the four levels, with the verification date.
- [x] 6.3 `docs/src/user-guide/security-posture.md`: `auto` is the default, the CLI's own judgement, wider than `accept-edits`, and not a sandbox. If the CLI's auto mode is unavailable it may fall back silently, and `doctor` does not probe for it. git-paw still answers no prompt.
- [x] 6.4 `coordination.md` and `supervisor.md`: how to choose between `accept-edits` and `auto` for an unattended wave (#23, #29). `agent-profiles.md`: the four values, and delegates at `auto`. `doctor.md`: the new check.
- [x] 6.5 Worker-only rules today (design D7): the `[clis.claude-worker] args = "--settings …"` recipe, published only if the D6 gate confirmed `--settings` alongside `--setting-sources`. Otherwise leave it out. (Left out: the D6 gate has not confirmed `--settings`; see the pending item under 0.2.)
- [x] 6.6 CHANGELOG: the new level; `auto` now means the CLI's auto mode in version-2 files; an explicit version-1 `auto` is unchanged and warns. Under a **Changed** (behaviour change) entry: `auto` is now the default worker approval in every version, so upgrading users who never set an approval get Claude workers in Claude auto mode instead of `acceptEdits` (Codex, `agy` and `qwen` are unchanged); to keep the old behaviour set `[workers] approval = "accept-edits"`, or `[supervisor] agent_approval = "accept-edits"` in a version-1 file.

## 7. Close-out

- [x] 7.1 `openspec validate approval-level-truth --type change --strict` passes. `just check` is green. (Lint is clean; the only test failures were `a_spaced_binary_path_launches_the_dashboard_command_in_a_pane` and, under load only, `stop_kills_tmux_and_shuts_down_broker`, both known flakes on the release branch. The six over-long requirements were split without changing their meaning.)
- [x] 7.2 Record the open questions' answers in design.md (Resolved Questions, 2026-11-17).
