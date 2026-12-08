## 1. Done instruction

- [ ] 1.1 `boot-block.md` and `boot-block-mcp.md` DONE sections: commit first, then publish `done` once after the final commit, code changes included; keep the uncommitted-changes warning; drop "SHALL NOT publish anything manually for tasks that produce code changes"
- [ ] 1.2 Coordination `SKILL.md`: "Automatic status publishing" lists the done publish; "Report done with specific exports (optional)" becomes "Add exports to the done publish"; no section calls `done` optional
- [ ] 1.3 Tests: replace `boot_block_done_section_scopes_manual_done_to_code_less_tasks` with `boot_block_done_section_requires_done_after_final_commit` (both forms); update `boot_block_done_section_leads_with_commit_instruction` and `boot_block_done_section_names_committed_status_published_by_hook`
- [ ] 1.4 Tests: `coordination_skill_automatic_publishing_names_done_signal`, `coordination_skill_never_calls_done_optional`, `boot_block_and_coordination_skill_agree_on_done`

## 2. Boot-block form

- [ ] 2.1 Add an MCP-attached fact to the worker launch, set by the launch builder and `false` on every launch path today; no MCP wiring in this change
- [ ] 2.2 `boot_block_for_id` renders the MCP form only when the CLI is MCP-capable and the launch attaches the server
- [ ] 2.3 `boot-block-mcp.md`: each of the four sections names its pre-expanded `broker.sh` fallback for a missing or failing tool
- [ ] 2.4 Tests: `boot_block_mcp_capable_without_attached_server_uses_helper_form`, `agent_cli::tests::boot_form_needs_capability_and_attached_server`, `boot_block_mcp_form_names_helper_fallback_per_event`
- [ ] 2.5 Update `tests/cli_launch_identity_e2e.rs::mcp_opt_in_reaches_worker_boot_prompt` to the helper-form expectation and rename it `mcp_opt_in_without_attached_server_reaches_worker_as_helper_form`; update the `cli-provider` end-to-end family test the same way

## 3. Committed-idle check

- [ ] 3.1 `[drive] committed_idle_seconds` (default 300, `0` off) in `src/config/supervisor.rs`, `src/config/validate.rs`, the init template and `docs/src/configuration/README.md`
- [ ] 3.2 Pure decision in `src/supervisor/drive/decide.rs`: committed, no modified files, idle empty input box, tip unchanged for the window, no pending correction; deduped per (agent, tip)
- [ ] 3.3 Nudge text asset naming the `broker.sh --agent <id> artifact` invocation; delivered through the existing submit-and-verify path
- [ ] 3.4 `committed-idle` escalation recorded on the broker and in the exit summary; no headless one-shot; not progress
- [ ] 3.5 Tests (table-driven in `decide.rs`): `committed_idle_worker_is_nudged_and_escalated_once`, `committed_idle_never_publishes_on_the_workers_behalf`, `committed_idle_requires_every_condition`, `committed_idle_rearms_on_new_tip`, `committed_idle_zero_window_disables`; `config::tests::committed_idle_seconds_rejects_negative`

## 4. Docs and release

- [ ] 4.1 User guide coordination chapter: workers publish `done` after the final commit; the MCP form needs an attached server
- [ ] 4.2 CHANGELOG entry, including the behaviour change for `family = "claude"` and `mcp = true` workers
- [ ] 4.3 `openspec validate worker-done-signal --strict` passes
