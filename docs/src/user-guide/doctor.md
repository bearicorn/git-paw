# Doctor

`git paw doctor` answers **"why won't it launch?"** in one command. It runs
read-only preflight checks over your environment, configuration, repository and
session state and prints a grouped report — every check carries a **✓**, **⚠**,
**✗**, or **○** (skipped: not evaluated), and every non-✓ check prints an
actionable remedy. With `--fix` it also
[repairs git-paw's own session records](#repairing-session-state-with---fix).

```bash
git paw doctor
```

```text
Environment
  ✓ git                     git version 2.39.5 (/usr/bin/git)
  ✓ tmux                    tmux 3.6a (/opt/homebrew/bin/tmux)
  ✓ git repository          the working directory is inside a git repository
  ✓ sandbox                 sandbox-exec available for optional worker confinement

CLIs
  ✓ detected CLIs           2 available: claude, codex
  ✓ claude                  resolves to /opt/homebrew/bin/claude

Config
  ✓ config.toml             .git-paw/config.toml parses
  ✓ worktree placement      child — worktrees live in <repo>/.git-paw/worktrees/
  ✓ schema version          version 1

Spec system
  ⚠ spec system             no spec system configured — spec-driven launch is unavailable
      ↳ add a [specs] section to .git-paw/config.toml (type = "openspec" | …) or pass --specs-format
  ✓ spec-worker CLI         no default_spec_cli configured — spec workers fall back to default_cli or the interactive picker
  ✓ spec workflow           no spec system configured — the format declares no workflow entry point

Bundled scripts
  ✓ _paw_common.sh          installed, executable, matches this binary
  ✗ sweep.sh                .git-paw/skills/orchestrator/scripts/sweep.sh is missing
      ↳ run `git paw init` to (re)install the bundled helper scripts
  ✓ broker.sh               installed, executable, matches this binary
  ✓ docs-fetch.sh           installed, executable, matches this binary
  ✓ python3                 Python 3.12.4 (python3)

Broker
  ✓ broker                  disabled — the pure-manual baseline (no agent coordination, no dashboard feed)

Coordination
  ✓ coordinated mode        not the default — sessions start bare unless `--coordinated` is passed

Session
  ✓ session state           no session to reconcile in this repository

Hygiene
  ⚠ repository setup        behind this git-paw version: 1 item that `git paw init` repairs (listed in this report)
      ↳ run `git paw init`
  ✓ .gitignore              every git-paw entry is ignored
  ✓ orchestrator pointer    AGENTS.md carries the current orchestrator section, or none
  ✓ tracked generated files no file git-paw generates is tracked

20 ✓ · 2 ⚠ · 1 ✗ · 0 ○
```

## Upgrading git-paw

After installing a new git-paw release, bring each repository up to date:

1. Run `git paw doctor`. A Hygiene **repository setup** ⚠ means the repository
   was set up by an older release: `.gitignore` entries, bundled helpers or the
   orchestrator pointer are missing or out of date.
2. Run `git paw init`. One run adds the missing `.gitignore` entries and
   rewrites every missing or stale helper, compatibility copy and the
   orchestrator pointer, printing each change. A second run prints
   "Already initialized. Nothing to do.". If `.git-paw/config.toml` does not
   load, init reconciles `.gitignore`, renders nothing from defaults and exits
   non-zero naming the file and the error — fix the config and run it again.
3. If doctor (or init) names **tracked generated files**, untrack them with the
   `git rm -r --cached <paths>` command it prints and commit the removal. The
   files stay on disk. Ignoring a path does not untrack a file committed before
   the entry existed, and every launch rewrites those files in each agent's
   worktree, where they show up as changes an agent can commit.

`git paw start` also prints one warning on stderr, naming the same command,
each time it launches or recovers a session while generated files are tracked.
It does not change the launch or its exit code. Neither doctor, init nor start
ever changes the index: untracking is your commit.

## Diagnose vs. validate

Doctor **diagnoses the environment**: tools, CLIs, broker, scripts and
hygiene, with a summary of the configuration. To **validate the configuration
files** themselves — every key in the global and the repo file, including keys
git-paw would otherwise ignore — run [`git paw config check`](../cli-reference.md#git-paw-config-check).
It needs no tmux and no installed CLI, so it is the one to run in CI. Both use
the same validator: doctor's Config group reports its findings for each file,
and when a file has several, its remedy points at `git paw config check` for
the full list.

## Read-only unless you pass `--fix`

Without `--fix`, doctor **never writes**. No file, config, session, worktree
registration or other persistent state is created, modified, or deleted — it
only reads. Apply the remedies yourself; most of them are `git paw init`.

## Repairing session state with `--fix`

```bash
git paw doctor --fix
```

`--fix` runs every check, then applies **only** these repairs to git-paw's own
session records, and nothing else:

| Finding | Repair |
|---|---|
| A session recorded `active` or `paused` whose terminal session is gone | Marked `stopped`, so `git paw start` [recovers it](session-lifecycle.md#crash-recovery-git-paw-doctor---fix-then-git-paw-start) instead of purging it. |
| A recorded worktree whose directory was deleted by hand, **while the session is down** | Its entry is dropped from the session file and its row from the discovery file. |
| git still registers a git-paw worktree whose directory is gone | `git worktree prune` runs — but only when every registration its dry run would remove is git-paw's (recorded by the session, or under `.git-paw/worktrees/`). One of your own stale registrations blocks the prune. |
| A live session whose discovery file (`.git-paw/sessions/<session>.json`) is missing or lists different agents | Rewritten from the session file and the live panes. |
| The session's leftover temp files (`<session>.json.*.tmp` older than 60 seconds) | Deleted. |

Every session-file and discovery-file change is made under the session lock,
against a freshly read record. `--fix` **never**:

- deletes or moves a worktree directory or a branch;
- starts, stops, or signals any process — not the broker host, not an agent CLI;
- edits configuration;
- prunes a worktree registration git-paw does not own;
- acts on another repository's session;
- writes a session file declaring a newer schema than this git-paw supports.

Everything else stays report-only, with its remedy — including a missing
worktree of a **live** session (stop the session, then re-run `--fix`).

After repairing, doctor prints each repair as `fixed:`, `skipped:` (with the
reason), or `failed:` (with the error), re-runs the Session group, and reports
and exits from the re-check. A failed repair never stops the others. With
`--json`, the document carries a `repairs` array (`null` without `--fix`) whose entries carry `id`,
`action`, `target`, `outcome` (`applied`, `skipped` or `failed`) and `detail`.

## Exit codes

The exit code is the **worst check**, so doctor works as a pre-launch or CI gate
that blocks only on true blockers:

| Worst status | Meaning | Exit code |
|---|---|---|
| ✓ | everything checked out | `0` |
| ⚠ | something worth fixing that will not stop a launch | `0` |
| ✗ | a hard blocker | non-zero |

A ⚠ alone never fails the process. A ○ (skipped) check is left out of the worst
check entirely: it never changes the overall status or the exit code.

## When the configuration does not load

If a config file cannot be loaded (a TOML syntax error, say), the Config group
reports it as ✗ and doctor does **not** fall back to built-in defaults for the
checks that depend on the configuration. Instead, the Spec system, Broker and
Coordination groups, the configured-CLI rows and the rendered-skill staleness
check each report one ○ check whose detail starts with "not evaluated" and whose
remedy points at the Config ✗ — so a broken config never reads as "broker
disabled" or "no spec system configured". The worktree placement row is ○ for
the same reason. Checks that do not read the configuration — Environment, the
known-CLI roster on `PATH`, Python 3, the bundled helpers' presence, mode and
content, and Hygiene — still run. In `--json` the skipped checks have status
`skipped`; the overall `status` stays `fail` from the Config ✗. Fix the config
and re-run doctor to evaluate the skipped groups. Ambiguous states (a version banner that
cannot be parsed, a port probe that timed out) resolve to ⚠ rather than ✗, so
doctor does not block you spuriously.

```bash
git paw doctor || echo "fix the ✗ findings before launching"
```

## What it checks

| Group | Checks |
|---|---|
| **Environment** | `git` and `tmux` on `PATH` and at or above their minimum versions (git 2.5 for `git worktree`, tmux 1.8); the working directory is inside a git repository. Missing or too old is ✗. Also whether this OS's FS-scoped sandbox backend (`sandbox-exec` on macOS, `bwrap` on Linux/WSL) is on `PATH` — absent is ⚠ with a pointer to the [sandbox guide](sandbox.md), never ✗, because the sandbox is optional. |
| **CLIs** | The AI CLIs that resolve on `PATH` — the known roster plus your `[clis.*]` entries. None resolving is ⚠, surfacing the `No AI CLIs found` launch failure before you hit it. One row per CLI the configuration names (`default_cli`, `default_spec_cli`, `[orchestrator].cli`, each preset's and worker profile's CLI, each `[clis.*]` entry): ✓ with the path it resolves to on this machine, or ⚠ naming the key and file that set it, with the remedy — install it, set `[clis.<id>] command` to where it lives here, or pass `--cli`. Detection never prints a warning above the report. One row per `[clis.<name>]` entry is ✗ when a launch would refuse it as an [ambiguous PATH shim](../supported-clis.md#migrating-from-path-shims) (a different `<name>` on `PATH` than its `command`), naming both paths. The [sandbox-mode check](#the-sandbox-mode-check) reports each worker CLI's declared sandbox mode, and the [approval-levels check](#the-approval-levels-check) what each approval level launches. A **worker user settings** row (`clis.worker-user-settings`) is ⚠ when `CLAUDE_CONFIG_DIR` names a folder whose `settings.json` claude-family workers will not read, because their CLI lacks `inherit_operator_config = true` — see [Customising Workers](customising-workers.md#when-doctor-flags-a-worker-folder); ○ when no worker CLI is claude-family. Plus three read-only reports about [per-CLI setup](cli-setup.md): **setup state**, **broad grants** and **grant residue** (below). |
| **Config** | `.git-paw/config.toml` exists and parses (unparseable is ✗, absent is ⚠); the global config, when present, is checked too and a broken one is ✗ naming the global path; the resolved `worktree_placement`; the file's [schema `version`](../configuration/README.md#version) — ✓ `version N` when declared, ✓ `version 1 (implicit)` when the key is absent, ✗ with the remedy "upgrade git-paw" when it is newer than this binary supports, ✗ with a remedy to correct the value when it is not a positive integer; the findings of the shared config validator for each file — unknown keys, deprecated tables such as `[supervisor.auto_approve]`, an unknown `default_cli` — as one ⚠ per file naming each (`version` is always recognised; see [`git paw config check`](../cli-reference.md#git-paw-config-check)). |
| **Spec system** | The explicitly configured spec format and how many specs it discovered. Unconfigured is ⚠ with the "add `[specs]` or pass `--specs-format`" guidance — there is no filesystem auto-detection. Also reports the effective spec-worker CLI: the CLI each discovered spec would actually launch with (its `paw_profile`'s CLI or its own `paw_cli` when set, else `default_spec_cli`). Warns (⚠) when a configured `default_spec_cli` is never actually reachable by any discovered spec — every one of them pins its own `paw_cli` instead — surfacing a silent mis-resolution (such as a spec-driven `--coordinated` launch quietly using an unexpected, unsandboxed CLI) rather than passing green. Informational (✓) when no specs or no `default_spec_cli` are configured — there's nothing to verify against yet. Finally, whether the workflow entry point the launch submits to spec-driven agents is **reachable** from your worktrees (below). |
| **Bundled scripts** | Every bundled skill package is installed at the root under `.git-paw/skills/<package>/`: its `SKILL.md` is present (missing is ✗), and each of its helpers — `sweep.sh`, `broker.sh`, `docs-fetch.sh` and the shared `_paw_common.sh` preamble they source — exists under the package's `scripts/`, is executable, and matches this binary's embedded copy. Missing or non-executable is ✗ with the `git paw init` remedy; content drift is ⚠ ("stale"). A root `SKILL.md` or reference that differs from what this binary renders from the current config — an `[orchestrator.gates]` command added after `git paw init`, say — is ⚠ stale with the remedy `git paw start` or `git paw init`. The deprecated compatibility copies under `.git-paw/scripts/` are checked too, but a missing or stale copy is only ⚠: nothing bundled calls that path. A repository with no `.git-paw/config.toml` gets one ⚠ "not initialised — run `git paw init`" line instead of a line per package and helper, and never ✗ for them. Also checks for a Python 3 interpreter, which every bundled script needs — absent is ⚠, not ✗, because core `start`/`add`/`remove` needs no Python. A **skill sources** row names where each bundled skill resolves from — `embedded`, `repo <SKILL.md path>` or `user <SKILL.md path>` (see [skill resolution](skill-templates.md#skill-resolution)): ✓ when all resolve, ⚠ when a `cli-setup` override directory exists (it is ignored; remove it), ✗ naming the skill and override path when an override fails to load (fix or remove it — `start` would fail on it too). |
| **Broker** | When `[broker] enabled = true`, that the `bind`/`port` is free or already serving a git-paw broker **for this repository**. The row names the port it probed and its source: `pinned` (a config file sets `[broker] port`), `session` (the live session recorded the port its broker bound) or `derived` (the per-repository default). A git-paw broker serving another repository on a pinned port is ⚠ with the `[broker] port` remedy — it is the clash that would refuse your next `git paw start`. On a derived port, that ⚠ and the foreign-service ⚠ both say nothing needs fixing: `git paw start` steps to the next free port in 9120–9919. A non-git-paw service on the port is a separate ⚠ with its own remedy. When disabled, an informational ✓ noting the pure-manual baseline. |
| **Coordination** | When coordinated mode is the default (`default_mode = "coordinated"`, or a version-1 `[supervisor] enabled = true`), that each configured gate command's binary resolves on `PATH` (✗ per missing binary) and that `sweep.sh` is installed. Warns (⚠) when `budget_max_cost` is set but not every configured worker CLI reports cost, so the cap cannot fire. Otherwise one informational ✓ (`coordinated mode — not the default`). The machine ids begin with `coordination.` (`coordination.mode`, `coordination.gate-commands` / `coordination.gate-<key>`, `coordination.sweep-sh`, `coordination.budget-max-cost`); a failing gate's remedy names its `[orchestrator.gates]` key. |
| **Session** | Reconciles this repository's session record and its discovery file with what is actually there — the terminal session and its panes, git's worktree registrations, the broker, the filesystem — one check per kind of drift, each ✓ when absent. **terminal session** ⚠: recorded active or paused but the terminal session is gone — remedy `git paw doctor --fix` then `git paw start` to recover it, or `git paw purge --stale` to discard it. **agent CLIs** ⚠: the terminal session is up but every agent CLI has exited past a short launch grace period — remedy `git paw start` (relaunches them) or `git paw stop`; never reported as gone. **recorded worktrees** ⚠: names each branch and path whose directory is missing. **worktree registrations** ⚠: git still registers a missing git-paw worktree — remedy `git worktree prune`. **agent surfaces** ⚠: a recorded agent's worktree has no live pane — remedy `git paw remove <branch>` then `git paw add <branch>`. **untracked worktrees** ⚠: a directory under `.git-paw/worktrees/` the session does not record — inspect it, then `git worktree remove <path>`. **broker reachability** ⚠: the recorded broker does not answer while the session runs — `git paw pause` then `git paw start`. **broker identity** ✗: the recorded broker address answers for another repository — set a distinct `[broker] port`. **discovery file** ⚠ and **temp files** ⚠: repaired by `--fix`. **session schema** ✗: the session file is from a newer git-paw — upgrade. A check that cannot be made (tmux missing, a probe timing out) reports nothing rather than a false finding. With no session, one informational ✓. |
| **Hygiene** | The required `.gitignore` entries (including `.git-paw/worktrees/`) — ⚠ with the `git paw init` remedy when any is missing. An **orchestrator pointer** row is ⚠ when the root `AGENTS.md` carries the `git-paw orchestrator` section but not the one this binary writes — typically one written before the section was scoped to the root session, which worktree agents could read as theirs; its remedy is `git paw init`, which rewrites the section in place. A **repository setup** row is ⚠ "behind this git-paw version" with the count of findings `git paw init` repairs — missing `.gitignore` entries, missing or stale bundled helpers and compatibility copies, and a stale orchestrator pointer — and the remedy `git paw init`; it is absent when there are none, and the individual rows are still listed. A **tracked generated files** row is ⚠ when any file under the paths `git paw init` ignores (everything git-paw writes under `.git-paw/` except `config.toml`) is tracked in the main checkout's index, naming the files, with the remedy `git rm -r --cached <paths>` and a commit; it is ○ when git cannot list the index. Session-state findings are reported by the Session group, not here. |

### The approval-levels check

One `approval levels` row covering every CLI a launch of your configuration can
use — `default_cli`, `default_spec_cli`, each discovered spec's CLI, each
preset's CLI, each worker and delegate [profile](agent-profiles.md)'s CLI and
the orchestrator CLI. For each it lists the CLI's provider family and the four
levels `manual`, `accept-edits`, `auto` and `full-auto`, each with the exact
flags it launches (or `no flags`), tagged `[clis.<id>].approval_args` when an
override supplies them, and marked `in effect:` for whoever runs at it — the
`workers` default, `profile <name>`, the `orchestrator`. It is built from the
same resolution the launch builder uses, so it shows what the panes run.

- ⚠ when a level in effect other than `manual` launches no flags — its panes
  run in the CLI's default permission mode; the remedy names
  `[clis.<id>].approval_args`;
- ✓ otherwise, and never ✗. When a Claude-family CLI runs at `accept-edits`,
  the row adds a note that `auto` launches the CLI's own auto mode.

It is read-only and invokes no CLI, so it cannot tell whether the CLI's auto
mode is actually available to your account or model; `git paw start` and
`git paw add` check that instead, and fail when a Claude worker at `auto`
starts in another mode. In `--json` output it is the check named
`approval levels` (id `clis.approval-levels`), whose `detail` carries the same
per-CLI rows.

### The sandbox-mode check

One row per CLI a worker of your configuration can resolve to — `default_cli`,
`default_spec_cli`, each discovered spec's `paw_cli` (or its `paw_profile`'s
CLI), and each preset's `cli` — plus one row per [worker profile](agent-profiles.md),
named `sandbox mode: <cli> (profile <name>)` and evaluated at **that profile's
own** approval level (its `approval`, else `[workers] approval`) rather than the
session-wide one — each naming its declared [`[clis.<name>].sandbox`](sandbox.md#sandboxed-full-auto-workers)
mode: `native`, `wrapper` or `none`. A declared mode is shown as
`wrapper (declared)`: git-paw reports what the config says and does not verify
that the sandbox confines anything.

- ✓ for every CLI while workers run below `full-auto`, declared or not;
- ⚠ for **every** CLI while its level is `"full-auto"` — `[workers]
  approval`, or a worker profile's own `approval = "full-auto"`:
  one that declares no sandbox (nothing confines those prompt-free workers),
  and one that declares a sandbox, shown as `declared, not verified` — a
  declaration alone never passes at `full-auto`;
- ⚠ at any level for a `wrapper` entry whose `command` is itself a known agent
  CLI binary (by name, or by the file it resolves to on `PATH`), not a wrapper;
- ✗ for a CLI whose launch at the effective level would be
  [refused](sandbox.md#sandboxed-full-auto-workers), such as a `native` Codex
  at `full-auto` — the same refusal `git paw start` would report.

It reads the configuration and `PATH` only and runs no CLI and no sandbox. It
covers configured CLIs only; a CLI chosen with `--cli` is warned about at
launch instead.

### The support tier checks

One `✓` per detected CLI, id `clis.support-<cli>`, says where it stands in the
[support matrix](../supported-clis.md): its tier, the version it was verified
against and the date (`supported · verified 1.4.0 (2026-12-01)`), or `not yet
audited`, or `custom CLI: not in the support matrix`. These lines are
informational and never change the exit code; nothing is run to produce them.

### The per-CLI setup checks

Three checks report on [`git paw setup-cli`](cli-setup.md). All are strictly
read-only — they create, modify and delete nothing — and **none can ever be
the reason doctor fails**: they never report ✗.

**Setup state**, one per CLI identity that has setup facts or record entries:

- ✓ when nothing is applied, listing the available items and whether each is
  verified or plan-only;
- ✓ when every recorded entry is present and unchanged, and the target
  settings file holds every entry this binary would plan;
- ⚠ when a recorded entry is missing or has been edited, with a remedy naming
  `--undo`;
- ⚠ when the applied entries are out of date against this version, with a
  remedy naming `--undo` followed by re-applying;
- ⚠ when a **granted helper script** differs from the copy this binary
  bundles, naming its path. This one matters most: the allowlist lets that
  script run without a prompt, so drift in it is drift in what runs
  unprompted. Every allow value in the target settings file is followed —
  git-paw's own entries, ones you wrote, and durable grants the CLI saved
  when someone answered "don't ask again" — and, for each one that names a
  bundled helper at its package path `.git-paw/skills/<package>/scripts/` or
  at `.git-paw/scripts/` (however it is spelled: with `./`, behind `bash` or
  `sh`, or as an absolute path), **every** bundled script in that helper's
  directory is checked, including the shared `_paw_common.sh` preamble the
  helper sources. Scripts are checked in the main checkout and in every
  session worktree, because a granted path is relative and resolves against
  whichever directory the session runs in.

What counts as **applied** is judged against the CLI's target settings file,
not against git-paw's record: a planned entry is applied when that file holds
it at its key path, whoever wrote it. That includes an entry you already had
before you ran `git paw setup-cli`. Setup skips such an entry — there is
nothing to write — and deliberately never records it, because the record
lists only what git-paw itself wrote, so `--undo` can take back exactly that
and nothing else.

The check reads the comparison in both directions. It also warns when the
record holds a permission rule **this version of git-paw no longer plans** — a
grant a previous release wrote and this one has withdrawn. The remedy is the
same either way: `git paw setup-cli <CLI> --undo`, then re-apply the item.
Entries applied by v0.19.0 or earlier name the pre-package `.git-paw/scripts/`
paths, so after the upgrade they are reported this way; doctor leaves them in
place, and only you replace them.

The **absolute-path helper protection** — the two deny rules that name the
main checkout's `.git-paw/skills/` and `.git-paw/scripts/` by absolute path —
is reported by name. An allowlist applied before these rules existed lacks
them; the fix is `git paw setup-cli claude --allowlist --yes`, with no
`--undo` first. Run it yourself after an upgrade: an agent's own permission
checks rightly refuse to edit `.claude/settings.local.json`, so the
orchestrator cannot apply it for you. When the rules name another path, the main checkout has moved:
doctor says so and names the old path. Run `git paw setup-cli claude --undo
--yes` (it only forgets the old record), then `git paw setup-cli claude
--allowlist --yes`, and delete the two old-path rules from
`.claude/settings.local.json` by hand. A main checkout whose path holds any of
`* ? [ ] \ ( )` cannot be named in a rule at all, so doctor warns instead of
reporting OK — see [CLI setup](cli-setup.md#the-protection-rules).

**Broad grants**, an advisory over the allowlist item's target file when it
exists. It lists every `permissions.allow` entry whose shape grants more than
one specific command — a bare tool rule, a single-word prefix grant, a shell
or interpreter wrapper, a state-changing `git` or `git-paw` subcommand, a
far-reaching command like `rm` or `curl` (a loopback `curl` is exempt), a
file-tool rule anchored at the filesystem root or your home directory, or a
helper grant — at its package path or at its `.git-paw/scripts/` compatibility
path — broader than git-paw's own entry for that helper. The state-changing
git-paw subcommands are `start`, `add`, `remove`, `stop`, `pause`, `purge`,
`init`, `add-cli`, `remove-cli`, `setup-cli` and `finish` — so a durable
`git paw finish` grant, which would let an agent integrate a branch without a
prompt, is listed.

Entries are abbreviated to the tool name and the first two words of the
specifier, each capped in length (a bundled helper path is always printed
whole, however long). That bounds the common way a secret ends up
in a rule — a long URL carrying a token — but it is a mitigation, not a
guarantee: a short rule that is itself a secret cannot be told apart from a
short rule that is not, so treat doctor output as you would the settings file
it reads. An unparseable file is reported as "not inspected", without its
content.
git-paw's own planned entries are never listed, whoever added them.

This advisory is a report over stored rules, not a decision about any prompt.
git-paw does not edit these entries and never acts on them — reviewing and
removing the ones you did not intend is yours to do.

**Grant residue** (`project CLI grant residue`) sits beside the advisory and
answers a narrower question: not "is this rule broad?" but "is this a
known-dangerous leftover?". It reads the **main checkout's**
`.claude/settings.json` and `.claude/settings.local.json`, and reports ⚠ when
either holds one of exactly three things:

| Residue | Example | Why it matters |
|---|---|---|
| A `permissions.allow` entry granting `curl` with any arguments | `Bash(curl *)`, `Bash(curl:*)`, `Bash(curl*)` | an unrestricted network client |
| A `permissions.allow` entry naming a helper script with a keystroke or verdict subcommand | `Bash(.git-paw/skills/orchestrator/scripts/sweep.sh approve *)`, `Bash(.git-paw/scripts/sweep.sh verified *)`, `Bash(.git-paw/skills/orchestrator/scripts/sweep.sh *)` | it lets an agent session approve its own permission prompts, or publish an orchestrator verdict, without a prompt |
| A `permissions.allow` entry naming the pass-through fetch subcommand | `Bash(.git-paw/skills/docs-fetch/scripts/docs-fetch.sh get *)`, `Bash(.git-paw/scripts/docs-fetch.sh get *)` | it passes an arbitrary URL through, so a session can read any file it names or send repository content to any host |
| A `permissions.allow` entry naming any other subcommand the grant table withholds | `Bash(.git-paw/scripts/sweep.sh classify *)` | a helper subcommand the grant table deliberately withholds from the allowlist item |
| A top-level `allowed_bash_prefixes` key | — | the inert seed git-paw wrote before v0.16.0; it grants nothing in the current CLI and is pure leftover |

Each entry is reported with the reason true of the subcommand it actually
reaches, and a rule reaching several — a whole-script wildcard reaches all of
them — is reported by the gravest.

The helper rules are matched by the helper's name wherever it appears in the
specifier, so the package path (`.git-paw/skills/<package>/scripts/…`), the
compatibility path (`.git-paw/scripts/…`), an absolute or an
interpreter-prefixed path are caught alike. A wildcard is matched in or across the subcommand position: both
`Bash(.git-paw/scripts/sweep.sh *)` and `Bash(.git-paw/scripts/sweep.sh ap*)`
reach `approve`. Two things are deliberately **not** residue: a specific loopback rule
such as `Bash(curl -s http://127.0.0.1:9119/status)`, which names one
endpoint rather than granting the client; and `Bash(.git-paw/scripts/broker.sh *)`,
because the grant table grants that helper whole — it is one of git-paw's own
entries.

Only `Bash` rules can be residue — a `Read` or `Edit` rule naming a helper
grants reading or writing that file, not running it.

The remedy is **by hand**. git-paw never rewrites a grant it did not write, so
it names each file and each matching entry and leaves the removal to you. The
check is ✓ when neither file holds a match, and ⚠ stating the file was not
inspected when one of them exists but is not valid JSON. When neither file
exists there is nothing to report and the check is not shown at all.

Entries are abbreviated as in the advisory above, with the same caveat — it
bounds what is printed rather than guaranteeing a secret never appears. A
helper grant gets one extra protection: it is rendered from the word naming
the helper, so an environment assignment in front of it, which is exactly
where a token would sit, is replaced by `…` instead of printed.

Like the other two, it is read-only, never reports ✗, and never influences
how a prompt is handled.

A rule can appear in both reports — `Bash(curl *)` is both broad and residue.
That is intended: one is advice about breadth, the other names a specific
danger.

### The spec-workflow reachability check

A [spec-driven launch](spec-driven-launch.md) submits your spec tool's
workflow command — `/opsx:apply` for OpenSpec — as a
[second message](spec-driven-launch.md#the-workflow-entry-point) once the
agent's pane goes idle. That command's definitions are installed by the spec tool into an
agent-CLI directory at the repository root (for `claude`:
`.claude/commands/opsx/apply.md` and
`.claude/skills/openspec-apply-change/SKILL.md`), and that directory is
frequently gitignored. `git worktree add` populates a new worktree from a
**commit**, so a sibling worktree never sees an uncommitted definition and the
agent quietly replaces the spec workflow with an ad-hoc one. The **spec
workflow** check surfaces that before you launch.

Each spec-driven worker CLI the discovered specs resolve to is judged on its
own. Where a CLI keeps its command definitions is looked up by its CLI family,
so a custom `[clis.<name>]` entry of the `claude` family is checked at the same
locations as `claude` itself:

- ✓ when a definition is **committed** at the main checkout's `HEAD` — every
  new worktree checks it out, whatever the placement. Staging it is not
  enough: an index entry does not travel into a new worktree;
- ✓ when [`worktree_placement`](worktree-placement.md) is `child` and a
  definition exists at the repository root — the worktree sits under the root,
  so the CLI's ancestor search still finds it;
- ⚠ when the CLI's locations are known and no definition reaches the
  worktrees — either placement is `sibling` and every definition found at the
  root is uncommitted, or none is found at all. The finding names the command,
  the unreachable CLIs (and only those — a reachable CLI alongside them passes
  silently), and the locations checked.

Under `sibling` placement the remedy offers both fixes: **commit the command
definitions** so every new worktree checks them out, or set
`worktree_placement = "child"` so the worktrees sit under the repository root.
Under `child` placement the only cause left is that no definition exists at
all, so the remedy points at installing it with your spec tool and committing
it.

Definitions are looked for in the **main checkout**, so running doctor from
inside an agent's worktree — which never carries them itself — reports the same
verdict as running it at the repository root.

One state is reported rather than warned about:

- ✓ **not applicable** when the resolved spec format declares no workflow
  entry point (Markdown, Spec Kit, Superpowers, or no spec system), or
  when no spec-driven worker CLI resolves — there is nothing to reach.

A CLI whose definition locations git-paw does not know is ⚠ **could not be
verified**. Where a CLI keeps its command definitions is per-CLI knowledge;
git-paw lists only the locations verified against a real install (today,
`claude`) and never guesses a path — but a check it could not make is not
shown as passing. The remedy names `[worktree.env] copy`: list each of that
CLI's command definition files there and git-paw copies them into every new
worktree (see [Spec-Driven Launch](spec-driven-launch.md#workflow-commands-in-worktrees)),
or commit them.

Like the setup checks, this one is read-only and **never ✗** — an unreachable
workflow degrades a launch, it does not block one.

### The coordination check is project-agnostic

The gate-command verbs doctor probes come from **your** `[orchestrator.gates]`
configuration — the resolved stack preset — never from a hard-coded toolchain.
A Node project configured with `test_command = "npm test"` sees `npm` checked; a
Go project sees `go`. git-paw never assumes every consumer builds with the
toolchain it happens to use itself.

## Machine-readable output

`--json` emits the same checks as one JSON document and suppresses the human
rendering. The exit-code contract is identical, so scripts and agents can branch
on either.

```bash
git paw doctor --json
```

```json
{
  "schema_version": 1,
  "status": "warn",
  "checks": [
    {
      "id": "environment.git",
      "group": "Environment",
      "name": "git",
      "status": "ok",
      "detail": "git version 2.39.5 (/usr/bin/git)",
      "remedy": null
    },
    {
      "id": "spec-system.format",
      "group": "Spec system",
      "name": "spec system",
      "status": "warn",
      "detail": "no spec system configured — spec-driven launch is unavailable",
      "remedy": "add a [specs] section to .git-paw/config.toml … or pass --specs-format"
    }
  ]
}
```

The document also carries a `support` array, one entry per CLI detected on
your PATH or declared in `[clis.*]`:

```json
"support": [
  { "binary": "claude", "tier": null, "verified_version": null, "verified_on": null, "custom": false },
  { "binary": "my-agent", "tier": null, "verified_version": null, "verified_on": null, "custom": true }
]
```

`tier` is `launch-only`, `supported`, `first-class`, or `null` (not audited, or
a custom CLI); see the [support matrix](../supported-clis.md).

Every entry carries `id`, `group`, `name`, `status` (`"ok"` / `"warn"` /
`"fail"` / `"skipped"`), `detail`, and `remedy` (`null` on a ✓). `id` is a stable
`<group>.<check>` identifier that scripts can match on; rewording a check never
changes it. `skipped` marks a check that was not evaluated. The top-level
`status` is the worst evaluated check, so it is never `skipped`. The document
follows the [machine-readable output contract](../cli-reference.md#machine-readable-output).

## Live smoke check

Doctor is **static** by default: it inspects, and never spawns a tmux session or
an AI CLI. Pass `--live` to add a **Live smoke** group that runs the full session
lifecycle (`start` → `add` → `remove` → `stop`) against an isolated throwaway
repository and a dummy CLI, and folds the verdict in as one more check:

```bash
git paw doctor --live
```

This is the same harness the internal `git paw selftest` command drives — see
[Selftest](selftest.md) for the full isolation recipe. It is slower, it needs
tmux, and it is the only arm of doctor that writes anything: strictly inside its
own `.git-paw/tmp/` sandbox, which it removes again on both the success and
failure paths. A skip (no tmux) is ⚠, not ✗ — the Environment group already
reports a missing tmux as the hard failure.

### Checking one CLI against your install

```bash
git paw doctor --live --cli claude
```

`--cli` (repeatable, only with `--live`) launches the named CLI at `manual`, with
no prompt, in a throwaway repository on a private tmux server, then stops it
with interrupt and end-of-input and removes the repository. It runs the CLI
with your environment, so the CLI may write its own state as on any start.
Five checks follow, ids `live-smoke.cli-<name>-<check>`:

| Check | ✓ | ⚠ | ✗ |
|-------|---|---|---|
| `detection` | the version parses; the line names the matrix's verified version beside it | the banner named no version | not on PATH |
| `launch` | started | | the launch failed |
| `readiness` | its readiness marker showed | the marker did not show: its idle screen may have changed | a start-up dialog git-paw cannot answer, or the CLI reports it is unavailable (the line is quoted) |
| `liveness` | the foreground process reads as alive | the process could not be read | it read as a shell |
| `exit` | it exited and reads as not alive | it kept running | |

A CLI with no prompt profile of its own reports `readiness` as ✓ with the note
that readiness was not verified, since the embedded default is not evidence
for it. Compare the installed and verified versions on the `detection` line.
A ⚠ is a reason to re-capture that CLI (see
[Adding or re-verifying a CLI](../contributing.md#adding-or-re-verifying-a-cli)),
not a reason to stop using it.

## Configuration

Doctor introduces no configuration fields. It reads the configuration you
already have (`[broker]`, `default_mode`, `[orchestrator]`, `[workers]`, `[drive]`, `[specs]`, `[clis.*]`,
`worktree_placement`, `default_spec_cli` / `default_cli`) and reports what it
resolved.
