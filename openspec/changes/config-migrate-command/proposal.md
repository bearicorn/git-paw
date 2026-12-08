## Why

Upgrading peer-4-poker to git-paw 0.21.0 (notes `git-paw-0.21.0-issues.md`, issue 3) needed a
manual config migration:

- `git paw init` on a version-1 config printed "Left .git-paw/config.toml unversioned" and only
  pointed at `git paw config check`.
- No command rewrites the file, so each `[supervisor]` key was moved by hand to `[orchestrator]`,
  `[orchestrator.gates]`, `[workers]` and `[drive.correction]`.
- git-paw already knows the full mapping (`V1_TO_V2` in `src/config/migrate.rs`) and applies it in
  memory on every load. The only rewrite on disk today is the side effect of `add-cli` and
  `remove-cli` on the global file, which re-serializes the config and loses every comment.

## What Changes

- New command `git paw config migrate [--dry-run] [--path <file>]`.
- By default it migrates the repository's `.git-paw/config.toml`. The user-level file is migrated
  by passing its path with `--path`.
- It rewrites a version-1 file in the version-2 layout with the existing migration step: every
  `[supervisor]` key moved, the two deprecated auto-approval tables dropped, the version-1
  `"auto"` kept as `"accept-edits"`, the implied `[dashboard] enabled = true` written, and
  `version = 2` set.
- The rewrite keeps comments, blank lines and the order of untouched keys. It edits the document
  with `toml_edit`, which becomes a new dependency.
- The rewritten file loads to a configuration equal to the original's.
- `--dry-run` prints a unified diff and writes nothing.
- A second run reports that the file is already version 2 and changes nothing.
- Exit codes: 0 when migrated or nothing to do; 1 when the file is missing, does not parse,
  declares an unsupported version, or has a version-1 key together with its version-2 key.
  `--dry-run` uses the same codes. On exit 1 nothing is written.
- `git paw init`'s "Left .git-paw/config.toml unversioned" line, `git paw config check`'s
  version-1 findings and doctor's version-1 row point at `git paw config migrate`.
- Loading a config still never writes it. Only the explicit command rewrites the file.

## Impact

- `Cargo.toml`, `Cargo.lock`: add `toml_edit`; check it with `cargo deny check` and `cargo audit`.
- `src/config/migrate.rs`: a comment-preserving apply of `V1_TO_V2` on a `toml_edit` document,
  driven by the same table as the in-memory step.
- `src/cli.rs` (`ConfigAction::Migrate`), a new command handler, `src/init.rs`,
  `src/config/validate.rs`, `src/doctor.rs`: the command and the new pointers.
- `docs/src/cli-reference.md`, `docs/src/configuration/README.md`: the command and the upgrade
  steps.
- Specs `core-configuration` (the command, the pointers, the load-never-writes scenario) and
  `preflight-diagnostics` (config check and doctor remedies).
