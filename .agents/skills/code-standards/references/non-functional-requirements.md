# Non-Functional Requirements (git-paw)

These are the quality attributes behind the rules in `SKILL.md`. They conflict; this file says which one
wins, so the author and the reviewer reason from the same order.

## The attributes

### Top tier

git-paw **rewrites branches, moves the base branch and pushes, often with nobody watching**. A failure
in one of these costs somebody their work:

- **Safety and security** — a journal before every rewrite · fast-forward only · a lease on every
  force-push · deleting only what git-paw made · argument lists, never a shell · config read from the
  base branch · private state files.
- **Reliability when unattended** — restore after a failure, a signal or a kill · time limits on checks,
  hooks and host commands · locks a killed command never leaves · one failure doesn't stop the other
  branches · running it again is safe.
- **Stable contracts** — config keys, `--json`, exit codes and state files only grow · an older record
  still loads · a newer one is refused with the upgrade to make.

### Must-haves

- **Maintainability** — a small code base (12,000 production lines for v0.24.0), decisions in `core/`, no
  drive-by edits.
- **Testability** — ports with fakes, use cases tested in-process against real git, the `test-strategy`
  skill.
- **Documentation** — `--help`, README, mdBook and rustdoc agree with the code and with each other.

### Second tier

- **Debuggability** — `doctor`, each check's saved output, messages that name the next command.
- **Portability** — macOS, Linux and WSL; no parsing of output that changes with the language.
- **Composability** — stdout for the result, stderr for the rest, `--json`, exit codes.
- **Vendor neutrality** — no agent vendor or host in the core; presets and docs name them.
- **Supply chain and licences** — `cargo deny` and `cargo audit`, few dependencies, a pinned MSRV.
- **Privacy** — nothing leaves the machine but what git and the host's own CLI send.
- **Developer experience** — good defaults, `land --dry-run` with no config at all.

## Conflicts and how they resolve

| Conflict | Tension | Resolution |
|---|---|---|
| **Safety ↔ Convenience** | A refusal stops a batch at night. | Refuse, hold that one branch and go on with the rest. Overriding takes a flag or a yes at a terminal, and commits the local branch lacks can't be overridden at all. |
| **Contracts ↔ Maintainability** | A key or JSON shape turns out ugly. | Keep it; refactor behind it. A new `schema_version` or config version is the only way to change it. |
| **Security ↔ Contracts** | A fix changes what users see. | Security wins, as a named change in the changelog, never silently. |
| **Testability ↔ Simplicity** | A port adds indirection. | Add one only for something outside the program. No trait for a single in-program use. |
| **Reliability ↔ Simplicity** | Handling kills, sleep, full disks and odd names is a lot of code. | Handle what can lose work or hang a run. Elsewhere, fail with a clear message. |
| **Debuggability ↔ Privacy** | Saved check output can hold secrets. | It stays in private local files and goes after 30 days. |
| **Machine ↔ Human output** | Good text changes; scripts need it stable. | `--json` is the contract; the text may change. |

## The order

When two collide and no row above fits:

> **Safety → Correctness and reliability → Contract stability → Internal quality → Convenience.**

## Using this in a review

Ask: **does this change trade a higher attribute for a lower one?** If so, its proposal must say so and
why. Always reject:

- a rewrite, reset or delete with no way back;
- a wait with no time limit;
- a changed or removed key in the config, `--json` or a state file without a new version;
- anything that sends local content somewhere git or the host's CLI wouldn't.
