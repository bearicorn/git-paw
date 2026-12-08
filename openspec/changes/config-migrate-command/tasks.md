## 1. Dependency

- [ ] 1.1 Add `toml_edit` to `Cargo.toml` (pin a release at least two weeks old) and update `Cargo.lock`
- [ ] 1.2 Run `cargo deny check` and `cargo audit`; record the licence and any advisory, and stop if either fails

## 2. Comment-preserving migration

- [ ] 2.1 In `src/config/migrate.rs`, add an apply of `V1_TO_V2` on a `toml_edit::DocumentMut`: move keys and sub-tables with their decor, drop the two deprecated tables, rewrite `"auto"` to `"accept-edits"`, copy an `approval_args` key `auto`, write the implied `[dashboard] enabled = true`, set `version = 2` at the top
- [ ] 2.2 Drive it from the same `V1_TO_V2` table and the same `"auto"` and dashboard rules as `migrate_v1_to_v2`; no second mapping list
- [ ] 2.3 Return a report of moved paths, dropped tables and rewritten values for the stdout line
- [ ] 2.4 Refuse, before writing, a missing file, a parse error, an unsupported version, a version-1/version-2 conflict and `[supervisor]` in a version-2 file

## 3. Command

- [ ] 3.1 Add `ConfigAction::Migrate { dry_run, path }` in `src/cli.rs` with `about`, `long_about` with examples (`git paw config migrate`, `--dry-run`, `--path ~/.config/git-paw/config.toml`) and a `help` string on each flag
- [ ] 3.2 Handler: resolve the repository's `.git-paw/config.toml` unless `--path` is given; print "already version 2" and exit 0 for a version-2 file; otherwise write atomically and print one summary line
- [ ] 3.3 `--dry-run`: print a unified diff labelled with the path, write nothing, same exit codes
- [ ] 3.4 Errors go to stderr with exit 1 and nothing written

## 4. Pointers

- [ ] 4.1 `src/init.rs`: both "Left .git-paw/config.toml unversioned" lines point at `git paw config migrate`
- [ ] 4.2 `src/config/validate.rs`: version-1 path findings name `git paw config migrate` (with `--path <file>` for a non-repository file)
- [ ] 4.3 `src/doctor.rs`: the Config group's version-1 row names `git paw config migrate`

## 5. Tests

- [ ] 5.1 For each `V1_TO_V2` row: migrate a version-1 file, then the load equals the original load
- [ ] 5.2 Comment preservation on a fixture with header, untouched-table and moved-key comments
- [ ] 5.3 `"auto"` rewrite and implied dashboard written by the command
- [ ] 5.4 Dry run leaves bytes and mtime unchanged and prints the diff
- [ ] 5.5 Idempotence: a second run prints "already version 2" and changes nothing
- [ ] 5.6 Exit 1 with nothing written for a missing file, a parse error, a conflict and `[supervisor]` in a version-2 file, with and without `--dry-run`
- [ ] 5.7 `--path` migrates only the named file
- [ ] 5.8 Update the init, config check and doctor tests that assert the `git paw config check` pointer

## 6. Docs

- [ ] 6.1 `docs/src/cli-reference.md`: a `git paw config migrate` section (flags, output, exit codes); update the `git paw init` note that points at `config check`
- [ ] 6.2 `docs/src/configuration/README.md`: next to the migration table, the upgrade steps using `git paw config migrate --dry-run`, then `git paw config migrate`, and `--path` for the user-level file
- [ ] 6.3 CHANGELOG entry under the next release
