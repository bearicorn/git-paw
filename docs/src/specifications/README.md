# Specifications

git-paw's behaviour is written down as [OpenSpec](https://github.com/Fission-AI/OpenSpec) capability specs:
requirements using `SHALL`, each with WHEN/THEN scenarios that a test checks. v0.24.0's specs are
in the change that builds it,
[`openspec/changes/landing-first-core/specs/`](https://github.com/bearicorn/git-paw/tree/main/openspec/changes/landing-first-core/specs);
once the change is archived they move to `openspec/specs/`, and this page follows them.

| Capability | What it covers |
|------------|----------------|
| [Config version 3](#config-version-3) | The version 3 config file that drives git-paw: its sections, the three layers it is read from, how commands in it are written, and the `config check` and `init` commands that check and write it. |
| [Worktree provisioning](#worktree-provisioning) | Setting up a worktree for a branch so it runs on its own: where it goes, the env files copied into it, folders shared with the main checkout, its own ports and database, and the guards that keep an agent in it from pushing or committing elsewhere. |
| [Verification](#verification) | Named checks that decide whether a branch may land: which ones run, where, with what setup and time limit, how their results are kept and reused, and how a failure that comes from the base is told apart from one the branch caused. |
| [Landing](#landing) | Landing finished branches safely: which branches, onto what, in what order, rebased and gated once on the commit that lands, then fast-forwarded (local mode) or pushed and followed through their requests until they merge (host mode), with every failure put back where it was. |
| [State store](#state-store) | Where git-paw keeps what it knows between runs, outside the repository: one folder per clone, versioned files written atomically and privately, and locks that a killed command never leaves behind. |
| [Branch status](#branch-status) | Showing where each branch stands and the one command that moves it on, so the person or an agent driving git-paw never has to work it out from git and the host by hand. |
| [Cleanup](#cleanup) | Removing what landed branches leave behind (worktrees, branches git-paw created, remote copies it pushed, held refs and records) without ever losing work that hasn't landed. |
| [Diagnostics](#diagnostics) | Checking that git-paw can work in this repository, and repairing what is git-paw's own to repair, including everything v0.23.0 left behind. |
| [Agent help](#agent-help) | What an agent session, or the harness running it, needs to work with git-paw: one help page, machine-readable output it can rely on, and clear answers when it reaches for a v0.23.0 command. |

---

## Config version 3

{{#include ../../../openspec/changes/landing-first-core/specs/config-v3/spec.md}}

---

## Worktree provisioning

{{#include ../../../openspec/changes/landing-first-core/specs/worktree-provisioning/spec.md}}

---

## Verification

{{#include ../../../openspec/changes/landing-first-core/specs/verification/spec.md}}

---

## Landing

{{#include ../../../openspec/changes/landing-first-core/specs/landing/spec.md}}

---

## State store

{{#include ../../../openspec/changes/landing-first-core/specs/state-store/spec.md}}

---

## Branch status

{{#include ../../../openspec/changes/landing-first-core/specs/branch-status/spec.md}}

---

## Cleanup

{{#include ../../../openspec/changes/landing-first-core/specs/cleanup/spec.md}}

---

## Diagnostics

{{#include ../../../openspec/changes/landing-first-core/specs/diagnostics/spec.md}}

---

## Agent help

{{#include ../../../openspec/changes/landing-first-core/specs/agent-help/spec.md}}
