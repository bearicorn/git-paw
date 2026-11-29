## 1. Rules

- [ ] 1.1 Compute the two absolute deny rules from the main checkout's canonical path (`Edit(//<path without leading slash>/.git-paw/skills/**)`, the same for `scripts`); keep the three existing protection rules unchanged
- [ ] 1.2 Plan, write, record and undo them exactly like the existing protection entries; a rule the user already has is not claimed
- [ ] 1.3 Record fact F7 (Claude Code 2.1.332, `--permission-mode auto`, 2026-11-27) in the Claude fact row's comment

## 2. Doctor

- [ ] 2.1 An applied allowlist that lacks either absolute rule, or whose absolute rules name another path, is reported out of date with the command that fixes it

## 3. Tests

- [ ] 3.1 The plan lists both absolute rules for the checkout's path, under `permissions.deny`, in the same file replacement as the grants
- [ ] 3.2 Doctor: missing rules → out of date; rules for another path → out of date; current rules → OK
- [ ] 3.3 Undo removes the absolute rules it added and keeps a user's own copy
- [ ] 3.4 Update the plan and render goldens

## 4. Docs

- [ ] 4.1 `docs/src/user-guide/cli-setup.md`: list the absolute rules and say why (relative rules resolve against each session's working directory); note a moved checkout needs a re-run
- [ ] 4.2 `security-posture.md` if it lists the protection rules; CHANGELOG under Security, telling users to re-run `git paw setup-cli claude --allowlist --yes`

## 5. Gates

- [ ] 5.1 `cargo fmt`, `just lint`
- [ ] 5.2 Targeted tests only; the orchestrator runs the full suite
- [ ] 5.3 `openspec validate helper-protection-absolute-paths --strict`
