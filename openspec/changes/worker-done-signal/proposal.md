## Why

When we dogfooded git-paw 0.21.0 and 0.22.0 in another repository, some workers committed, wrote a final report and went idle without
publishing `agent.artifact { status: "done" }`. The orchestrator learned the work was finished only by
reading the pane.

- 0.22.0 broker log: T019 committed (seq 8) and published `done` (seq 13). T020 committed at seq 22 and
  US2 at seq 29, and neither published `done` until orchestrator feedback (seq 46 and 56).
- The US2 worker said its publishing tools were not available.

There are two causes:

- **The workers get conflicting instructions about `done`.** Both boot-block forms say "SHALL NOT publish
  anything manually for tasks that produce code changes" and keep `done` for code-less tasks. The coordination
  skill says to publish `done` once after the final commit, code changes included. The specs disagree
  in the same way: `boot-block` requires the first rule and `skill-agent` the second.
- **The MCP form points at tools that do not exist.** A `family = "claude"` CLI is MCP-capable, so its
  workers get the MCP form, which says git-paw's MCP server is "already connected". No launch path
  attaches that server to a worker. The publish tools are missing, and the MCP form names `broker.sh`
  only for `poll`.

## What Changes

- Both boot-block forms tell the worker to publish `done` once after its final commit, code changes
  included. The coordination skill's other sections stop contradicting this.
- The MCP form is rendered only when the worker's launch attaches git-paw's MCP server. No launch path
  does that today, so every worker gets the `broker.sh` form. This change adds no MCP wiring.
- When the MCP form is rendered, it names the `broker.sh` command for each event as the fallback for
  when the publish tools are missing.
- The drive loop watches for a worker that committed and then went quiet: status `committed`, no modified
  files, an idle input box and no new commit for `[drive] committed_idle_seconds` (default 300). It sends
  that worker one nudge asking it to publish `done` if it is finished, and records one `committed-idle`
  escalation for the orchestrator. It never publishes `done` for a worker.

## Impact

- `assets/agent-skills/coordination/assets/boot-block.md`, `boot-block-mcp.md` and `SKILL.md`.
- `src/skills.rs` (form choice, boot-block tests), `src/agent_cli/mod.rs` and the launch paths (an
  MCP-attached fact that is `false` everywhere).
- `src/supervisor/drive.rs` and `src/supervisor/drive/decide.rs` (committed-idle check), a new nudge
  asset, `src/config/supervisor.rs` and `src/config/validate.rs` (the new key), the config template and the
  configuration reference.
- Specs: `boot-block`, `cli-provider`, `skill-agent`, `supervisor-unattended-operation`.
- Behaviour change: `family = "claude"` and `mcp = true` workers now get the `broker.sh` form.
  `tests/cli_launch_identity_e2e.rs::mcp_opt_in_reaches_worker_boot_prompt` changes accordingly.
