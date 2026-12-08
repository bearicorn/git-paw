## 1. Command

- [ ] 1.1 Add `Command::Forget` (no arguments, no flags) to `src/cli.rs` and dispatch it in `src/main.rs`
- [ ] 1.2 Add `forget` in `src/commands/` (a `forget.rs`, or next to `discard_session` in `purge.rs`): take the session lock as `remove` does, find the repository's session, print "No session to forget for this repo." and exit 0 when there is none
- [ ] 1.3 Refuse, changing nothing, when the roster lists agents; the error lists `git paw remove <branch>` for each recorded branch
- [ ] 1.4 Refuse, changing nothing, unless `tmux::session_liveness` returns `Stale` (gone); `Alive`, `AgentsExited` and `Indeterminate` are refused, naming `git paw stop`
- [ ] 1.5 Otherwise drop the record through `discard_session` (`teardown` over an empty roster) and print `Forgot session '<name>'.`; check that it deletes no worktree or branch and kills nothing

## 2. Unit tests

- [ ] 2.1 One table test over (agents recorded, liveness) → forget / refuse-agents / refuse-live, with the refusal text naming each `git paw remove <branch>` or `git paw stop`
- [ ] 2.2 A test over a temp session dir and repo: a down empty session's session file and discovery file are gone, and a branch and worktree kept by an earlier `remove` are unchanged
- [ ] 2.3 No session: exit 0 with the "no session to forget" line; another repository's session is not touched
- [ ] 2.4 `cli.rs` parse tests: `forget` parses, `forget --force` is rejected

## 3. Skill and framing text

- [ ] 3.1 `assets/agent-skills/orchestrator/SKILL.md`: next to "Launch over a stopped session that records no agents", add how to end a finished session: `git paw stop`, `git paw remove <branch>` per agent, `git paw forget`; never `purge` or `remove --force`; report a refused `remove` to the operator
- [ ] 3.2 `assets/delegate-framing.md`: add `forget` to the session verbs a delegate does not run
- [ ] 3.3 Content tests in `tests/orchestrator_skill_content.rs` and `tests/docs_dogfood_notes.rs` for the skill-agent scenarios

## 4. CLI help

- [ ] 4.1 `forget` `about` and `long_about`: drops only a down session's record that lists no agents, never a worktree or branch, steps before it (`git paw stop`, `git paw remove <branch>`), with examples
- [ ] 4.2 `purge` `long_about`: one sentence pointing to `git paw forget` for a stopped session with no agents

## 5. Docs

- [ ] 5.1 `docs/src/cli-reference.md`: add `forget` to the top-level command list and a `## git paw forget` section (usage, what it removes, what it keeps, refusals, exit codes); regenerate the help block from the binary
- [ ] 5.2 `docs/src/user-guide/session-lifecycle.md` "Refilling an emptied session": `git paw forget` when no new wave follows
- [ ] 5.3 Note in the `purge --stale` docs that a session stopped with `git paw stop` is never stale, and name `forget`

## 6. CHANGELOG

- [ ] 6.1 `CHANGELOG.md` Unreleased, Added: `git paw forget` drops a stopped session's record that lists no agents, without touching worktrees or branches, so an agent can end a session without `purge`
