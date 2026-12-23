# git-paw OpenSpec Specifications

Formal capability specifications for git-paw using [OpenSpec](https://github.com/Fission-AI/OpenSpec).

## Structure

```
openspec/
├── README.md                # This file
├── changes/                 # Active change proposals
│   ├── landing-first-core/  # v0.24.0: proposal, design, tasks and its specs
│   └── archive/             # Archived changes (git-ignored)
└── specs/                   # The main specs; made when v0.24.0's change is archived
```

v0.24.0 rebuilt git-paw, so v0.23.0's specs are gone. Its own are in
[`changes/landing-first-core/specs/`](changes/landing-first-core/specs/) and move to `specs/` when the
change is archived. The docs site shows them on its Specifications page.

## Conventions

- **RFC 2119 keywords**: `SHALL`, `MUST`, `SHOULD`, `MAY` indicate requirement levels
- **GIVEN/WHEN/THEN**: each scenario follows this format
- **Tests**: every scenario has at least one test that fails when the behaviour breaks
- **One spec per capability**: a capability is something git-paw does, not a module

## Capabilities and where they live

| Capability | Mostly in |
|------------|-----------|
| `landing` | `src/core/land.rs`, `src/core/forecast.rs`, `src/core/ticks.rs`, `src/core/requests.rs`, `src/app/land/` |
| `verification` | `src/core/verify.rs`, `src/app/checks.rs`, `src/app/verify.rs` |
| `worktree-provisioning` | `src/core/provision.rs`, `src/app/provision.rs`, `src/app/worktree.rs`, `src/app/guards.rs` |
| `config-v3` | `src/config/`, `src/app/config_check.rs`, `src/app/init.rs`, `presets/` |
| `state-store` | `src/adapters/store_fs.rs`, `src/app/records.rs` |
| `branch-status` | `src/app/status.rs` |
| `cleanup` | `src/app/clean.rs` |
| `diagnostics` | `src/app/doctor.rs`, `src/app/leftovers.rs` |
| `agent-help` | `src/app/help_agents.md`, `src/cli/`, `src/output.rs` |

## Usage

```bash
# List active changes
openspec list

# Validate a change and its specs
openspec validate landing-first-core --strict

# Browse everything interactively
openspec view
```
