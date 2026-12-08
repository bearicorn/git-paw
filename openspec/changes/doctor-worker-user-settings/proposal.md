## Why

Dogfooding git-paw 0.22.0 in peer-4-poker (notes `git-paw-0.22.0-issues.md`, issue 7) showed that
a worker profile's own settings never applied:

- The operator pointed workers at a separate Claude Code config folder (`~/.claude-play-worker`),
  whose `settings.json` turns off commit attribution.
- git-paw launches claude-family workers with `--setting-sources project,local`
  (`src/agent_cli/mod.rs`, from `worker-operator-isolation`), so Claude Code never reads that file.
- All 7 worker commits carried `Co-Authored-By: Claude`, and nothing warned about it.

The isolation is right by default: it keeps the operator's personal settings, hooks and plugins
out of workers. git-paw already has the opt-out for a separate worker folder:
`inherit_operator_config = true` on a `[clis.<name>]` wrapper entry, documented in Customising
Workers. The gap is that nothing tells the operator when they need it.

## What Changes

- `git paw doctor` gains one check in the CLIs group, id `clis.worker-user-settings`.
- When `CLAUDE_CONFIG_DIR` is set in the environment doctor runs in, `$CLAUDE_CONFIG_DIR/settings.json`
  exists, and a claude-family worker CLI does not set `inherit_operator_config = true`, the check
  reports ⚠. It names the file, the CLI ids, and says workers will not read it.
- The remedy names a `[clis.<name>]` wrapper entry with `inherit_operator_config = true` and links
  to Customising Workers.
- The check is a warning only. It does not change doctor's exit code, any launch, or any file.
- Out of scope: a wrapper script that sets `CLAUDE_CONFIG_DIR` itself. Doctor cannot read that
  reliably, so the check looks only at its own environment.
- Out of scope: a line in the `start` plan, and git-paw writing settings into a worktree.

## Impact

- `src/doctor.rs`: a new probe and check function in the CLIs group; the probe is gathered where
  the other CLI probes are.
- `docs/src/user-guide/customising-workers.md` and the doctor section of
  `docs/src/cli-reference.md`: the new row.
- Spec `preflight-diagnostics`: one added requirement.
- No change to launch commands, config keys or the doctor JSON schema version.
