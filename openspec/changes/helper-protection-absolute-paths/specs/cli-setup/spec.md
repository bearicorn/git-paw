## MODIFIED Requirements

### Requirement: The allowlist item guards the granted helpers against silent modification

Because an allowed helper runs without a prompt, the allowlist item SHALL, in the same file and the
same write, add the protection rules the fact row declares, so that an agent session anywhere in the
repository cannot change what a granted entry runs without a prompt:

- `Edit(**/.git-paw/skills/**)` in `permissions.deny`, refusing the CLI's file-editing tools on any
  installed skill package — the granted helpers under its `scripts/` included — at any depth under
  the session's working directory;
- `Edit(**/.git-paw/scripts/**)` in `permissions.deny`, refusing the same tools on any compatibility
  helper-script directory at any depth;
- `Edit(**/.git-paw/config.toml)` in `permissions.ask`, so a change to the configuration the helpers
  read (for example the broker address) always prompts;
- `Edit(//<main-checkout>/.git-paw/skills/**)` and `Edit(//<main-checkout>/.git-paw/scripts/**)` in
  `permissions.deny`, where `<main-checkout>` is the main checkout's canonical absolute path without
  its leading `/`. The relative rules resolve against each session's working directory, so they do
  not cover the main checkout's helpers when a worker reaches them by absolute path from its own
  worktree; these two rules do.

The allowlist entries SHALL NOT be planned without these protection rules, and the fact row SHALL be
marked verified only after the protection has been confirmed against the CLI for the file-editing
tools and for the filesystem commands the CLI auto-approves in its edit-accepting mode. That
confirmation SHALL cover the package-path entries and both deny rules above; a confirmation made
only for the pre-package `.git-paw/scripts/` entries and rule SHALL NOT count, and without a
confirmation that covers them the item is plan-only (*An item whose facts are unverified is
plan-only*).

#### Scenario: Protection is planned with the grants

- **WHEN** the allowlist item is planned for `claude`
- **THEN** the plan SHALL list `Edit(**/.git-paw/skills/**)` and `Edit(**/.git-paw/scripts/**)` under `permissions.deny`
- **AND** it SHALL list `Edit(**/.git-paw/config.toml)` under `permissions.ask`
- **AND** the protection entries SHALL be written in the same file replacement as the allow entries

Test: `cli_setup::plan::tests::protection_is_planned_with_the_grants_in_one_file, cli_setup::facts::tests::protection_rules_accompany_the_grants`

#### Scenario: A protection rule the user already has is not claimed

- **GIVEN** `permissions.deny` already contains `Edit(**/.git-paw/scripts/**)`
- **WHEN** the allowlist item is applied
- **THEN** that entry SHALL appear exactly once
- **AND** the setup record SHALL NOT list it

Test: `cli_setup::plan::tests::a_protection_rule_already_present_is_not_planned`

#### Scenario: Absolute-path protection is planned for the main checkout

- **GIVEN** a main checkout at `/work/repo`
- **WHEN** the allowlist item is planned for `claude`
- **THEN** the plan SHALL list `Edit(//work/repo/.git-paw/skills/**)` and `Edit(//work/repo/.git-paw/scripts/**)` under `permissions.deny`
- **AND** they SHALL be recorded in the setup record and removed by `--undo` like every other protection entry

Test: `cli_setup::plan::tests::absolute_protection_is_planned_for_the_main_checkout`

#### Scenario: An allowlist without the absolute-path protection is out of date

- **GIVEN** an applied allowlist whose deny rules lack `Edit(//<main-checkout>/.git-paw/skills/**)`, or name another checkout's path
- **WHEN** `git paw doctor` runs
- **THEN** it SHALL report the applied allowlist out of date
- **AND** it SHALL name `git paw setup-cli claude --allowlist --yes` as the fix

Test: `cli_setup::doctor::tests::an_allowlist_without_absolute_protection_is_out_of_date`
