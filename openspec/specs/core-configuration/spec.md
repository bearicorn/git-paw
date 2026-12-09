## Purpose

Parse TOML configuration from global (`~/.config/git-paw/config.toml`) and per-repo (`.git-paw/config.toml`) files. Supports custom CLI definitions, presets, and programmatic add/remove of custom CLIs with repo config overriding global config.

## Requirements

### Requirement: Parse TOML config with all fields

The system SHALL parse a TOML configuration file containing `default_cli`, `mouse`, `clis`, `presets`, and optional sections `[specs]`, `[logging]`, `[broker]`, and `[supervisor]`.

#### Scenario: Config with all fields populated
- **GIVEN** a TOML file with `default_cli`, `mouse`, custom CLIs, presets, `[broker]`, and `[supervisor]` sections
- **WHEN** the file is loaded
- **THEN** all fields SHALL be correctly parsed including supervisor fields

#### Scenario: All fields are optional
- **GIVEN** a TOML file with only `default_cli`
- **WHEN** the file is loaded
- **THEN** missing fields SHALL default to `None` or empty collections
- **AND** `supervisor` SHALL be `None`

### Requirement: Merge repo config over global config

The system SHALL merge per-repo configuration on top of global configuration, with repo values taking precedence for scalar fields and map entries.

#### Scenario: Repo overrides global scalar fields
- **GIVEN** global config has `default_cli = "claude"` and `mouse = true`, and repo has `default_cli = "gemini"`
- **WHEN** configs are merged
- **THEN** `default_cli` SHALL be `"gemini"` and `mouse` SHALL be `true` (preserved from global)

Test: `config::tests::repo_config_overrides_global_scalars`

#### Scenario: CLI maps are merged
- **GIVEN** global config has CLI `agent-a` and repo config has CLI `agent-b`
- **WHEN** configs are merged
- **THEN** both CLIs SHALL be present

Test: `config::tests::repo_config_merges_cli_maps`

#### Scenario: Repo CLI overrides global CLI with same name
- **GIVEN** both global and repo define a CLI named `my-agent`
- **WHEN** configs are merged
- **THEN** the repo definition SHALL win

Test: `config::tests::repo_cli_overrides_global_cli_with_same_name`

#### Scenario: Only global config exists
- **GIVEN** a global config file but no repo config
- **WHEN** `load_config()` is called
- **THEN** global values SHALL be used

Test: `config::tests::load_config_from_reads_global_file_when_no_repo`

#### Scenario: Only repo config exists
- **GIVEN** a repo config file but no global config
- **WHEN** `load_config()` is called
- **THEN** repo values SHALL be used

Test: `config::tests::load_config_from_reads_repo_file_when_no_global`

### Requirement: Preset lookup by name

The system SHALL provide access to named presets that define branches and a CLI.

#### Scenario: Preset accessible by name
- **GIVEN** a config with a preset named `"backend"`
- **WHEN** `get_preset("backend")` is called
- **THEN** it SHALL return the preset with its branches and CLI

Test: `config::tests::preset_accessible_by_name`

#### Scenario: Missing preset returns None
- **GIVEN** a config without the requested preset
- **WHEN** `get_preset("nonexistent")` is called
- **THEN** it SHALL return `None`

Test: `config::tests::preset_returns_none_when_not_in_config`

### Requirement: Add custom CLIs to global config

The system SHALL add custom CLI definitions to the global config, resolving non-absolute commands via PATH.

#### Scenario: Add CLI with absolute path
- **GIVEN** an absolute path to a CLI binary
- **WHEN** `add_custom_cli()` is called
- **THEN** the CLI SHALL be written to the config file

Test: `config::tests::add_cli_writes_to_config_file`

#### Scenario: Adding preserves existing entries
- **GIVEN** an existing CLI in the config
- **WHEN** a second CLI is added
- **THEN** both CLIs SHALL be present

Test: `config::tests::add_cli_preserves_existing_entries`

#### Scenario: Adding CLI with missing command fails
- **GIVEN** a command that does not exist on PATH
- **WHEN** `add_custom_cli()` is called
- **THEN** it SHALL return an error mentioning "not found on PATH"

Test: `config::tests::add_cli_errors_when_command_not_on_path`

### Requirement: Remove custom CLIs from global config

The system SHALL remove a custom CLI by name, returning an error if the CLI is not found.

#### Scenario: Remove existing CLI
- **GIVEN** a config with CLIs `keep-me` and `remove-me`
- **WHEN** `remove_custom_cli("remove-me")` is called
- **THEN** only `keep-me` SHALL remain

Test: `config::tests::remove_cli_deletes_entry_from_config_file`

#### Scenario: Remove nonexistent CLI returns error
- **GIVEN** a config without the named CLI
- **WHEN** `remove_custom_cli()` is called
- **THEN** it SHALL return `PawError::CliNotFound`

Test: `config::tests::remove_nonexistent_cli_returns_cli_not_found_error`

#### Scenario: Remove CLI from empty/missing config returns error
- **GIVEN** no config file exists
- **WHEN** `remove_custom_cli()` is called
- **THEN** it SHALL return `PawError::CliNotFound`

Test: `config::tests::remove_cli_from_empty_config_returns_error`

### Requirement: Config survives round-trip serialization

A `PawConfig` SHALL be identical after save and reload.

#### Scenario: Config round-trip
- **GIVEN** a fully populated config
- **WHEN** saved and loaded back
- **THEN** it SHALL be equal to the original

Test: `config::tests::config_survives_save_and_load`

### Requirement: Config loading SHALL work with real files

The system SHALL provide a `load_config(repo_root, user_config_path)` function that loads the merged `PawConfig` from the per-repo `.git-paw/config.toml` and a user-level (global) `config.toml`. The second parameter `user_config_path: Option<&Path>` SHALL control which file is read as the user-level config:

- When `user_config_path` is `None`, the loader SHALL resolve the user-level config path via the platform-default helper (`global_config_path()` → `crate::dirs::config_dir().join("git-paw/config.toml")`), preserving the v0.4 production behaviour.
- When `user_config_path` is `Some(p)`, the loader SHALL read `p` as the user-level config and SHALL NOT consult the platform-default helper. If `p` does not exist on disk, the user-level side of the merge SHALL be the default `PawConfig`, exactly as if no file existed at the platform-default path.

The merge semantics on top of the user-level config (per-repo config overrides user-level for scalar fields and map entries) are unchanged from prior requirements in this capability.

#### Scenario: Defaults when no files exist

- **GIVEN** a temp directory with no config files
- **AND** `load_config` is called with `user_config_path = None`
- **WHEN** `load_config()` is called
- **THEN** all fields SHALL be None/empty

Test: `config_integration::load_config_returns_defaults_when_no_files_exist`

#### Scenario: Reads repo .git-paw/config.toml

- **GIVEN** a `.git-paw/config.toml` with default_cli and mouse
- **AND** `load_config` is called with `user_config_path = Some(&unused_temp_path)`
- **WHEN** `load_config()` is called
- **THEN** the values SHALL be read correctly

Test: `config_integration::load_config_reads_repo_config`

#### Scenario: Repo config with custom CLIs

- **GIVEN** a `.git-paw/config.toml` with two custom CLIs
- **AND** `load_config` is called with `user_config_path = Some(&unused_temp_path)`
- **WHEN** `load_config()` is called
- **THEN** both CLIs SHALL be parsed with correct fields

Test: `config_integration::repo_config_with_custom_clis`

#### Scenario: Repo config with presets

- **GIVEN** a `.git-paw/config.toml` with two presets
- **AND** `load_config` is called with `user_config_path = Some(&unused_temp_path)`
- **WHEN** `load_config()` is called
- **THEN** presets SHALL be accessible with correct branches and CLI

Test: `config_integration::repo_config_with_presets`

#### Scenario: Default PawConfig has no presets

- **GIVEN** a default `PawConfig`
- **WHEN** `get_preset("nonexistent")` is called
- **THEN** it SHALL return `None`

Test: `config_integration::get_preset_returns_none_for_unknown`

#### Scenario: Repo config overrides default fields

- **GIVEN** a `.git-paw/config.toml` with specific values
- **AND** `load_config` is called with `user_config_path = Some(&unused_temp_path)`
- **WHEN** `load_config()` is called
- **THEN** the repo values SHALL take precedence

Test: `config_integration::repo_config_overrides_default_fields`

#### Scenario: Repo config path is correct

- **GIVEN** a temp directory
- **WHEN** `repo_config_path()` is called
- **THEN** it SHALL return `<dir>/.git-paw/config.toml`

Test: `config_integration::repo_config_path_is_in_repo_root`

#### Scenario: Malformed TOML returns error

- **GIVEN** a `.git-paw/config.toml` with invalid TOML
- **AND** `load_config` is called with `user_config_path = Some(&unused_temp_path)`
- **WHEN** `load_config()` is called
- **THEN** it SHALL return an error

Test: `config_integration::malformed_toml_returns_error`

#### Scenario: Empty config file is valid

- **GIVEN** an empty `.git-paw/config.toml`
- **AND** `load_config` is called with `user_config_path = Some(&unused_temp_path)`
- **WHEN** `load_config()` is called
- **THEN** it SHALL return a default config

Test: `config_integration::empty_config_file_is_valid`

#### Scenario: None preserves platform-default user-config resolution

- **GIVEN** a repo `TempDir` with no `.git-paw/config.toml`
- **AND** the platform-default user config path (`crate::dirs::config_dir().join("git-paw/config.toml")`) is a readable file containing a custom CLI named `globally-registered`
- **WHEN** `load_config(&repo, None)` is called
- **THEN** the returned `PawConfig.clis` SHALL contain `globally-registered`
- **AND** the loader SHALL have resolved the user-level path via `global_config_path()`, exactly matching v0.4 behaviour

Test: `config::tests::load_config_with_none_reads_platform_default_global`

#### Scenario: Some(path) pins the user-level read to that path

- **GIVEN** a `TempDir` containing two distinct files:
  - `tmp/global-A.toml` defining custom CLI `cli-A`
  - `tmp/global-B.toml` defining custom CLI `cli-B`
- **AND** an unrelated CLI `cli-C` is registered at the platform-default user-config path
- **WHEN** `load_config(&repo, Some(&tmp.join("global-A.toml")))` is called
- **THEN** the returned `PawConfig.clis` SHALL contain `cli-A`
- **AND** it SHALL NOT contain `cli-B` or `cli-C`

Test: `config::tests::load_config_with_some_pins_global_to_override_path`

#### Scenario: Some(nonexistent path) returns defaults for the user-level side

- **GIVEN** a `TempDir` and a path `tmp/does-not-exist.toml` that has never been written
- **AND** an unrelated CLI `cli-leak` is registered at the platform-default user-config path
- **WHEN** `load_config(&repo, Some(&tmp.join("does-not-exist.toml")))` is called
- **THEN** the user-level side of the merge SHALL be the default `PawConfig`
- **AND** the returned `PawConfig.clis` SHALL NOT contain `cli-leak`
- **AND** no error SHALL be returned (a missing user-config file is not an error)

Test: `config::tests::load_config_with_some_nonexistent_returns_defaults`

#### Scenario: Override path does not affect repo-config resolution

- **GIVEN** a `TempDir` with `.git-paw/config.toml` defining `default_cli = "claude"`
- **AND** a separate path `tmp/global.toml` defining `default_cli = "gemini"`
- **WHEN** `load_config(&tmp, Some(&tmp.join("global.toml")))` is called
- **THEN** the repo-level `default_cli = "claude"` SHALL override the user-level `default_cli = "gemini"` per the existing repo-overrides-user merge semantics
- **AND** the override parameter SHALL only control which user-level file is read, never the repo-level resolution

Test: `config::tests::load_config_override_does_not_affect_repo_resolution`

### Requirement: Custom CLI management SHALL persist through file I/O

Custom CLI management SHALL persist through file I/O.

#### Scenario: Add CLI with absolute path
- **GIVEN** no config file
- **WHEN** `add_custom_cli_to()` is called with an absolute path
- **THEN** the CLI SHALL be persisted and reloadable

Test: `config_integration::add_custom_cli_with_absolute_path`

#### Scenario: Add CLI with display name
- **GIVEN** no config file
- **WHEN** `add_custom_cli_to()` is called with a display name
- **THEN** the display name SHALL be persisted

Test: `config_integration::add_custom_cli_with_display_name`

#### Scenario: Multiple CLIs preserved across adds
- **GIVEN** 4 CLIs added sequentially
- **WHEN** the config is loaded
- **THEN** all 4 SHALL be present with correct fields

Test: `config_integration::add_multiple_custom_clis_preserves_all`

#### Scenario: Adding overwrites existing entry
- **GIVEN** a CLI with name `my-agent` already exists
- **WHEN** `add_custom_cli_to()` is called with the same name but different values
- **THEN** the new values SHALL replace the old

Test: `config_integration::add_cli_overwrites_existing_entry`

#### Scenario: Add CLI with nonexistent command fails
- **GIVEN** a non-absolute command that is not on PATH
- **WHEN** `add_custom_cli_to()` is called
- **THEN** it SHALL return an error

Test: `config_integration::add_cli_with_nonexistent_path_command_fails`

#### Scenario: Remove custom CLI
- **GIVEN** two CLIs in the config
- **WHEN** one is removed
- **THEN** only the other SHALL remain

Test: `config_integration::remove_custom_cli`

#### Scenario: Remove nonexistent CLI returns error
- **GIVEN** no CLIs in the config
- **WHEN** `remove_custom_cli_from()` is called
- **THEN** it SHALL return an error

Test: `config_integration::remove_nonexistent_cli_returns_error`

#### Scenario: Remove all CLIs leaves empty config
- **GIVEN** one CLI in the config
- **WHEN** it is removed
- **THEN** the CLI map SHALL be empty

Test: `config_integration::remove_all_custom_clis_leaves_empty_config`

### Requirement: Global and repo config SHALL merge custom CLIs correctly

Global and repo config SHALL merge custom CLIs correctly.

#### Scenario: Repo custom CLIs merge with global
- **GIVEN** global config with 2 CLIs and repo config with 2 CLIs (one overlapping)
- **WHEN** `load_config_from()` is called
- **THEN** the result SHALL have 3 CLIs, with repo winning on collision

Test: `config_integration::repo_custom_clis_merge_with_global_custom_clis`

### Requirement: Config SHALL handle many custom CLIs

Config SHALL handle many custom CLIs.

#### Scenario: Config with 10 custom CLIs
- **GIVEN** a config file with 10 custom CLI definitions
- **WHEN** `load_config()` is called
- **THEN** all 10 SHALL be parsed correctly

Test: `config_integration::config_with_many_custom_clis`

### Requirement: The system SHALL support a default_spec_cli config field

The system SHALL support a `default_spec_cli` field in `PawConfig` that specifies the CLI to use for `--from-specs` branches that don't have a `paw_cli` override, bypassing the interactive picker.

#### Scenario: default_spec_cli set
- **WHEN** a config has `default_spec_cli = "claude"`
- **THEN** `PawConfig.default_spec_cli` SHALL be `Some("claude")`

#### Scenario: default_spec_cli absent
- **WHEN** a config has no `default_spec_cli` field
- **THEN** `PawConfig.default_spec_cli` SHALL be `None`

#### Scenario: Merge preserves repo override
- **WHEN** global config has `default_spec_cli = "claude"` and repo config has `default_spec_cli = "gemini"`
- **THEN** the merged config SHALL have `default_spec_cli = Some("gemini")`

### Requirement: Repo SHALL override new v0.2.0 scalar fields

Repo SHALL override new v0.2.0 scalar fields.

#### Scenario: Repo overrides new v0.2.0 scalar fields
- **GIVEN** global config has `default_spec_cli = "claude"` and repo has `default_spec_cli = "gemini"`
- **WHEN** configs are merged
- **THEN** `default_spec_cli` SHALL be `"gemini"`

### Requirement: Specs configuration section

The system SHALL support an optional `[specs]` section with a `dir` field and a `type` field. Field names SHALL match the `spec-scanning` capability and the implementation in `src/config.rs::SpecsConfig`.

- `dir: String` — path (relative to the repo root) to the directory containing spec files
- `type: String` — backend identifier (e.g. `"openspec"`, `"markdown"`); the field is exposed as `spec_type` in Rust to avoid clashing with the `type` keyword and is serialised as `type` in TOML/JSON via `#[serde(rename = "type")]`

When the `[specs]` section is absent, the optional `specs` field on `PawConfig` SHALL be `None`.

#### Scenario: Specs section with all fields

- **GIVEN** a TOML file with `[specs]` containing `dir = "openspec/specs"` and `type = "openspec"`
- **WHEN** the file is loaded
- **THEN** `specs.dir` SHALL be `"openspec/specs"`
- **AND** `specs.spec_type` SHALL be `"openspec"`

#### Scenario: Specs section defaults

- **GIVEN** a TOML file without a `[specs]` section
- **WHEN** the file is loaded
- **THEN** `specs` SHALL be `None`

#### Scenario: Round-trip preserves rename

- **GIVEN** a `SpecsConfig { dir: "openspec/specs".into(), spec_type: "openspec".into() }`
- **WHEN** the value is serialised to TOML and parsed back
- **THEN** the resulting TOML SHALL contain `type = "openspec"` (not `spec_type`)
- **AND** parsing SHALL succeed and reproduce the original struct

### Requirement: Logging configuration section

The system SHALL support an optional `[logging]` section with the fields `enabled` (bool, default
`false`), `capture_terminal` (bool, default `true`) and `retain_sessions` (positive integer,
optional). `capture_terminal` and `retain_sessions` take effect only when `enabled` is `true`. A
`retain_sessions` value of `0` SHALL be rejected with a configuration error naming the field. An
unrecognized key in the section (including the `log_dir` key documented by earlier releases but
never implemented) SHALL be ignored so existing configs keep loading.

#### Scenario: Logging section with all fields
- **GIVEN** a TOML file with `[logging]` containing `enabled = true`, `capture_terminal = false` and `retain_sessions = 5`
- **WHEN** the file is loaded
- **THEN** `logging.enabled` SHALL be `true`, `logging.capture_terminal` SHALL be `false` and `logging.retain_sessions` SHALL be `5`

Test: `config::tests::logging_section_resolves_each_field`

#### Scenario: Logging section with only enabled
- **GIVEN** a TOML file with `[logging]` containing only `enabled = true`
- **WHEN** the file is loaded
- **THEN** terminal capture SHALL resolve to on and retention SHALL resolve to unset

Test: `config::tests::logging_section_resolves_each_field`

#### Scenario: Logging section defaults
- **GIVEN** a TOML file without a `[logging]` section
- **WHEN** the file is loaded
- **THEN** `logging` SHALL be `None`

Test: `config::tests::logging_section_resolves_each_field`

#### Scenario: Zero retention rejected
- **GIVEN** a TOML file with `[logging]` containing `enabled = true` and `retain_sessions = 0`
- **WHEN** the file is loaded
- **THEN** loading SHALL fail with a configuration error that names `retain_sessions`

Test: `config::tests::zero_retention_is_rejected_naming_the_field`

#### Scenario: Legacy log_dir key is ignored
- **GIVEN** a TOML file with `[logging]` containing `enabled = true` and `log_dir = ".git-paw/logs"`
- **WHEN** the file is loaded
- **THEN** loading SHALL succeed with `logging.enabled` `true`

Test: `config::tests::logging_section_resolves_each_field`

### Requirement: Default config generation

The system SHALL provide a function to generate a default `config.toml` string with active defaults and commented-out fields including the `[supervisor]` section.

#### Scenario: Generated config contains commented supervisor examples
- **WHEN** the default config string is generated
- **THEN** it SHALL contain commented-out examples for `[supervisor]` with `enabled`, `cli`, `test_command`, and `agent_approval` fields

#### Scenario: Generated config contains commented examples
- **WHEN** the default config string is generated
- **THEN** it SHALL contain commented-out examples for `default_spec_cli`, `branch_prefix`, `[specs]`, `[logging]`, `[broker]`, and `[supervisor]`

### Requirement: Config round-trip with new fields

A `PawConfig` with v0.2.0 fields populated SHALL be identical after save and reload.

#### Scenario: Config with specs and logging round-trips
- **GIVEN** a config with `default_spec_cli`, `branch_prefix`, `specs`, and `logging` populated
- **WHEN** saved and loaded back
- **THEN** it SHALL be equal to the original

### Requirement: Broker configuration section

The system SHALL support an optional `[broker]` section with the following fields:

- `enabled: bool` — defaults to `false` when the field or section is absent
- `port: u16` — when absent, the per-repository default port applies (see `broker-runtime` *Per-repository default broker port*); a set value is used verbatim. When the repo file's `[broker]` section does not set `port`, a `port` set in the global file is kept
- `bind: String` — defaults to `"127.0.0.1"` when absent

The `BrokerConfig` struct SHALL provide a `url(&self) -> String` method returning the URL a client uses, `http://<host>:<port>`, where `<host>` is `bind` with an unspecified address mapped to loopback (`0.0.0.0` → `127.0.0.1`, `::` → `[::1]`).

#### Scenario: Broker section with all fields
- **GIVEN** a TOML file with `[broker]` containing `enabled = true`, `port = 9200`, `bind = "127.0.0.1"`
- **WHEN** the file is loaded
- **THEN** `broker.enabled` SHALL be `true`, `broker.port` SHALL be `9200`, `broker.bind` SHALL be `"127.0.0.1"`

#### Scenario: Broker section defaults
- **GIVEN** a TOML file without a `[broker]` section
- **WHEN** the file is loaded
- **THEN** `broker` SHALL have `enabled = false`, no pinned port, `bind = "127.0.0.1"`

#### Scenario: Partial broker section
- **GIVEN** a TOML file with `[broker]` containing only `enabled = true`
- **WHEN** the file is loaded
- **THEN** `broker.enabled` SHALL be `true`, `broker.port` SHALL be unpinned, `broker.bind` SHALL be `"127.0.0.1"`

#### Scenario: BrokerConfig url method
- **GIVEN** `BrokerConfig { enabled: true, port: 9200, bind: "127.0.0.1" }`
- **WHEN** `url()` is called
- **THEN** the result SHALL be `"http://127.0.0.1:9200"`

#### Scenario: An unspecified bind is addressed on loopback
- **GIVEN** `BrokerConfig { enabled: true, port: 9200, bind: "0.0.0.0" }`
- **WHEN** `url()` is called
- **THEN** the result SHALL be `"http://127.0.0.1:9200"`

#### Scenario: A repo broker section keeps the global pinned port
- **GIVEN** a global config with `[broker] port = 9300` and a repo config with `[broker] enabled = true` and no `port`
- **WHEN** the configs are merged
- **THEN** `broker.enabled` SHALL be `true` and `broker.port` SHALL be `9300`

#### Scenario: Broker config round-trips through save and load
- **GIVEN** a config with `[broker]` fully populated
- **WHEN** saved and loaded back
- **THEN** all broker fields SHALL match the original

### Requirement: Internal callers SHALL preserve v0.4 behaviour by passing None

All production call sites of `load_config` inside the git-paw binary SHALL pass `None` as the `user_config_path` argument, so production behaviour is byte-identical to the v0.4 single-argument `load_config(repo_root)` API.

The `Option<&Path>` argument SHALL exist only to give test code a discoverable way to isolate the user-level config read from whatever exists at the dev machine's platform-default path. No production code path SHALL pass `Some(_)`.

#### Scenario: All production call sites pass None

- **GIVEN** the source tree
- **WHEN** every call site of `config::load_config` inside `src/` is inspected
- **THEN** every call SHALL be of the form `config::load_config(&repo_root, None)` (modulo whitespace and the exact name of the `repo_root` binding)
- **AND** no production call site SHALL pass `Some(_)`

Test: covered by `cargo build` (compile-time) plus a focused grep-style assertion in `src/main.rs::tests` or equivalent — see tasks.md task 2.

#### Scenario: Production behaviour is byte-identical to v0.4

- **GIVEN** a binary built from this change
- **AND** the same `.git-paw/config.toml` and platform-default user config that a v0.4 binary would read
- **WHEN** any production command that calls `load_config` runs (e.g. `git paw start`, `git paw add-cli`, `git paw dashboard`)
- **THEN** the merged `PawConfig` the command operates on SHALL be equal to the merged `PawConfig` v0.4 would have produced

Test: behaviour preserved by construction (every production call passes `None`); verified by the v0.4 test suite continuing to pass unchanged plus the new `load_config_with_none_reads_platform_default_global` unit test.

### Requirement: MCP configuration section

The system SHALL parse an optional `[mcp]` section in `.git-paw/config.toml` into an `McpConfig` exposed as `PawConfig.mcp`. The struct SHALL contain an optional `name: Option<String>` field defaulting to `None` when absent, and an `allow_repo_writes: bool` field defaulting to `false` when absent and omitted from serialized output when `false`. A config file with no `[mcp]` section SHALL load with `McpConfig::default()` (`name: None`, `allow_repo_writes: false`), so pre-existing configs load unchanged. When the user-level and repository configs are merged, `allow_repo_writes` SHALL take the repository config's value only; a value set in the user-level config SHALL have no effect.

#### Scenario: Config with [mcp] name parses the field

- **GIVEN** a config file with `[mcp]` setting `name = "my-project"`
- **WHEN** the config is loaded
- **THEN** `PawConfig.mcp.name` SHALL be `Some("my-project")`

#### Scenario: Config with [mcp] allow_repo_writes parses the field

- **GIVEN** a repository config file with `[mcp]` setting `allow_repo_writes = true`
- **WHEN** the config is loaded
- **THEN** `PawConfig.mcp.allow_repo_writes` SHALL be `true`

#### Scenario: Config without [mcp] section loads with defaults

- **GIVEN** a config file with no `[mcp]` section
- **WHEN** the config is loaded
- **THEN** `PawConfig.mcp` SHALL equal `McpConfig::default()` with `name` set to `None` and `allow_repo_writes` set to `false`
- **AND** loading SHALL NOT error

#### Scenario: The user-level config cannot enable repository writes

- **GIVEN** a user-level config setting `[mcp] allow_repo_writes = true`
- **AND** a repository config that does not set it
- **WHEN** the merged config is loaded
- **THEN** `PawConfig.mcp.allow_repo_writes` SHALL be `false`

#### Scenario: MCP config survives round-trip serialization

- **GIVEN** a `PawConfig` whose `mcp.name` is set and whose `mcp.allow_repo_writes` is `true`
- **WHEN** it is serialized to TOML and re-parsed
- **THEN** the re-parsed `mcp` field SHALL equal the original

#### Scenario: A false switch is not serialized

- **GIVEN** a `PawConfig` whose `mcp.allow_repo_writes` is `false`
- **WHEN** it is serialized to TOML
- **THEN** the output SHALL NOT contain `allow_repo_writes`

### Requirement: Worktree placement configuration field

The system SHALL support an optional `worktree_placement` field on
`PawConfig` accepting the string values `"child"` or `"sibling"`. When the
field is absent, the effective placement SHALL be `sibling`, preserving
v0.7.0 behaviour. The field SHALL participate in the repo-overrides-global
merge as a scalar (repo value wins). A default-valued field SHALL be
skipped on serialization so that a config without an explicit
`worktree_placement` round-trips without the field appearing.

#### Scenario: worktree_placement set to child

- **GIVEN** a TOML file with `worktree_placement = "child"`
- **WHEN** the config is loaded
- **THEN** the effective placement SHALL be `child`

#### Scenario: worktree_placement set to sibling

- **GIVEN** a TOML file with `worktree_placement = "sibling"`
- **WHEN** the config is loaded
- **THEN** the effective placement SHALL be `sibling`

#### Scenario: worktree_placement absent defaults to sibling

- **GIVEN** a TOML file with no `worktree_placement` field
- **WHEN** the config is loaded
- **THEN** the effective placement SHALL be `sibling`

#### Scenario: Repo placement overrides global

- **GIVEN** global config has `worktree_placement = "sibling"` and repo config has `worktree_placement = "child"`
- **WHEN** configs are merged
- **THEN** the merged placement SHALL be `child`

#### Scenario: Placement config survives round-trip

- **GIVEN** a `PawConfig` with `worktree_placement = "child"`
- **WHEN** it is serialized to TOML and re-parsed
- **THEN** the re-parsed placement SHALL be `child`

#### Scenario: Pre-existing config without the field loads unchanged

- **GIVEN** a `.git-paw/config.toml` written before this field exists
- **WHEN** the config is loaded
- **THEN** loading SHALL NOT error
- **AND** the effective placement SHALL be `sibling`

### Requirement: Broker log panel height configuration

The system SHALL support an optional `height_lines` field on the
`[dashboard.broker_log]` table, a positive integer giving the number of
terminal rows the Broker log panel occupies when visible. When the field
or the `[dashboard.broker_log]` table is absent, the effective height
SHALL default to a value strictly greater than the v0.6.0 fixed `12`
(the documented default), so configs written before this field exists —
including existing configs — load unchanged. The field SHALL
participate in the repo-overrides-global merge as a scalar (repo value
wins) and SHALL survive round-trip serialization.

#### Scenario: height_lines explicitly configured

- **GIVEN** a TOML file with `[dashboard.broker_log] height_lines = 24`
- **WHEN** the config is loaded
- **THEN** `dashboard.broker_log.height_lines` SHALL be `24`

#### Scenario: height_lines absent uses the default

- **GIVEN** a TOML file with a `[dashboard.broker_log]` table that omits
  `height_lines`
- **WHEN** the config is loaded
- **THEN** `dashboard.broker_log.height_lines` SHALL equal the documented
  default, which SHALL be strictly greater than `12`

#### Scenario: Pre-existing config without the field loads unchanged

- **GIVEN** a `.git-paw/config.toml` written before this field exists
  (e.g. a `[dashboard]` section with no `broker_log` table)
- **WHEN** the config is loaded
- **THEN** loading SHALL NOT error
- **AND** `dashboard.broker_log.height_lines` SHALL equal the documented
  default

#### Scenario: height_lines round-trips through save and load

- **GIVEN** a config with `[dashboard.broker_log] height_lines = 30`
- **WHEN** the config is serialized to TOML and re-parsed
- **THEN** the re-parsed `dashboard.broker_log.height_lines` SHALL be `30`

### Requirement: Configuration reference has no dangling internal links

`docs/src/configuration/README.md` SHALL NOT contain Markdown
links pointing at anchors that do not exist in their target
files. Specifically the link previously pointing at
`coordination.md#automatic-conflict-detection-v050` SHALL either
target a real anchor that exists in `coordination.md` post-refresh
or be removed.

#### Scenario: Configuration reference has no broken conflict-detection anchor

- **WHEN** `docs/src/configuration/README.md` is inspected
- **THEN** any `[...]( ... )` link targeting `coordination.md`
  points at an anchor that exists in `coordination.md` (verified
  by the anchor heading being present in the target file's
  rendered TOC)

### Requirement: Configuration reference documents the configuration tables

`docs/src/configuration/README.md` SHALL include subsections
documenting `[supervisor.conflict]`, `[supervisor.learnings_config]`,
and `[governance]`. Each subsection SHALL list every field, its type,
its default value (where applicable), and a one-line description.
It SHALL also document `[supervisor.auto_approve]` and
`[supervisor.common_dev_allowlist]` as deprecated: both are still
accepted, have no effect, print a deprecation warning when present,
and can be removed.

#### Scenario: Configuration reference documents supervisor.conflict

- **WHEN** `docs/src/configuration/README.md` is inspected
- **THEN** it contains a subsection or table for `[supervisor.conflict]`
- **AND** the subsection mentions `window_seconds`, `warn_on_intent_overlap`, and `escalate_on_violation`

#### Scenario: Configuration reference marks the auto-approval tables deprecated

- **WHEN** `docs/src/configuration/README.md` is inspected
- **THEN** it names `[supervisor.auto_approve]` and `[supervisor.common_dev_allowlist]`
- **AND** states that both are deprecated and have no effect
- **AND** points to the agent CLI's own permission rules, or the `full-auto` approval level inside a sandbox, as the replacement

#### Scenario: Configuration reference documents supervisor.learnings_config

- **WHEN** `docs/src/configuration/README.md` is inspected
- **THEN** it contains a subsection or table for `[supervisor.learnings_config]`
- **AND** the subsection mentions `flush_interval_seconds`

#### Scenario: Configuration reference documents governance

- **WHEN** `docs/src/configuration/README.md` is inspected
- **THEN** it contains a subsection or table for `[governance]`
- **AND** the subsection lists all five fields: `adr`, `test_strategy`, `security`, `dod`, `constitution`

### Requirement: Config files declare a schema version

Every `config.toml` git-paw reads (the global `config.toml` and the repo `.git-paw/config.toml`) SHALL accept an optional top-level integer key `version` naming the schema version of the file's layout. A file without `version` SHALL be treated as version 1, and version 1 SHALL be exactly the layout git-paw accepted before this key existed. The binary SHALL define one current schema version (`CURRENT_CONFIG_VERSION`, 1 at introduction), and that value SHALL change only for an incompatible layout change — a renamed, moved, or re-interpreted key. Adding an optional key with a default SHALL NOT change the version.

#### Scenario: An unversioned config loads exactly as before

- **GIVEN** a `.git-paw/config.toml` written for any release from v0.2.0 onward, with no `version` key
- **WHEN** the config is loaded
- **THEN** loading SHALL succeed
- **AND** the resulting configuration SHALL equal the configuration the same file produced before this change

#### Scenario: An explicit version 1 is equivalent to no version

- **GIVEN** two config files identical except that one declares `version = 1`
- **WHEN** both are loaded
- **THEN** they SHALL produce equal configurations

#### Scenario: The version applies to the global config too

- **GIVEN** a global `config.toml` that declares `version = 1` and a repo config that declares none
- **WHEN** the merged configuration is loaded
- **THEN** loading SHALL succeed and the merge result SHALL be unchanged from before this change

### Requirement: Older config versions migrate in memory on load

The system SHALL load a config file by parsing it into a generic TOML document, reading its declared version, applying each registered migration step from that version up to `CURRENT_CONFIG_VERSION` in order, and only then deserializing the result into the configuration types. Each migration step SHALL be a pure function from a document to a document plus human-readable notes, with no I/O. Migration SHALL happen in memory only: loading a config SHALL NOT write, rename, or touch the file on disk. Any notes a migration produces SHALL be printed to stderr prefixed with the file path. At version 1 the migration chain SHALL be empty.

#### Scenario: Loading never rewrites the file

- **GIVEN** an unversioned `.git-paw/config.toml`
- **WHEN** the config is loaded
- **THEN** the file's bytes and modification time SHALL be unchanged

#### Scenario: A registered step runs for an older document

- **GIVEN** a migration chain containing a step from version 1 to version 2 that renames a key
- **WHEN** a version-1 document is migrated to version 2
- **THEN** the step SHALL run exactly once
- **AND** the migrated document SHALL carry the renamed key and declare version 2
- **AND** the step's notes SHALL be returned for printing

#### Scenario: A current-version document passes through unchanged

- **WHEN** a document that already declares `CURRENT_CONFIG_VERSION` is migrated
- **THEN** no step SHALL run and the document SHALL be returned unchanged with no notes

### Requirement: A config declaring an unsupported schema version is refused

When a config file declares a `version` greater than `CURRENT_CONFIG_VERSION`, loading SHALL fail with a configuration error that names the file, the declared version, and the highest supported version, and tells the user to upgrade git-paw. A `version` that is zero, negative, or not an integer SHALL fail loading with a configuration error naming the file and the invalid value. For a supported version, unknown keys SHALL continue to be ignored by loading.

#### Scenario: A newer config is refused with an upgrade hint

- **GIVEN** a `.git-paw/config.toml` declaring `version = 2` and a binary whose current version is 1
- **WHEN** any command loads the config
- **THEN** the command SHALL fail with a configuration error
- **AND** the message SHALL name the file, version 2, supported version 1, and say to upgrade git-paw

#### Scenario: An invalid version value is refused

- **GIVEN** a config file declaring `version = "one"` or `version = 0`
- **WHEN** the config is loaded
- **THEN** loading SHALL fail with a configuration error naming the file and the invalid value

#### Scenario: Unknown keys in a supported version are still tolerated

- **GIVEN** a `version = 1` config that also contains a key git-paw does not recognise
- **WHEN** the config is loaded
- **THEN** loading SHALL succeed and the unknown key SHALL be ignored

### Requirement: The config file format is a wire type separate from the internal model

The serialized form of `config.toml` SHALL be defined by dedicated wire types, separate from the in-memory configuration model (`PawConfig` and its section types). The system SHALL map a wire value to the model after migration, and the model back to a wire value when writing. The in-memory model SHALL NOT derive `Serialize` or `Deserialize`. The wire types SHALL reproduce the existing TOML layout byte for byte, including every key name, every default and omission rule, the `[specs]` `type` key, and the global-over-repo merge semantics in which an absent section or field means "unset". Merging SHALL operate on the mapped model after each file has been migrated on its own.

#### Scenario: Wire and model round-trip

- **GIVEN** a fully populated configuration model
- **WHEN** it is mapped to the wire type, serialized, parsed, and mapped back
- **THEN** the result SHALL equal the original model

#### Scenario: The specs type key keeps its spelling

- **GIVEN** a config containing `[specs]` with `type = "openspec"`
- **WHEN** it is loaded and written back by git-paw
- **THEN** the written file SHALL still spell the key `type`

#### Scenario: Merge semantics are unchanged

- **GIVEN** a global config and a repo config that both set overlapping scalars, sections, and `[clis.*]` entries
- **WHEN** the merged configuration is loaded
- **THEN** the result SHALL equal the result of the pre-change merge for the same two files

### Requirement: Configs written by git-paw declare the current schema version

Whenever git-paw serializes a configuration to disk (for example `git paw add-cli` and `git paw remove-cli` rewriting the global config), the written file SHALL declare `version` equal to `CURRENT_CONFIG_VERSION` as its first top-level key. All other content SHALL be the same as the pre-change serialization of the same configuration.

#### Scenario: add-cli stamps an unversioned global config

- **GIVEN** a global `config.toml` with one custom CLI and no `version` key
- **WHEN** `git paw add-cli my-agent /usr/local/bin/my-agent` is run
- **THEN** the rewritten file SHALL declare `version = 1`
- **AND** both the existing CLI and `my-agent` SHALL be present

#### Scenario: Serialized output differs only by the version line

- **GIVEN** a configuration that serialized to a known TOML document before this change
- **WHEN** it is serialized after this change
- **THEN** the output SHALL equal the previous document with a leading `version = 1` line added

### Requirement: The default config template declares the current schema version

The default config produced by `generate_default_config()` (used by `git paw init`) SHALL contain an active, uncommented top-level `version` line equal to `CURRENT_CONFIG_VERSION`, placed before the first section header. Through `init`'s additive top-level-key backfill, running `git paw init` on an existing config without `version` SHALL add the line and SHALL leave every other key and section unchanged. A config that already declares `version` SHALL NOT have it modified by `init`.

#### Scenario: The template declares the version

- **WHEN** the default config string is generated
- **THEN** it SHALL contain the active line `version = 1` before the first `[section]` header

#### Scenario: init backfills the version into an existing config

- **GIVEN** an existing `.git-paw/config.toml` with customized sections and no `version` key
- **WHEN** `git paw init` is run
- **THEN** the file SHALL gain a top-level `version = 1`
- **AND** every pre-existing section and key SHALL be unchanged

#### Scenario: init leaves a declared version alone

- **GIVEN** an existing config that already declares `version = 1`
- **WHEN** `git paw init` is run
- **THEN** the `version` line SHALL be unchanged

### Requirement: Script-read configuration keys are a documented contract

The configuration reference SHALL list every config key that the bundled helper scripts read directly from `config.toml` — at introduction `[broker] port`, `[broker] bind`, top-level `docs_base_url`, `[supervisor] test_command`, `no_progress_window_seconds`, `context_bloat_threshold_k`, and `blocked_on_supervisor_window_seconds` — and SHALL state that renaming or moving any of them requires a schema version bump and an updated script in the same release. A standing test SHALL fail when a bundled script reads a config key that the reference does not list.

#### Scenario: The reference lists the keys read at introduction

- **WHEN** the configuration reference's script-read key list is read
- **THEN** it SHALL list `[broker] port`, `[broker] bind`, top-level `docs_base_url`, `[supervisor] test_command`, `no_progress_window_seconds`, `context_bloat_threshold_k`, and `blocked_on_supervisor_window_seconds`

#### Scenario: Every script-read key is documented

- **GIVEN** the bundled scripts under `assets/agent-skills/*/scripts/`
- **WHEN** the config keys they read are collected
- **THEN** each key SHALL appear in the configuration reference's script-read key list

#### Scenario: Scripts keep resolving their keys from a versioned config

- **GIVEN** a `.git-paw/config.toml` declaring `version = 1` and `[broker] port = 9200`
- **WHEN** the bundled broker-URL discovery runs, both with a TOML parser available and through its regex fallback
- **THEN** it SHALL resolve port 9200

### Requirement: Configuration schema version 2 relocates the supervisor table

The current configuration schema version SHALL be 2. Version 2 SHALL NOT have a `[supervisor]` table; its keys SHALL live at the version-2 paths below, and the version-1 to version-2 migration step SHALL move every version-1 path to its version-2 path, and SHALL drop every path the table marks dropped, in memory, for any document that declares `version = 1` or no version. A dropped path SHALL NOT be moved to any version-2 table. The step SHALL be one entry of the configuration migration chain, SHALL be a pure function of the document, and SHALL NOT write, rename or touch the file. Only `git paw config migrate` SHALL write the version-2 layout into a version-1 file on request; loading a config SHALL never do so. Every requirement in any capability that names a version-1 path with a version-2 path SHALL be read as naming its version-2 path, with unchanged meaning, type and default.

| Version-1 path | Version-2 path |
|---|---|
| `[supervisor] enabled = true` / `false` | top-level `default_mode = "coordinated"` / `"bare"` |
| a `[supervisor]` table without `enabled` | top-level `default_mode = "bare"` |
| `[supervisor] cli`, `approval`, `verify_on_commit_nudge`, `auto_revert` | `[orchestrator]` same key |
| `[supervisor.escalation]` | `[orchestrator.escalation]` |
| `[supervisor] test_command`, `lint_command`, `build_command`, `doc_build_command`, `doc_tool_command`, `spec_validate_command`, `fmt_check_command`, `security_audit_command` | `[orchestrator.gates]` same key |
| `[supervisor] agent_approval` | `[workers] approval` |
| `[supervisor] strict_branch_guard` | `[workers] strict_branch_guard` |
| `[supervisor.tell]` | `[workers.tell]` |
| `[supervisor.auto_approve]` (every key) | dropped — deprecated 0.17.0, no effect |
| `[supervisor.common_dev_allowlist]` (every key) | dropped — deprecated 0.17.0, no effect |
| `[supervisor.correction]`, `[supervisor.conflict]` | `[drive.correction]`, `[drive.conflict]` |
| `[supervisor] learnings` | `[drive.learnings] enabled` |
| `[supervisor.learnings_config]` `flush_interval_seconds`, `broker_publish` | `[drive.learnings]` same keys |
| `[supervisor] manual_approvals_log`, `branch_refresh`, `no_progress_window_seconds`, `context_bloat_threshold_k`, `budget_max_tokens`, `budget_max_cost`, `budget_on_exhausted` | `[drive]` same key |
| `[supervisor] blocked_on_supervisor_window_seconds` | `[drive] blocked_on_orchestrator_window_seconds` |

`default_mode` SHALL accept exactly `"coordinated"` and `"bare"`; any other value SHALL fail loading with a configuration error naming the key and both accepted values.

#### Scenario: Every version-1 path loads as its version-2 path

- **GIVEN** for each row of the table that has a version-2 path, one config written with the version-1 path and one with the version-2 path and the same value
- **WHEN** both are loaded
- **THEN** they SHALL produce equal configurations

#### Scenario: The deprecated auto-approval tables are dropped, not moved

- **GIVEN** a version-1 config with `[supervisor] test_command = "just check"`, `[supervisor.auto_approve] safe_commands = ["ls"]` and `[supervisor.common_dev_allowlist] stacks = ["rust"]`
- **WHEN** it is loaded
- **THEN** the configuration SHALL equal the one loaded from the same file without the two auto-approval tables
- **AND** it SHALL carry no `[workers.auto_approve]` or `[workers.common_dev_allowlist]` table

#### Scenario: A version-1 file is never rewritten

- **GIVEN** a `.git-paw/config.toml` containing `[supervisor] enabled = true` and `test_command = "just check"`
- **WHEN** any command other than `git paw config migrate` loads the config
- **THEN** the file's bytes and modification time SHALL be unchanged
- **AND** the loaded configuration SHALL resolve coordinated mode by default and the test command `just check`

#### Scenario: A section without enabled means bare

- **GIVEN** a version-1 config whose `[supervisor]` table sets only `cli = "claude"`
- **WHEN** it is loaded
- **THEN** `default_mode` SHALL resolve to `"bare"`

#### Scenario: An invalid default_mode is refused

- **GIVEN** a config with `default_mode = "supervised"`
- **WHEN** it is loaded
- **THEN** loading SHALL fail with an error naming `default_mode`, `coordinated` and `bare`

### Requirement: Version-1 coordination keys warn once per key family

When a loaded file contains version-1 paths, git-paw SHALL print, through the shared deprecation helper, one warning per key family and file per process — the families being `default_mode`, `[orchestrator]`, `[orchestrator.gates]`, `[workers]` and `[drive]` — naming the file, each version-1 path found in that family, its version-2 path, and the deprecating release. The warnings SHALL go to stderr only and SHALL NOT change the exit code. The dropped `[supervisor.auto_approve]` and `[supervisor.common_dev_allowlist]` tables belong to no family: they warn once per file through the same helper as *Deprecated auto-approval tables are parsed, have no effect and are not saved* (`supervisor-config`) states, and SHALL NOT also produce a family warning.

#### Scenario: Two families, two warnings

- **GIVEN** a config with `[supervisor] cli = "claude"`, `approval = "auto"` and `test_command = "just check"`
- **WHEN** `git paw status` runs
- **THEN** stderr SHALL carry exactly one warning naming `[supervisor] cli` and `[supervisor] approval` with `[orchestrator]`
- **AND** exactly one warning naming `[supervisor] test_command` with `[orchestrator.gates]`

#### Scenario: Loading twice in one process warns once

- **GIVEN** the same config
- **WHEN** one command loads it twice
- **THEN** each family's warning SHALL appear once

### Requirement: A version-1 key and its version-2 counterpart conflict

A file that sets both a version-1 path and the version-2 path it migrates to — for a sub-table, both the old and the new table — SHALL fail loading with a configuration error naming the file and both paths. Version-1 and version-2 paths that do not map to each other MAY appear in the same file.

#### Scenario: Old and new test command together are refused

- **GIVEN** a config with `[supervisor] test_command = "a"` and `[orchestrator.gates] test_command = "b"`
- **WHEN** it is loaded
- **THEN** loading SHALL fail with an error naming the file, `[supervisor] test_command` and `[orchestrator.gates] test_command`

#### Scenario: Unrelated old and new keys coexist

- **GIVEN** a config with no `version`, `[supervisor] test_command = "a"` and `[workers] approval = "manual"`
- **WHEN** it is loaded
- **THEN** loading SHALL succeed with both values and one deprecation warning for `[orchestrator.gates]`

### Requirement: A version-2 file does not accept the supervisor table

A file that declares `version = 2` and contains a `[supervisor]` table SHALL fail loading with a configuration error naming the file and the table and pointing at the migration table in the configuration reference.

#### Scenario: Declared version 2 with an old table is refused

- **GIVEN** a config with `version = 2` and `[supervisor] cli = "claude"`
- **WHEN** it is loaded
- **THEN** loading SHALL fail with an error naming the file and `[supervisor]`

### Requirement: The coordination tables merge across files as one unit

When the global and repository configs are merged, the `[orchestrator]`, `[workers]` and `[drive]` tables (with their sub-tables) SHALL be treated as one unit: if the repository file sets any of them after its own migration, the global file's three tables SHALL be ignored; otherwise the global file's tables SHALL apply. The worker approval (`[workers] approval`) and the orchestrator approval (`[orchestrator] approval`) SHALL be the exception: each SHALL merge per value, the repository value winning when it sets one and the global value applying when it does not, so an unset approval never overrides a set one. `default_mode` SHALL merge like any other top-level key, the repository value winning. For any pair of version-1 files every other key SHALL resolve as the `[supervisor]` section precedence did before this change.

#### Scenario: A repository table hides the global coordination tables

- **GIVEN** a global config with `[supervisor] agent_approval = "full-auto"` and a repository config with `[supervisor] test_command = "just check"`
- **WHEN** the merged configuration is loaded
- **THEN** the worker approval SHALL resolve to `full-auto`, because the repository file sets none
- **AND** the test command SHALL be `just check`

#### Scenario: Without repository tables the global ones apply

- **GIVEN** a global config with `[workers] approval = "manual"` and a repository config with none of the three tables
- **WHEN** the merged configuration is loaded
- **THEN** the worker approval SHALL resolve to `manual`

### Requirement: git-paw writes and stamps only the version-2 layout

Every configuration git-paw serializes SHALL use the version-2 layout and declare `version = 2`; when `git paw add-cli` or `git paw remove-cli` rewrites a global file that used version-1 paths, it SHALL print one line stating that the file was rewritten with the version-2 names, and naming each deprecated auto-approval table the rewrite dropped. `git paw init` SHALL backfill `version = 2` only into a file that contains no `[supervisor]` table; for a file that does, it SHALL leave `version` absent and print one line pointing at `git paw config migrate`. The generated default config SHALL show the version-2 tables as commented examples and SHALL contain no `[supervisor]` text.

#### Scenario: add-cli rewrites a global supervisor table

- **GIVEN** a global config with one custom CLI and `[supervisor] agent_approval = "manual"`
- **WHEN** `git paw add-cli my-agent /usr/local/bin/my-agent` runs
- **THEN** the rewritten file SHALL declare `version = 2`, contain `[workers]` with `approval = "manual"` and no `[supervisor]`
- **AND** stdout SHALL carry one line saying the file now uses the version-2 names

#### Scenario: add-cli drops the deprecated auto-approval tables and names them

- **GIVEN** a global config with one custom CLI, `[supervisor.auto_approve] enabled = true` and `[supervisor.common_dev_allowlist] stacks = ["rust"]`
- **WHEN** `git paw add-cli my-agent /usr/local/bin/my-agent` runs
- **THEN** the rewritten file SHALL contain no `auto_approve` and no `common_dev_allowlist` table under any name
- **AND** the one rewrite line on stdout SHALL name `[supervisor.auto_approve]` and `[supervisor.common_dev_allowlist]` as dropped

#### Scenario: init does not stamp a version-1 file

- **GIVEN** an existing `.git-paw/config.toml` with `[supervisor] enabled = true` and no `version`
- **WHEN** `git paw init` runs
- **THEN** the file SHALL still have no `version` key and its `[supervisor]` table SHALL be byte-identical
- **AND** stdout SHALL carry one line pointing at `git paw config migrate`

#### Scenario: init stamps a layout-neutral file

- **GIVEN** an existing config with only `[broker] enabled = true`
- **WHEN** `git paw init` runs
- **THEN** the file SHALL gain `version = 2`

#### Scenario: The template carries no supervisor table

- **WHEN** the default config string is generated
- **THEN** it SHALL contain the active line `version = 2` and commented `[orchestrator]`, `[orchestrator.gates]`, `[workers]` and `[drive]` examples
- **AND** it SHALL NOT contain the substring `[supervisor`

### Requirement: Bundled helpers read the version-2 keys with a version-1 fallback

The bundled helper scripts SHALL read the test command from `[orchestrator.gates] test_command` and the stuck-detection windows from `[drive] no_progress_window_seconds`, `context_bloat_threshold_k` and `blocked_on_orchestrator_window_seconds`, and SHALL fall back to the corresponding version-1 `[supervisor]` key when the version-2 key is absent, both through the TOML parser and through the regex fallback. The configuration reference's list of script-read keys SHALL name the version-2 keys and SHALL list the version-1 fallbacks as migration support.

#### Scenario: The new key is read first

- **GIVEN** a config with `[orchestrator.gates] test_command = "make test"`
- **WHEN** `sweep.sh` resolves its test command, with a TOML parser available and through its regex fallback
- **THEN** it SHALL resolve `make test` both ways

#### Scenario: A version-1 file still configures the helper

- **GIVEN** a config with only `[supervisor] test_command = "just check"` and `blocked_on_supervisor_window_seconds = 600`
- **WHEN** `sweep.sh` resolves its test command and blocked window, both ways
- **THEN** it SHALL resolve `just check` and `600`

### Requirement: The configuration reference documents the version-2 tables and the migration

The configuration reference SHALL document `default_mode`, `[orchestrator]`, `[orchestrator.gates]`, `[orchestrator.escalation]`, `[workers]` and its sub-tables, and `[drive]` and its sub-tables, SHALL state the one-unit merge rule, and SHALL carry a migration table listing every version-1 path with its version-2 path, or, for `[supervisor.auto_approve]` and `[supervisor.common_dev_allowlist]`, "dropped — deprecated 0.17.0, no effect". A test SHALL fail when the migration table and the migration step's mapping differ.

#### Scenario: The migration table matches the step

- **WHEN** the configuration reference's migration table is compared with the migration step's mapping
- **THEN** every mapped path SHALL appear in the table with the same version-2 path, every dropped path SHALL appear as dropped, and the table SHALL list nothing else

### Requirement: The config loader returns its warnings as values

Loading configuration SHALL NOT write to stderr. It SHALL return every warning it finds (worktree-runtime warnings, deprecated tables and keys) with the configuration, each naming the file it came from, and SHALL keep no process-global state to deduplicate them. The command that loaded the configuration SHALL emit each warning exactly once through its output sink.

#### Scenario: A deprecated table warns once per command

- **GIVEN** a repository config that declares a deprecated table
- **WHEN** `git paw start` runs and loads the configuration more than once
- **THEN** stderr SHALL contain that warning exactly once

#### Scenario: Two loads in one process each return the warning

- **GIVEN** a config file that produces a warning
- **WHEN** it is loaded twice in one process
- **THEN** each load SHALL return the warning

#### Scenario: An in-process caller captures the warning

- **GIVEN** a config that produces a warning, and a command run in-process with a capturing output sink
- **WHEN** the command loads the configuration
- **THEN** the sink SHALL hold the warning and the process SHALL NOT have written it to stderr

### Requirement: Configuration reference documents every specs type value

`docs/src/configuration/README.md`'s commented `[specs]` example SHALL document `type` as accepting `"openspec"`, `"markdown"`, `"speckit"` and `"superpowers"`, every value `--specs-format` accepts.

#### Scenario: Configuration reference lists every specs.type value

- **WHEN** the `[specs]` example in `docs/src/configuration/README.md` is inspected
- **THEN** it SHALL document `"openspec"`, `"markdown"`, `"speckit"` and `"superpowers"` as valid values

Test: `tests/configuration_reference_docs.rs::the_specs_example_lists_every_specs_type_value`

### Requirement: The dashboard is enabled by a `[dashboard]` key

The `[dashboard]` table SHALL accept an optional boolean `enabled`. When it is `true`, new broker sessions get a dashboard pane, per `broker-runtime`'s "Start flow conditionally creates dashboard pane". Absent in a version-2 or later document, it SHALL default to `false` and SHALL be omitted on serialization. It SHALL merge as part of the `[dashboard]` table, so a repository `[dashboard]` table replaces the global one. `show_message_log` SHALL still be accepted and SHALL have no effect.

#### Scenario: Absent key means no dashboard

- **GIVEN** a version-2 config with `[broker] enabled = true` and no `[dashboard]` table
- **WHEN** the config is loaded
- **THEN** the dashboard SHALL resolve as not enabled

#### Scenario: The key enables the dashboard

- **GIVEN** a version-2 config with `[dashboard] enabled = true`
- **WHEN** the config is loaded
- **THEN** the dashboard SHALL resolve as enabled

#### Scenario: The key round-trips

- **GIVEN** a config with `[dashboard] enabled = true` and `[dashboard.broker_log] height_lines = 30`
- **WHEN** the config is loaded and saved back
- **THEN** both values SHALL be preserved

#### Scenario: The legacy message-log key is accepted

- **GIVEN** a config with `[dashboard] show_message_log = true`
- **WHEN** the config is loaded
- **THEN** loading SHALL succeed and the dashboard's content SHALL be the same as without the key

#### Scenario: An absent key is not written

- **GIVEN** a version-2 config with a `[dashboard.broker_log]` table and no `[dashboard] enabled`
- **WHEN** the config is loaded and saved back
- **THEN** the saved file SHALL contain no `enabled` key in `[dashboard]`

#### Scenario: A repository dashboard table replaces the global one

- **GIVEN** a global config with `[dashboard] enabled = true` and a version-2 repository config with a `[dashboard]` table that does not set `enabled`
- **WHEN** the configs are merged
- **THEN** the dashboard SHALL resolve as not enabled

### Requirement: The dashboard key is documented

The configuration reference SHALL document `[dashboard] enabled`, its default, its need for the broker, and that `git paw start --dashboard` overrides it for one launch. The `git paw init` default config SHALL show it as a commented example.

#### Scenario: The reference documents the key

- **WHEN** the configuration reference is inspected
- **THEN** it SHALL describe `[dashboard] enabled`, state that it defaults to `false` and needs the broker, and state that `git paw start --dashboard` overrides it for one launch

#### Scenario: The init template shows the key commented out

- **WHEN** `git paw init` writes its default config
- **THEN** the config SHALL contain `enabled` under `[dashboard]` as a commented example

### Requirement: Version-1 configs keep the dashboard they implied

The version-1 to version-2 configuration migration SHALL set `[dashboard] enabled = true` in a version-1 document that does not set that key itself and that either sets `[broker] enabled = true` or contains a `[dashboard]` table, so it keeps the dashboard it produced before. The rule SHALL be a pure function of the document, applied in memory without writing the file. It SHALL NOT apply to a document that declares version 2 or later, which is read as written.

#### Scenario: A version-1 broker config keeps its dashboard

- **GIVEN** a config with no `version`, `[broker] enabled = true` and no `[dashboard]` table
- **WHEN** it is loaded
- **THEN** the dashboard SHALL resolve as enabled
- **AND** the file's bytes SHALL be unchanged

#### Scenario: A version-1 dashboard table implies the dashboard

- **GIVEN** a repository config with no `version` whose only dashboard setting is `[dashboard.broker_log] height_lines = 30`
- **WHEN** it is loaded
- **THEN** its `[dashboard]` table SHALL resolve with `enabled = true` and `height_lines = 30`

#### Scenario: A version-1 file without broker or dashboard settings implies nothing

- **GIVEN** a global config with no `version` that contains only `[clis.my-agent]`
- **WHEN** it is loaded
- **THEN** it SHALL contribute no `[dashboard]` table

#### Scenario: An explicit value in a version-1 file wins

- **GIVEN** a config with no `version`, `[broker] enabled = true` and `[dashboard] enabled = false`
- **WHEN** it is loaded
- **THEN** the dashboard SHALL resolve as not enabled

#### Scenario: A version-2 file is read as written

- **GIVEN** a config declaring `version = 2` with `[broker] enabled = true` and no `[dashboard] enabled`
- **WHEN** it is loaded
- **THEN** the dashboard SHALL resolve as not enabled

### Requirement: Stamping a version-1 file keeps its implied dashboard

When git-paw writes `version = 2` into a version-1 file, or rewrites a version-1 file in the version-2 layout, it SHALL write `[dashboard] enabled = true` into that file whenever the rule in "Version-1 configs keep the dashboard they implied" implied it, so the stamped file keeps its meaning. These writes are `git paw init`'s version backfill, the `add-cli` / `remove-cli` rewrite and `git paw config migrate`. The configuration reference SHALL state this rule next to its migration table.

#### Scenario: Stamping a version-1 broker config writes the key

- **GIVEN** an existing `.git-paw/config.toml` with only `[broker] enabled = true`
- **WHEN** `git paw init` backfills `version = 2` into it
- **THEN** the file SHALL declare `version = 2` and `[dashboard] enabled = true`
- **AND** loading it SHALL resolve the dashboard as enabled

#### Scenario: Rewriting a version-1 file through add-cli writes the key

- **GIVEN** a version-1 config with `[broker] enabled = true` and no `[dashboard]` table
- **WHEN** `git paw add-cli my-agent /usr/local/bin/my-agent` rewrites it in the version-2 layout
- **THEN** the file SHALL contain `[dashboard] enabled = true`

#### Scenario: config migrate writes the key

- **GIVEN** a version-1 `.git-paw/config.toml` with `[broker] enabled = true`, `[supervisor] test_command = "just check"` and no `[dashboard]` table
- **WHEN** `git paw config migrate` runs
- **THEN** the file SHALL declare `version = 2` and contain `[dashboard] enabled = true`

#### Scenario: The reference states the stamping rule

- **WHEN** the configuration reference is inspected
- **THEN** its migration table SHALL be accompanied by the rule that a version-1 broker or dashboard config gains `[dashboard] enabled = true`, in memory and when stamped

### Requirement: Version-1 `auto` approval values load as `accept-edits`

In a version-1 file `"auto"` means what is now called `accept-edits`. For a document that declares `version = 1` or no version, the version-1 to version-2 step SHALL rewrite the approval value `"auto"` to `"accept-edits"` at `[supervisor] agent_approval`, `[supervisor] approval` and every `[profiles.<name>] approval`, before or together with those keys' moves to `[workers] approval` and `[orchestrator] approval`. It SHALL leave every other approval value as written.

#### Scenario: A version-1 auto worker launches exactly as before

- **GIVEN** a version-1 config with `[supervisor] agent_approval = "auto"` and a `claude` worker
- **WHEN** the worker's pane command is built
- **THEN** it SHALL contain `--permission-mode acceptEdits`
- **AND** it SHALL be byte-identical to the command v0.20.0 built for the same config

#### Scenario: Every version-1 auto path migrates

- **GIVEN** a version-1 config with `[supervisor] agent_approval = "auto"`, `[supervisor] approval = "auto"`, `[profiles.routine] kind = "worker"` with `approval = "auto"`, and `[clis.claude] approval_args = { auto = "--permission-mode auto" }`
- **WHEN** it is loaded
- **THEN** the worker approval, the orchestrator approval and `routine`'s approval SHALL be `accept-edits`
- **AND** `[clis.claude].approval_args` SHALL map both `accept-edits` and `auto` to `--permission-mode auto`

### Requirement: A version-1 `approval_args` key `auto` is copied to `accept-edits`

For a document that declares `version = 1` or no version, the version-1 to version-2 step SHALL copy every `[clis.<name>].approval_args` key `auto` to `accept-edits`, keeping the `auto` key, so the override reaches workers that wrote `"auto"` and workers at the default alike. An existing `accept-edits` key and every other key SHALL be left as written.

#### Scenario: A version-1 override still reaches workers at the default

- **GIVEN** a version-1 config with no worker approval and `[clis.cw] command = "cw"`, `approval_args = { auto = "--permission-mode acceptEdits --disallowedTools Bash(git push:*)" }`, with and without `family = "claude"`
- **WHEN** a `cw` worker's pane command is built
- **THEN** it SHALL end with `--permission-mode acceptEdits --disallowedTools Bash(git push:*)`, as v0.20.0 built it

#### Scenario: A hand-written auto-mode override keeps working

- **GIVEN** a version-1 config with `[supervisor] agent_approval = "auto"` and `[clis.claude] approval_args = { auto = "--permission-mode auto" }`
- **WHEN** a `claude` worker's pane command is built
- **THEN** it SHALL contain `--permission-mode auto` and SHALL NOT contain `acceptEdits`

### Requirement: The version-1 `auto` rewrite is pure and applies to version 1 only

Like the rest of the version-1 to version-2 step, the `auto` rewrite SHALL be a pure, in-memory function of the document, and SHALL NOT write, rename or touch the file. A version-2 document SHALL NOT be rewritten: in it, `"auto"` means the `Auto` level of *Permission flag mapping*. A requirement or scenario in any capability that names a version-1 path set to `"auto"` SHALL be read as naming that path's version-2 name set to `"accept-edits"`.

#### Scenario: A version-2 auto is the CLI's own auto mode

- **GIVEN** a config with `version = 2` and `[workers] approval = "auto"` and a `claude` worker
- **WHEN** its pane command is built
- **THEN** it SHALL contain `--permission-mode auto`

#### Scenario: Migration leaves the file untouched

- **GIVEN** a version-1 `.git-paw/config.toml` containing `[profiles.routine] approval = "auto"`
- **WHEN** any command loads the config
- **THEN** the file's bytes and modification time SHALL be unchanged

### Requirement: An unset worker approval resolves to `auto` in every version

The migration step SHALL rewrite only values a document writes; an absent worker approval SHALL NOT be rewritten. Whenever no loaded document sets the worker approval, whatever its version, and when no configuration file is loaded at all, the worker approval SHALL be the default `auto`. When any loaded document sets one, the usual merge precedence SHALL decide, and an absent value SHALL never override a set one, even where the coordination tables otherwise merge as one unit.

#### Scenario: A version-1 file with no worker approval gets auto

- **GIVEN** a `.git-paw/config.toml` with no `version`, only `[broker] enabled = true`, no global config, and `default_cli = "claude"`
- **WHEN** a worker's pane command is built
- **THEN** it SHALL contain `--permission-mode auto` and SHALL NOT contain `--permission-mode acceptEdits`
- **AND** the orchestrator approval SHALL resolve to `auto`

#### Scenario: A version-2 file with no worker approval gets auto

- **GIVEN** a `.git-paw/config.toml` with `version = 2`, no approval keys, no global config, and `default_cli = "claude"`
- **WHEN** a worker's pane command is built
- **THEN** it SHALL contain `--permission-mode auto`
- **AND** the orchestrator approval SHALL resolve to `auto`

#### Scenario: No configuration file gets auto

- **GIVEN** a repository with no `.git-paw/config.toml`, no global config, and a `claude` worker
- **WHEN** its pane command is built
- **THEN** it SHALL contain `--permission-mode auto`
- **AND** the orchestrator approval SHALL resolve to `auto`

#### Scenario: Repository coordination tables do not unset a global approval

- **GIVEN** a global config with `version = 2`, `[workers] approval = "manual"` and `[orchestrator] approval = "accept-edits"`, and in turn a version-2 repository config whose only coordination table is `[orchestrator.gates]` and a version-1 repository config with `[supervisor] enabled = true`
- **WHEN** the merged configuration is loaded
- **THEN** the worker approval SHALL resolve to `manual` and the orchestrator approval to `accept-edits`

#### Scenario: A set worker approval wins over an unset one

- **GIVEN** a global config with `version = 2` and `[workers] approval = "manual"`, and a version-1 repository config with no approval keys
- **WHEN** the merged configuration is loaded
- **THEN** the worker approval SHALL resolve to `manual`, not the default `auto`

### Requirement: Orchestrator and delegate approvals keep their own defaults

The orchestrator approval, when unset, SHALL inherit the resolved worker approval, as before, so it is `auto` when neither is set. A delegate profile's approval SHALL keep its `manual` default; it SHALL NOT follow the worker default.

#### Scenario: The orchestrator follows the worker default and a delegate stays manual

- **GIVEN** a `version = 2` config with no approval keys and `[profiles.explorer] kind = "delegate"`, `cli = "claude"`, `skill = "explorer"`, with no `approval`
- **WHEN** the config is loaded
- **THEN** the orchestrator approval SHALL resolve to `auto`
- **AND** `explorer`'s effective approval SHALL be `manual`

### Requirement: A version-1 `auto` warns once per file

When a loaded version-1 file writes `"auto"` at an approval path, or an `approval_args` key `auto`, git-paw SHALL print exactly one warning line for that file per process, through the shared deprecation helper (`core-deprecation`). The line SHALL name the file, each such path and the replacement `accept-edits`, SHALL state that in version 2 `auto` launches the CLI's own auto mode, and for a key SHALL say that its override now applies at both `accept-edits` and `auto`.

#### Scenario: One warning names every path

- **GIVEN** a version-1 config with `[supervisor] agent_approval = "auto"` and `[profiles.routine] approval = "auto"`
- **WHEN** `git paw status` runs
- **THEN** stderr SHALL contain exactly one line naming the file, `supervisor.agent_approval`, `profiles.routine.approval`, `accept-edits` and release 0.21.0
- **AND** stdout and the exit code SHALL equal those of a run with both values written as `accept-edits` in a version-2 file

### Requirement: The version-1 `auto` warning touches only stderr and only files that write `auto`

The version-1 `auto` warning SHALL go to stderr only and SHALL NOT change stdout or the exit code. A file that leaves its approvals unset, or uses only other values, SHALL NOT produce it.

#### Scenario: Unset approvals do not warn

- **GIVEN** a version-1 config with `[supervisor] enabled = true` and no approval keys
- **WHEN** `git paw status` runs
- **THEN** stderr SHALL contain no line about `auto`

### Requirement: The registry holds the version-1 `auto` entry and config check reports it

The deprecation registry SHALL hold one entry for the version-1 `auto` with:

- the item `"auto"` as a version-1 approval value;
- the kind `configuration value`, which `supervisor-vocabulary-split` adds to the `core-deprecation` registry kinds;
- the replacement `"accept-edits"`;
- the deprecating release 0.21.0;
- no removal release, because the item is read through migration.

`git paw config check` SHALL report each such path from that entry as a warning.

#### Scenario: Config check reports the version-1 auto

- **GIVEN** a version-1 config with `[clis.claude] approval_args = { auto = "--x" }`
- **WHEN** `git paw config check` runs
- **THEN** it SHALL report a warning for `clis.claude.approval_args.auto` naming `accept-edits` and release 0.21.0

### Requirement: Init never stamps a file whose `auto` would widen

`git paw init` SHALL NOT backfill `version = 2` into a file that writes `"auto"` at an approval path or uses an `approval_args` key `auto`. For such a file it SHALL leave `version` absent and print its one-line pointer to `git paw config migrate`, exactly as it does for a file with a `[supervisor]` table. Any other file SHALL follow `supervisor-vocabulary-split`'s backfill rule.

#### Scenario: Init does not widen a profile by stamping the version

- **GIVEN** a `.git-paw/config.toml` with no `version`, no `[supervisor]` table and `[profiles.routine] kind = "worker"`, `approval = "auto"`
- **WHEN** `git paw init` runs
- **THEN** the file SHALL still have no `version` key
- **AND** stdout SHALL carry one line pointing at `git paw config migrate`

### Requirement: Add-cli and remove-cli rewrites keep what `auto` meant

When `git paw add-cli` or `git paw remove-cli` rewrites a version-1 global file, the written file SHALL carry `accept-edits` wherever the version-1 file meant it, and the rewrite notice SHALL name each approval value it rewrote and each key it copied. An unset worker approval SHALL stay unset in the written file.

#### Scenario: Add-cli writes the migrated value

- **GIVEN** a version-1 global config with `[clis.claude] approval_args = { auto = "--permission-mode auto" }`
- **WHEN** `git paw add-cli my-agent my-agent` rewrites it
- **THEN** the written file SHALL declare `version = 2` and map both `accept-edits` and `auto` to `--permission-mode auto` under `[clis.claude].approval_args`
- **AND** the rewrite notice SHALL name `clis.claude.approval_args.auto`

#### Scenario: Add-cli leaves an unset worker approval unset

- **GIVEN** a version-1 global config with one custom CLI and no approval keys
- **WHEN** `git paw add-cli my-agent my-agent` rewrites it
- **THEN** the written file SHALL declare `version = 2` and SHALL contain no `approval` key under `[workers]` or `[orchestrator]`
- **AND** the rewrite notice SHALL name no approval value or key

### Requirement: `git paw config migrate` rewrites a version-1 file in the version-2 layout

The system SHALL provide `git paw config migrate [--dry-run] [--path <file>]`. It SHALL migrate the repository's `.git-paw/config.toml`, or the file named by `--path`, which is how the user-level config is migrated. For a file declaring `version = 1` or no version, it SHALL apply the in-memory migration step's mapping from the same table, set `version = 2`, write the file atomically and print one stdout line naming the file and what moved or was dropped.

#### Scenario: A version-1 repository config is migrated

- **GIVEN** a `.git-paw/config.toml` with no `version`, `[supervisor] enabled = true`, `test_command = "just check"`, `agent_approval = "manual"` and `[supervisor.correction] max_cycles = 3`
- **WHEN** `git paw config migrate` runs
- **THEN** the file SHALL declare `version = 2`, `default_mode = "coordinated"`, `[orchestrator.gates] test_command = "just check"`, `[workers] approval = "manual"` and `[drive.correction] max_cycles = 3`
- **AND** the file SHALL contain no `[supervisor` text
- **AND** stdout SHALL carry one line naming `.git-paw/config.toml` and each moved path
- **AND** the process SHALL exit 0

#### Scenario: The user-level file is migrated by path

- **GIVEN** a user-level config at `/home/u/.config/git-paw/config.toml` with `[supervisor] cli = "claude"`
- **WHEN** `git paw config migrate --path /home/u/.config/git-paw/config.toml` runs
- **THEN** that file SHALL declare `version = 2` and `[orchestrator] cli = "claude"`
- **AND** the repository's `.git-paw/config.toml` SHALL keep its bytes

### Requirement: A migrated file keeps its meaning

Loading a file rewritten by `git paw config migrate` SHALL produce a configuration equal to the one loaded from the original file. The rewrite SHALL write the version-1 approval value `"auto"` as `"accept-edits"`, copy an `approval_args` key `auto` to `accept-edits`, and name each approval value it rewrote in its stdout line.

#### Scenario: Every mapped path round-trips through the rewrite

- **GIVEN** for each row of the version-1 to version-2 table, a version-1 file that sets that path
- **WHEN** `git paw config migrate` rewrites it
- **THEN** loading the rewritten file SHALL produce a configuration equal to the one loaded from the original file

#### Scenario: The version-1 auto keeps its meaning

- **GIVEN** a version-1 file with `[supervisor] agent_approval = "auto"`
- **WHEN** `git paw config migrate` runs
- **THEN** the file SHALL contain `[workers] approval = "accept-edits"`
- **AND** stdout SHALL name `supervisor.agent_approval` as a rewritten approval value

### Requirement: `git paw config migrate` keeps comments and layout

The rewrite SHALL keep every comment, blank line and key order outside the moved and dropped paths byte-identical. A comment attached to a moved key or table SHALL move with it. A comment inside a dropped table SHALL be removed with the table. Values SHALL keep their written form (quoting, inline or standard tables, arrays) where the value itself is unchanged.

#### Scenario: Comments survive the migration

- **GIVEN** a version-1 file with a header comment `# team config`, `[broker]` with the comment `# fixed port for CI` above `port = 9119`, and `[supervisor]` with the comment `# run the full suite` above `test_command = "just check"`
- **WHEN** `git paw config migrate` runs
- **THEN** the file SHALL still start with `# team config`
- **AND** the `[broker]` table and its comment SHALL be byte-identical
- **AND** `# run the full suite` SHALL appear directly above `test_command = "just check"` under `[orchestrator.gates]`

### Requirement: `git paw config migrate --dry-run` shows the change and writes nothing

With `--dry-run`, the command SHALL print a unified diff between the file as it is and the file it would write, labelled with the file path, and SHALL NOT write, rename or touch any file. For a file it would not change it SHALL print the same nothing-to-do line as a normal run and no diff.

#### Scenario: A dry run prints the diff only

- **GIVEN** a version-1 `.git-paw/config.toml` with `[supervisor] test_command = "just check"`
- **WHEN** `git paw config migrate --dry-run` runs
- **THEN** stdout SHALL carry a unified diff removing `[supervisor]` and adding `version = 2` and `[orchestrator.gates]`
- **AND** the file's bytes and modification time SHALL be unchanged
- **AND** the process SHALL exit 0

### Requirement: `git paw config migrate` is idempotent

For a file that already declares `version = 2`, `git paw config migrate` SHALL print one line saying the file is already version 2, SHALL change nothing and SHALL exit 0.

#### Scenario: A second run changes nothing

- **GIVEN** a file that `git paw config migrate` has already rewritten
- **WHEN** `git paw config migrate` runs again
- **THEN** stdout SHALL carry one line saying the file is already version 2
- **AND** the file's bytes and modification time SHALL be unchanged
- **AND** the process SHALL exit 0

### Requirement: `git paw config migrate` refuses a file it cannot migrate

The command SHALL exit 0 when it migrated the file or had nothing to do. It SHALL exit 1, write nothing and print the reason to stderr when the file is missing, does not parse, declares an unsupported version, sets a version-1 path with its version-2 counterpart, or has `[supervisor]` in a version-2 file. `--dry-run` SHALL use the same exit codes.

#### Scenario: A conflict is refused

- **GIVEN** a version-1 file with `[supervisor] cli = "a"` and `[orchestrator] cli = "b"`
- **WHEN** `git paw config migrate` runs, with or without `--dry-run`
- **THEN** stderr SHALL name `supervisor.cli` and `orchestrator.cli`
- **AND** the file SHALL be unchanged
- **AND** the process SHALL exit 1

#### Scenario: A missing file is refused

- **GIVEN** a repository without `.git-paw/config.toml`
- **WHEN** `git paw config migrate` runs
- **THEN** stderr SHALL name the missing path
- **AND** the process SHALL exit 1

### Requirement: `git paw config migrate` documents itself

The subcommand SHALL carry `about`, `long_about` with examples, and a `help` string on every flag. Its help SHALL state that the repository file is the default and that `--path` names another file, such as the user-level config.

#### Scenario: The help names the default file and the path flag

- **WHEN** the user runs `git paw config migrate --help`
- **THEN** the output SHALL name `.git-paw/config.toml`, `--dry-run` and `--path`
- **AND** it SHALL carry at least one example
