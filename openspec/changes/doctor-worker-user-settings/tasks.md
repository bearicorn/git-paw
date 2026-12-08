## 1. Probe

- [ ] 1.1 Add a `WorkerUserSettingsProbe` to `src/doctor.rs`: the `CLAUDE_CONFIG_DIR` value from the process environment, whether `<dir>/settings.json` exists, and each considered worker CLI id with its family and `inherit_operator_config` value
- [ ] 1.2 Build the considered CLI list from `default_cli`, `default_spec_cli`, preset CLIs and worker profile CLIs, falling back to the built-in `claude` when none is configured and it resolves on PATH
- [ ] 1.3 Gather the probe where the other CLI probes are gathered; read the environment and file system there only, never in the check function

## 2. Check

- [ ] 2.1 Add `check_worker_user_settings(probe) -> CheckResult` in the CLIs group with id `clis.worker-user-settings`
- [ ] 2.2 ⚠ detail names the settings file, each CLI id without `inherit_operator_config = true` and `--setting-sources project,local`; the remedy names a `[clis.<name>]` wrapper with `inherit_operator_config = true` and the Customising Workers URL
- [ ] 2.3 ✓ when the variable is unset or empty, the file is absent, or every considered CLI inherits; ○ when no considered CLI is claude-family
- [ ] 2.4 Wire the check into the report so it appears in text and `--json` output

## 3. Tests

- [ ] 3.1 Table-driven unit test of `check_worker_user_settings` over the variable (unset / empty / set), the file (present / absent) and the CLIs (none claude-family / one without the key / all inheriting), one row per spec scenario
- [ ] 3.2 Test that a ⚠ from this check alone leaves the doctor exit code at 0
- [ ] 3.3 Test that the probe builder considers preset and worker profile CLIs, and the built-in `claude` fallback

## 4. Docs

- [ ] 4.1 `docs/src/user-guide/customising-workers.md`: say that doctor flags a worker config folder whose settings workers will not read, and that the check reads only the environment git-paw runs in, not a wrapper script
- [ ] 4.2 `docs/src/cli-reference.md`: list the `clis.worker-user-settings` check under `git paw doctor`
- [ ] 4.3 CHANGELOG entry under the next release
