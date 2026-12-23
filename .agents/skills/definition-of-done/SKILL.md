---
name: definition-of-done
description: The completeness check for a git-paw change — a change is done only when every dimension is satisfied. Use as the author before you call the change done, and when reviewing it, to confirm nothing was skipped. Ties together spec, code, tests, docs, security, safety, and export-agnosticism via the per-dimension standards skills; it is the AGENTS.md Change Checklist as one skill.
license: MIT
compatibility: git-paw
---

# Definition of Done

A git-paw change is **done** only when every applicable dimension below is satisfied. The author
checks this before calling it done; the reviewer confirms that nothing was skipped. Each dimension has
its own skill — this is the index that ties them together.

## Dimensions (each links its standard)

- **Spec** — the behavior is specified (OpenSpec); every SHALL/MUST has a WHEN/THEN scenario, and the
  capability set stays lean and coherent, per `spec-organization`. (the spec-driven / opsx workflow)
- **Code** — conforms to `code-standards` (patterns, no `unwrap`/`expect`, docs, contracts kept).
- **Tests** — behavioral, right-layer, and every scenario covered, per `test-strategy`.
- **Docs** — complete and consistent across the four layers, per `doc-completeness`; `mdbook build` passes.
- **Security & safety** — passes `security-and-safety-review`: untrusted input (names, requests, config,
  paths, secrets, deps) AND git-paw's own reach (nothing lost, nothing pushed or deleted that it
  shouldn't).
- **Export-agnosticism** — if the change touches an export, it passes `export-agnosticism`.
- **Backward-compat** — version 3 configs, state records and `--json` readers of earlier v0.24.x
  releases keep working; exit codes keep their meaning.

## The done checklist

- [ ] Spec updated; every scenario mapped to a test.
- [ ] Code conforms (code-standards); `just check` green.
- [ ] Tests behavioral + covering (test-strategy); full suite green vs merge-base.
- [ ] Docs complete across all four layers (doc-completeness); `mdbook build` passes.
- [ ] Security & safety reviewed (security-and-safety-review — untrusted input + what git-paw could lose).
- [ ] Export-agnostic if it touches an export (export-agnosticism).
- [ ] Backward-compatible; no contract broken.

A change missing any **applicable** dimension is NOT done — finish it, or explicitly scope it out with
a reason recorded in the change.

---

Repo-local dev skill; it is the AGENTS.md Change Checklist.
