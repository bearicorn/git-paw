---
name: spec-organization
description: Keep the OpenSpec capability set lean, grouped by concern, traceable, and readable as documentation — the spec audit. Use when authoring a new capability, archiving a change, consolidating or auditing specs, or preparing the contract for a release. Covers capability granularity, what belongs in which capability, contract-preserving verbatim reorganization, RFC-2119 and GIVEN/WHEN/THEN authoring, the requirement-to-test rule, the docs include-coupling, and the errors an audit must catch.
license: MIT
compatibility: git-paw
---

# Spec Organization

Use when authoring, archiving, consolidating or auditing specs. The specs are git-paw's contract AND
render as the docs' Specifications page, so they must stay lean, coherent, traceable and true.

Until v0.24.0's change is archived, they are in `openspec/changes/landing-first-core/specs/`; after that
in `openspec/specs/`.

## 1. Capabilities: group by concern

- **One change ≠ one permanent capability.** The set should read like a map of what git-paw does, not
  like a changelog: today `landing`, `verification`, `worktree-provisioning`, `config-v3`,
  `state-store`, `branch-status`, `cleanup`, `diagnostics` and `agent-help`.
- **Merge** a capability of one requirement into the one it belongs to, and a cluster that is split finer
  than anyone reads it.
- **Keep apart** what a reader would look up on its own.
- **A requirement goes with the feature it describes**, docs and output included. Only a rule that holds
  everywhere (exit codes, `--json`, how config is read, how state is written) is stated once, in the
  capability that owns it, and not repeated.

## 2. Reorganizing without changing the contract

- Move every `### Requirement:` section **verbatim**: its prose and ALL its `#### Scenario:` blocks. Never
  drop, weaken or reword one, except a correction you name as such.
- The only new prose in a merge is the `## Purpose` paragraph.
- **Count**: the number of `### Requirement:` lines is the same before and after. A difference is a lost or
  doubled one.
- No scenario may lose the test that covers it.

## 3. Authoring rules

- RFC 2119 keywords: **SHALL/MUST** (mandatory), **SHOULD** (recommended), **MAY** (optional).
- Every requirement has at least one WHEN/THEN scenario, and one scenario describes one behavior. Every
  scenario has at least one test that fails when the behavior breaks.
- **Validator trap:** the FIRST non-blank line after `### Requirement:` must contain SHALL or MUST, or
  `openspec validate --strict` rejects it.
- Every spec has a real `## Purpose`, never a placeholder.
- Say what a person or script can observe: the exit code, the text, the files, what git shows. Not which
  function does it.
- Author through the `opsx:*` skills, not hand-rolled file writes, except when amending a change that
  already validated. `openspec validate <change> --strict` must pass.

## 4. Specs as documentation

- The Specifications page `{{#include}}`s spec files **by path**: a rename, a merge or an archive breaks
  `mdbook build`. Fix `docs/src/specifications/README.md` in the same commit.
- Its table lists every capability with the text of its `## Purpose`.
- Keep the specs (the contract) apart from the user guide (how to), and link the two.

## 5. Errors an audit must catch

- **The spec lags tested code:** amend the spec to the shipped, tested behavior; never leave a SHALL the
  code contradicts.
- **Phantom commands:** a command, flag or key the spec names that doesn't exist.
- **A "there is no X"** after X shipped.
- **Version-stamped wording** in a permanent requirement ("in v0.24.0 …").
- **A list that drifted** from the code: results, exit codes, keys, reasons.
- **A scenario no test covers**, or a test whose name promises more than it checks.

## 6. Archiving

- `openspec archive <change> -y` merges a change's specs into `openspec/specs/`. Correct the deltas first,
  so the corrections go along.
- When you reorganize `openspec/specs/` directly, a sibling change whose deltas are already in it is
  archived with `--skip-specs`.

Related skills: `test-strategy` (scenario to test), `doc-completeness` (the Specifications page),
`definition-of-done`.
