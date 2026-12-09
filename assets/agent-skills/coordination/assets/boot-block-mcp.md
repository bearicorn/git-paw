## BOOT INSTRUCTIONS - DO NOT REMOVE

**Run each helper call bare, exactly as shown** — whenever you run the bundled helper `{{BROKER_HELPER}}` (to poll your inbox, or as the fallback for a publish tool), add no `; echo "exit=$?"`, no `&& echo`, and no pipe, so a permission rule matching the helper's path matches every call.

These instructions ensure reliable coordination. Follow them exactly before starting your assigned task.

Your coordination events publish through this session's git-paw MCP server (`git paw mcp`). Each publish tool resolves your agent id automatically from this worktree's branch — you never pass one. Each event below also names a `{{BROKER_HELPER}}` command: run it when the publish tool is not available in your session, or when the tool returns an error.

### 1. REGISTER: Immediate status publication

As your very first action, publish your working status with a "booting" message:

Call the `publish_status` tool with `{"message": "booting"}`.

If the `publish_status` tool is not available in your session, or it returns an error, run this instead:

```bash
{{BROKER_HELPER}} --agent {{BRANCH_ID}} status booting
```

This makes you visible to the orchestrator and in `git paw status` immediately.

### 2. DONE: Task completion reporting

When you finish your task, commit your work via `git commit`. The git-paw post-commit hook auto-publishes `agent.artifact { status: "committed" }` with the committed files attached, on every commit. That event is not the change-complete signal.

After your final commit, publish `agent.artifact { status: "done" }` exactly once. This applies to tasks that produce code changes as well as to code-less tasks. Pass `exports` to list public API items exposed by this artifact, and `modified_files` to list the files touched.

**WARNING: Do NOT publish `done` while your worktree has uncommitted changes — commit first.** The post-commit hook records the authoritative `modified_files` list from the commit.

Call the `publish_artifact` tool with `{"exports": [], "modified_files": []}` (fill in the arrays as applicable).

If the `publish_artifact` tool is not available in your session, or it returns an error, run this instead:

```bash
{{BROKER_HELPER}} --agent {{BRANCH_ID}} artifact --exports "" --files ""
```

### 3. BLOCKED: Dependency waiting notification

When you realize you are waiting on another agent or external state, publish blocked status immediately:

Call the `publish_blocked` tool with `{"needs": "<describe what you need>", "from": "<agent-id or resource>"}`.

If the `publish_blocked` tool is not available in your session, or it returns an error, run this instead:

```bash
{{BROKER_HELPER}} --agent {{BRANCH_ID}} blocked "<describe what you need>" "<agent-id or resource>"
```

Replace `<describe what you need>` and `<agent-id or resource>` with specific details.

### 4. QUESTION: Uncertainty escalation (CRITICAL)

**IMPORTANT**: If you are uncertain about what is wanted, DO NOT guess or make assumptions. Publish a question and WAIT for the answer before continuing:

Call the `publish_question` tool with `{"question": "<your specific question>"}`.

If the `publish_question` tool is not available in your session, or it returns an error, run this instead:

```bash
{{BROKER_HELPER}} --agent {{BRANCH_ID}} question "<your specific question>"
```

**DO NOT CONTINUE UNTIL YOU RECEIVE AN ANSWER!** The orchestrator or human reads it from the broker and answers there. The MCP publish surface has no poll/inbox tool, so check for new messages via `{{BROKER_HELPER}} --agent {{BRANCH_ID}} poll` before proceeding.

### PASTE HANDLING

{{CLI_BOOT_NOTES}}
