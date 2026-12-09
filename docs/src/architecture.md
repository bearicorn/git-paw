# Architecture

This chapter covers git-paw's internal architecture: module structure, data flow, and key design decisions.

It describes the code as it is today. For the structure the code is moving toward — and the rules new code follows — see [Target Architecture](architecture-direction.md).

## Module Diagram

```
┌───────────────────────────────────────────────────────────────────────┐
│        main.rs  (entry layer: parse, resolve, prompt, attach)         │
│       commands/  (library use cases: context + options → outcome)     │
├──────────┬──────────────┬──────────────┬─────────────┬────────────────┤
│  cli.rs  │ interactive/ │   config/    │   error.rs  │    dirs.rs     │
│  (clap)  │  (prompts,   │    (TOML)    │  (PawError) │     (XDG)      │
│          │   pickers)   │              │             │                │
├──────────┴──────────────┴──────────────┴─────────────┴────────────────┤
│                                                                       │
│  detect.rs    git.rs       session.rs   logging/     agents.rs        │
│  (PATH scan)  (worktrees)  (JSON state) (pane logs)  (AGENTS.md)      │
│                                                                       │
│  surface.rs                                                           │
│  (SessionLayout + SurfaceRole: the reserved-index record)             │
│                                                                       │
│  skills.rs    init.rs      replay/      selftest.rs  doctor.rs        │
│  (skill       (project     (log         (smoke       (preflight       │
│   templates)   bootstrap)   playback)    check)       diagnostics)    │
│                                                                       │
│  domain.rs    lock.rs      random.rs    command_runner.rs             │
│  (newtypes)   (add/remove  (UUID v4)    (process-execution seam)      │
│                lock)                                                  │
│                                                                       │
│  static_regex.rs                                                      │
│  (one audited compiler for build-time regex patterns)                 │
│                                                                       │
│  worktree_provision.rs       dashboard.rs + dashboard/                │
│  (env copies, ports, hooks)  (TUI: model, view, log panel)            │
├───────────────────────────────────────────────────────────────────────┤
│  broker/               supervisor/               specs/               │
│  ├── mod.rs            ├── mod.rs                ├── mod.rs           │
│  ├── server.rs         ├── approval_gate.rs      ├── openspec.rs      │
│  ├── messages.rs       ├── branch_refresh.rs     ├── markdown.rs      │
│  ├── delivery.rs       ├── claim.rs              ├── speckit.rs       │
│  ├── conflict.rs       ├── drive.rs              ├── superpowers.rs   │
│  ├── learnings.rs      ├── keys.rs               └── resolve.rs       │
│  ├── watcher.rs        ├── loop_binding.rs                            │
│  ├── publish.rs        ├── manual_approvals.rs   opsx/                │
│  └── wire.rs           └── permission_prompt.rs  ├── mod.rs           │
│                                                  └── role_guard.rs    │
│                                                                       │
│                                                  coordination/        │
│                                                  ├── mod.rs           │
│                                                  ├── inventory.rs     │
│                                                  └── tell.rs          │
├───────────────────────────────────────────────────────────────────────┤
│  terminal/             tmux/                 mcp/                     │
│  ├── mod.rs  (port)    ├── mod.rs            ├── mod.rs               │
│  ├── tmux.rs (adapter) ├── command.rs        ├── server.rs            │
│  ├── fake.rs           ├── layout.rs         ├── logging.rs           │
│  └── fixtures/         ├── readiness.rs      ├── query/               │
│      (argv goldens)    └── session.rs        └── tools/               │
└───────────────────────────────────────────────────────────────────────┘
```

### Module Responsibilities

| Module | File | Purpose |
|--------|------|---------|
| **Entry point** | `src/main.rs`, `src/lib.rs` | `main.rs` is the entry layer only: it parses arguments, resolves the inputs (current directory, config, and the interactive prompts — the "Start in coordinated mode?" question, the purge confirmation, the `setup-cli` confirmation, and the branch/spec pickers handed to the commands as an injected `interactive::Prompter`), dispatches into `git_paw::commands`, renders the outcome, and performs the terminal steps a command's `LaunchOutcome` asks for: attach (or print the detached hint), reattach-or-refuse an already-running session, or take the drive-loop binding and run the unattended loop. The only other functions it holds are allowed by name: `cmd_prompt_profile` (hidden `__prompt-profile`), `cmd_setup_cli` / `confirm_setup` (plan print, terminal check, confirmation) and `cmd_dashboard` (the thin `__dashboard` client). `lib.rs` is the library target the binary, the MCP server and the integration tests share — internal, not a stable API. |
| **Commands** | `src/commands/` | The command use cases, in the **library** as `git_paw::commands` (internal API, not covered by semver). Each family takes a `CommandContext` (the repository root and its config — handed in loaded, or loaded on first use so error ordering is unchanged), an options struct and an injected `Output` sink, and returns a typed outcome; it never reads the current directory or stdin, prompts, prints, attaches, or runs the drive loop. `output.rs` (the `Output` port — `line` / `warn` — and `CaptureOutput`, which collects lines for in-process callers; the terminal adapter that writes stdout/stderr lives in the entry layer, `main.rs`), `start.rs` (fresh launch, restart-from-pause, spec-driven launch), `supervisor.rs` (`supervisor`, plus the drive-loop binding and run wiring the entry layer drives), `recover.rs`, `add.rs`, `remove.rs`, `pause.rs`, `stop.rs`, `status.rs`, `attach.rs`, `approvals.rs`, `replay.rs`, `clis.rs` (`list-clis` / `add-cli` / `remove-cli`), `setup_cli.rs` (`setup-cli`: `prepare` resolves the CLI identity and plans an apply or an undo, writing nothing; only `apply_setup` / `apply_undo` write, and `main.rs` calls them after printing the plan and getting the confirmation or `--yes`), `purge.rs` (`purge`, stale-receipt purge and invalidation, and the shared per-worktree teardown `detach_worktree` with its branch-retirement rules), `launch.rs` (`attach_agent` / `AttachContext`, prompt composition, `LaunchOutcome`, the per-repo discovery file), `entry_points.rs` (submitting a spec format's workflow entry point once a pane is idle), `send.rs` (the hidden `__send` behind `sweep.sh tell`: verified delivery of a message to one coding agent), `record.rs` (the hidden `__record` recorder: writes the output stream the entry layer hands it to an asciinema recording until the stream ends), `spec_mode.rs` (`SpecMode` and `apply_spec_mode`), plus shared `helpers.rs` (including `start_broker_host`, which spawns the host's service surface and waits for `/status`). Two modules are entry-layer or host code and exempt by name: `completions.rs` (writes the generated completion script to stdout) and `broker_host.rs` (the hidden `__broker` host: builds the broker state, starts the broker, and blocks until SIGHUP / orphaned / terminal hang-up). |
| **Machine-readable output** | `src/output.rs` | The `--json` documents of the `cli-machine-output` contract: one typed `Serialize` struct per command (`StatusOutput`, `DoctorOutput`, `ApprovalsOutput`, `AddOutput`, `RemoveOutput`, `ClisOutput`), `SCHEMA_VERSION`, `print_json` (writes one document through the command's `Output` sink) and `ProgressToStderr` (the adapter a command runs under in JSON mode, so its progress lines go to stderr). It defines *what* a command reports as JSON; `src/commands/output.rs` is the `Output` port that decides *where* any line goes. |
| **CLI** | `src/cli.rs` | Argument parsing with clap v4 derive macros. Defines all subcommands, flags (`--from-all-specs`, `--specs`, `--specs-format`, `--coordinated`, `--bare`, `--force`, ...; the deprecated `--supervisor` / `--no-supervisor` aliases are hidden), and help text. |
| **Agent CLIs** | `src/agent_cli/` | What each agent CLI is and how to drive it. `CliFamily` (closed set: `claude`, `codex`, `agy`, `qwen`, `cursor-agent`, `generic`), the `CliProvider` trait with one in-tree provider per family (its defaults are the generic Null Object), the detection `ROSTER`, and `CliProfile` — the record each agent CLI resolves into: id, launch command and `args`, family, approval flags, session-id / resume / headless templates, MCP capability, prompt profile, plus the one launch-command builder and the ambiguous-shim check. Warnings (the unsandboxed full-auto launch, an uncompilable recorded profile) are returned to the caller, never printed here. `usage.rs` is the usage facet: `CliProvider::usage` / `reports_cost` per family, read through a `UsageCache`. Code outside this module never compares a CLI name; `tests/source_audit.rs` enforces it. |
| **Detection** | `src/detect.rs` | Scans `PATH` for the known AI CLI binaries of the `agent_cli` roster (`KNOWN_CLIS`). Resolves custom CLIs from config. Merges and deduplicates. |
| **Git** | `src/git.rs` | Validates git repos, lists branches (local + remote, deduplicated), creates/removes worktrees, derives safe directory names. |
| **Terminal** | `src/terminal/` | The terminal port. `mod.rs` defines `TerminalBackend` — every orchestration-path terminal operation (open/close a session from a `SessionPlan`, spawn/kill/label a surface, list surfaces with their owning worktree, send text and named keys as separate operations, read a screen tail and a surface's foreground process, relaunch a surface's CLI or answer its first-run dialog, stream output to a log, grid layout, attach/detach, and run / stop / query a detached **service** outside the agent grid — the broker host) in git-paw's terms, keyed by an opaque `SurfaceId`. `tmux.rs` is the tmux adapter (`TmuxBackend`) over the `src/tmux/` builders and the `CommandRunner` seam; it alone converts a layout position to a tmux target, implements a service as a detached named window (`new-window -d -n <name>`), and `fixtures/` pins its argv to the pre-port behaviour. `fake.rs` (`FakeBackend`) records operations and answers scripted screens, owners and processes for logic tests. |
| **Tmux** | `src/tmux/` | Tmux orchestration. `command.rs` holds the `TmuxSessionBuilder` plus the coordinated-session, add-agent, and remove-retile command builders (pure argv assembly, pane titles, the agent grid every session uses); `layout.rs` the equal-width agent-row rebalance; `readiness.rs` the launch-readiness gate; `session.rs` runtime operations on live sessions (liveness probes, session-name resolution, attach/detach, pane and session teardown, pane-to-worktree reconciliation). |
| **Session** | `src/session.rs`, `src/session/` | Persists session state to JSON files under `~/.local/share/git-paw/sessions/`. Atomic writes, crash recovery. Also writes the per-repo discovery file (see below). `session.rs` holds the `Session` / `WorktreeEntry` model (no serde); `session/wire.rs` is the file format — `SessionFile` / `WorktreeEntryFile`, mapped to and from the model, with a leading `schema_version`. A file declaring a newer version than the binary supports is never read as absent and never overwritten. `session/store.rs` runs every write under the per-session lock. |
| **Surface** | `src/surface.rs` | The session's pane-layout record and the role each surface plays. `SessionLayout` — derived from a saved session or from a launch plan, never persisted — owns every reserved-index fact: which index holds the dashboard, where coding agents start, and what each launch records. No surface runs the orchestrator: it drives the session from outside it. `SurfaceRole` (`Dashboard` / `Coding(agent id)` / `Unknown`) is produced by the single resolver `SessionLayout::resolve`, which matches a surface's owning worktree path through the core owner rule `resolve_agent` (exact canonical path) before consulting the dashboard's reserved index; a pre-relocation session's old orchestrator pane resolves as `Unknown`. Decision code matches on the role instead of comparing a pane index to a literal or an agent id to the root identity; the orchestrator's broker wire identity (`orchestrator`, with the deprecated spelling `supervisor` recognised by `is_root_identity`) is defined here once. The coordinated-window grid geometry (`GridSettings`, `SupervisorLayout`, `supervisor_layout`, `layout_for`, `SUPERVISOR_PANE_OFFSET`) lives here too so `src/tmux/` depends on core rather than on `src/supervisor/`. |
| **Config** | `src/config/` | Parses TOML from global (`~/.config/git-paw/config.toml`) and per-repo (`.git-paw/config.toml`). Merges with repo-wins semantics. `mod.rs` holds `PawConfig` (the in-memory model, no serde) and loading; `wire.rs` is the file format — serde types mirroring each section, mapped to and from the model; `migrate.rs` holds `CURRENT_CONFIG_VERSION` and the in-memory migration chain run on the parsed document before the typed deserialize; one file per section: `broker.rs`, `cli.rs` (custom CLIs and presets), `dashboard.rs`, `layout.rs`, `prompt_profile.rs` (per-CLI prompt-shape profiles), `specs.rs`, `supervisor.rs` (the version-2 `default_mode`, `[orchestrator]`, `[workers]` and `[drive]` tables). |
| **Interactive** | `src/interactive/` | Terminal prompts, split by altitude behind the `Prompter` trait seam: `resolver.rs` (terminal-free selection logic, `PickerState`, spec grouping), `prompter.rs` (the dialoguer `TerminalPrompter`), `picker.rs` (the ratatui/crossterm fuzzy multi-select and its terminal lifecycle). The branch and spec multi-selects are fuzzy-filter pickers (type to filter, space to toggle); the mode and CLI single-selects use dialoguer. Skips prompts when flags are provided. |
| **Error** | `src/error.rs` | `PawError` enum with thiserror. Actionable error messages and distinct exit codes. |
| **Dirs** | `src/dirs.rs` | In-tree platform XDG path helper. Replaces the upstream `dirs` crate (removed in v0.5.0 for license reasons); see `AGENTS.md § Dependencies`. |
| **Agents** | `src/agents.rs` | Generates the gitignored `.git-paw/AGENTS.local.md` sidecar (the combined view) per worktree; manages the `<!-- git-paw:start … end -->` marker region; leaves the tracked `AGENTS.md` committable. |
| **Skills** | `src/skills.rs` | Resolves agent skills following the [agentskills.io specification](https://agentskills.io) through one entry point, `skills::resolve(name, repo_root)` — the main working tree's `.agents/skills/<name>/SKILL.md` first, then a user override `<config_dir>/git-paw/agent-skills/<name>/SKILL.md`, then the default embedded in the binary (`cli-setup` is never overridden; `resolve_from` over explicit `SkillRoots` is the pure core, reserved for `skills.rs` and tests) — and renders their placeholders. Injects coordination + orchestrator instructions into the worktree sidecar. Owns the compiled bundled-package registry (`skills::bundled_packages()`): each bundled skill is an agentskills.io package under `assets/agent-skills/<name>/` (`SKILL.md` plus its `scripts/`, `references/`, `assets/`; the shared `_paw_common.sh` lives once in `assets/agent-skills/_shared/scripts/`), and embedded resolution, `git paw init`'s helpers, worktree provisioning (`skills::packages_for_worktree`, a pure selection), the `.git-paw/skills/` export, doctor and the `setup-cli` grant table all derive from it. |
| **Init** | `src/init.rs` | `git paw init` bootstrap. Creates `.git-paw/` (with `logs/`, `tmp/`), installs every bundled skill package under `.git-paw/skills/<package>/` (rendered `SKILL.md`, executable `scripts/`) with the helpers' deprecated compatibility copies under `.git-paw/scripts/`, writes the default config, and adds gitignore entries. Every file is replaced atomically (temporary file + rename) and only when its content differs; `git paw start` runs the same root install. Prompts for the spec system and records `[specs]` (no filesystem auto-detection). |
| **Replay** | `src/replay/` | `git paw replay`. A functional core and its adapters: `timeline.rs` is pure — it merges the manifest's session entries, broker events, commits and transcript turns, orders them, collapses heartbeat runs and sanitizes every summary; `record.rs` reads a session record (manifest, `events.jsonl`, captures); `commits.rs` reads each agent's commit range through `git::commits_in_range`; `transcript.rs` holds the per-CLI `TranscriptSource` strategy (Claude-format, `NoTranscript`); `select.rs` picks the record and the agent; `player.rs` is the `CastPlayer` port with its `asciinema` adapter (resolved with `which`, run as `asciinema play <file>` with an argument vector and the terminal inherited), which `--cast` plays a recording through. The library returns a typed outcome; the entry layer renders text or JSON, or copies `--raw` bytes (a `.cast` recording's output-event data). |
| **Per-CLI setup** | `src/cli_setup/` | `git paw setup-cli`, the only thing in git-paw that writes an agent CLI's own settings. `facts.rs` is the compiled per-CLI fact table and the fixed grant table; `plan.rs` and `undo.rs` are the pure planners over file snapshots; `render.rs` prints the plan; `record.rs` is the setup record's shape; `shell.rs` is the imperative shell (git queries through `CommandRunner`, snapshot collection, atomic writes); `doctor.rs` holds the two read-only `doctor` checks. |
| **Doctor** | `src/doctor.rs` | `git paw doctor`. Preflight diagnostics: a probe layer gathers environment/CLI/config/spec/script/broker/coordination/session/hygiene facts, and pure check functions map them to grouped ✓/⚠/✗ results with remedies. The Session group runs `session::reconcile` over observations gathered through the terminal backend, git, the broker probe and the filesystem; `--fix` applies its `repair_plan` through the session store, then re-checks. Read-only without `--fix`. Renders human or `--json`; exits non-zero only when a check fails (warnings exit 0). `--live` folds in the `selftest` verdict. |
| **Selftest** | `src/selftest.rs` | `git paw selftest`. Isolated end-to-end lifecycle smoke check (start → add → remove → stop) against a throwaway repo and a dummy CLI (`cat`) — private tmux socket, ephemeral broker port, isolated `HOME`, no LLM backend. The shipped form of the dogfood isolation recipe. |
| **Logging** | `src/logging/` | Per-run session records at `.git-paw/logs/<session>-<started>/`. `record.rs` names and enumerates records (per-run and legacy) and selects old ones to prune; `manifest.rs` is the `manifest.json` wire type; `session_record.rs` resolves a session's record from its saved name and start time and makes the launch / `add` / `remove` / `purge` / recovery manifest writes; `private.rs` creates record paths owner-only (`0700` / `0600`) and refuses symbolic links. `cast.rs` is the pure asciinema v2 encoder and decoder: header, output and resize events, UTF-8 carry-over across reads, continuation of an existing recording, and the output data `--raw` writes. Capture files (`<branch>.cast`; `<branch>.log` in older records) are written by the hidden `git paw __record` (`commands/record.rs`), which the terminal backend's output stream feeds: on tmux, `pipe-pane -o` runs `<exe> __record <path> --cols #{pane_width} --rows #{pane_height}` with both paths shell-quoted and their `#` and `%` doubled. The recorder times each read with a monotonic clock, refuses a symbolic link, creates the file `0600` and writes each event line as it is made. The broker host appends `events.jsonl`. |
| **Worktree provisioning** | `src/worktree_provision.rs` | Per-worktree runtime isolation driven by `[worktree]` config: copies declared env files into a new worktree, allocates its port block (`base + slot * stride`) into a managed `.env.local` block, links the declared `[worktree.shared_deps]` caches to the main checkout (refusing build/install output, tracked or non-ignored paths), and runs the consumer's `on_create` / `on_remove` hooks. |
| **Process seam** | `src/command_runner.rs` | The `CommandRunner` trait every `git` / `tmux` invocation goes through: production wires `RealCommandRunner`, tests inject a fake that records argv and returns scripted output. |
| **Domain** | `src/domain.rs` | Domain value objects — `BranchName` (the one construction point for branch-derived names), `AgentId`, `SessionName`, `BranchSlug`, `WorktreePath` — plus `shell_quote` for paths interpolated into shell commands. See [Domain value objects](#domain-value-objects). |
| **Lock** | `src/lock.rs` | Advisory OS file lock on `<repo>/.git-paw/.add-remove.lock`, taken without waiting by `git paw add` and `git paw remove` so two concurrent pane splices cannot interleave. The OS releases it when its holder exits, so a crash never leaves it held; the file itself persists. |
| **Random** | `src/random.rs` | Version-4 UUIDs built from OS randomness (no `uuid` dependency), used for CLI session ids. |
| **Static regex** | `src/static_regex.rs` | The single audited compiler for regex patterns fixed at build time. `static_regex(pattern: &'static str)` carries the only `#[allow(clippy::expect_used)]` in non-test code; every pattern routed through it is compiled by a unit test, so an invalid static pattern fails `cargo test` instead of panicking at run time. Patterns that arrive at run time are compiled by their caller with the error propagated. |
| **Dashboard** | `src/dashboard.rs`, `src/dashboard/` | The opt-in `git paw __dashboard` TUI (usage panel + Broker log panel), a thin HTTP client of the broker. Detail below. |
| **Broker** | `src/broker/` | HTTP coordination server (axum) with watcher + conflict detector + learnings subsystems. Detail below. |
| **Supervisor** | `src/supervisor/` | Coordinated-mode subsystems (unattended drive loop and its one-loop-per-session binding, permission-prompt detection, the live-prompt gate and per-pane claim, keystroke dispatch, manual-decision log, branch refresh). Detail below. |
| **Specs** | `src/specs/` | Spec scanning. Four backends (`openspec`, `markdown`, `speckit`, `superpowers`); `mod.rs` holds the dispatch entry point and `resolve.rs` resolves `--specs` names. |
| **Task prompts** | `src/task_prompts.rs` | The task-prompt template shape, its rendering, the no-spec fallback, and `templates_for`, which reads each format's templates from its `SpecBackend`. Each format declares a prose template and, optionally, a **workflow entry point** template — the single command line a launch submits as its own composer message once the agent's pane goes idle. The launch's `build_task_prompt` and the doctor's spec-workflow probe both read the same templates, so no workflow command is written in Rust and the two cannot drift. |
| **opsx** | `src/opsx/` | OpenSpec role-gating guard (`role_guard.rs`): run by the broker on every committed `agent.artifact`, it flags archive activity by a coding agent (any agent other than the orchestrator) per `[opsx] role_gating`. Inert unless the spec engine is OpenSpec. |
| **MCP** | `src/mcp/` | `git paw mcp`. Model Context Protocol server over stdio. Read-only tools expose coordination, governance, docs, specs, session, learnings, skills, git, and source-browsing state to MCP-aware clients; the bounded write surface is four session-scoped publish tools (a worktree publishes as its own agent, the main working tree as `orchestrator`) plus, for a root session only, the session lifecycle tools and the two verdict tools, and the spec-authoring write tools for a root session of a repository that set `[mcp] allow_repo_writes`. Runs standalone (no session/broker/orchestrator required; broker-backed reads degrade to empty results). Detail below. |
| **Coordination** | `src/coordination/` | User→agent coordination helpers (inventory + target validation) backing the `/agents` and `/tell` orchestrator commands. Distinct from `src/broker/` peer-to-peer (agent↔agent) coordination. Detail below. |

### `src/broker/` modules

| File | Purpose |
|------|---------|
| `src/broker/mod.rs` | Public surface (start/stop entry points, shared state types). |
| `src/broker/server.rs` | `axum` HTTP server: `/publish`, `POST /watch`, `DELETE /watch` (authority-gated withdrawal), `/messages/:agent_id`, `/status`, `/log`. Validates each incoming `/publish` body (message schema, `agent_id` pattern, unfilled-placeholder rejection) before handing it to delivery. |
| `src/broker/messages.rs` | `BrokerMessage` enum + payload types + slug validation. The in-memory model; it derives no serde. |
| `src/broker/wire.rs` | The broker's wire formats. `WireMessage` and the payload wire structs define every message's JSON (the source of truth for the wire format used in user-facing examples), mapped to and from `BrokerMessage` by two exhaustive matches. The HTTP bodies — `StatusResponse` / `AgentStatus`, `LogResponse` / `LogEntry`, `PollResponse`, `ErrorBody` — are defined here once: the server encodes them, every client decodes them, and `/status`, `/log` and `/messages` carry the protocol `schema_version`. |
| `src/broker/client.rs` | `BrokerClient`: the one HTTP client every process other than the broker host uses — bounded-timeout `GET /status`, `GET /log?since=&wait=`, `POST /publish`, `POST /watch` (with an optional spec id), `DELETE /watch` (`unwatch`, sending the authority credential), and the repository-scoped stale-broker probe. The dashboard, the launcher, `add`, `status`, the drive loop and the MCP server all go through it. |
| `src/broker/publish.rs` | Client-side helpers for callers outside the broker process (thin wrappers over `BrokerClient`): build `BrokerMessage` values and publish them over HTTP, register a live `/watch` target, fetch `/log` (by cursor, optionally long-polling), and fetch the wave-progress object from `/status`. Shared by `commands::supervisor::supervisor`, `git paw status`, and the MCP query and publish tools. |
| `src/broker/delivery.rs` | Delivery layer: assigns each message its sequence number, updates the sender's record, appends it to the message log, and routes it into inboxes (broadcast, the orchestrator inbox `/messages/orchestrator`, targeted delivery). Also cursor-based polling, the dashboard snapshot, and the broker-log flush loop. |
| `src/broker/watcher.rs` | Git-status polling watcher: one task per worktree runs `git --no-optional-locks status --porcelain` every 2 s (never taking `index.lock`) and publishes `agent.status` (with `modified_files`) when the reported path set changes; reads `git rev-parse HEAD` on the same tick and marks wave progress when the branch tip moves (the first observation is a baseline); publishes no status while a rebase, `git am`, merge, cherry-pick or revert is in progress; stops on its per-target cancel token (`DELETE /watch`) or prunes a worktree that has vanished. |
| `src/broker/conflict.rs` | Forward / in-flight / ownership conflict detection. Auto-emits `[conflict-detector]`-tagged `agent.feedback` from the reserved sender `conflict-detector` and escalates via `agent.question`. |
| `src/broker/learnings.rs` | Opt-in learnings subsystem. Aggregates the deterministic signals (stuck durations, recovery cycles, conflict events, permission patterns) plus published qualitative `agent.learning` records, and flushes them to `.git-paw/session-learnings.md`. |

`src/dashboard.rs` (top-level, not inside `src/broker/`) renders the dashboard
pane: the usage panel and the Broker log panel. It polls the broker over HTTP
(`GET /status` for reachability and the wave status, `GET /log?since=<seq>` for
the log) and reads usage on its own thread every 10 seconds with the same
query as `git paw status --json` (`src/usage.rs`). It holds no broker state and
writes no session, config or broker state. The dashboard is opt-in
(`[dashboard] enabled` or `git paw start --dashboard`) and needs the broker; a
session that has one keeps it at pane index 0, in coordinated and bare
sessions alike (see the layout diagrams below).

The dashboard is structured as **Model-View-Update**:

| File | Purpose |
|------|---------|
| `src/dashboard.rs` | The **Model** (`Model` — every input to the view: the latest usage snapshot and when it was read, the configured budget caps, the Broker log buffer, filter, focus and selection, the broker-reachability and stalled-wave indicators, and the current time) and the **Update** (`Msg` + a pure `update(&mut Model, Msg)`), plus what MVU cannot own: terminal setup/teardown, the `poll_tty` FFI, the `getppid() == 1` orphan-exit gate, the broker poll, and the event loop. A failed poll sets the Model's broker-unreachable flag (rendered in the status line; the log keeps its rows and a stalled-wave warning stays, marked stale); a lower `/status` `uptime_seconds` than last seen is a restarted host, which rewinds the log cursor. |
| `src/dashboard/view.rs` | The **View**. `view_model` is a pure function from the `Model` to the view state: usage rows, tier subtotals, the orchestrator and total rows, cap progress, the visible Broker log rows after filtering and per-agent heartbeat collapse, the status line, and the focus and selection markers. It does no I/O, reads no clock and takes no lock; the draw step only lays out what it returns, so view states are asserted in tests without a terminal. |
| `src/dashboard/broker_log.rs` | The Broker log panel: ring buffer, filter chips, per-agent heartbeat collapse, selection/overlay state, key handling, and its own rendering. |

The event loop drains crossterm key presses, the per-tick broker poll, new
broker-log entries and usage snapshots from the reader thread into `Msg`
values, routes each through `update`, and renders the view state of the
resulting `Model`, rather than mutating local state inline. A slow usage read
never delays key handling.

### `src/supervisor/` modules

| File | Purpose |
|------|---------|
| `src/supervisor/mod.rs` | Module root declaring the submodules below. The coordinated launch itself (`commands::supervisor::supervisor`) lives in `src/commands/supervisor.rs`. |
| `src/supervisor/approval_gate.rs` | The shared live-prompt gate (`live_prompt_in_tail`) and the escalation dedup key. |
| `src/supervisor/branch_refresh.rs` | Pure precondition check for the opt-in post-merge branch refresh (`[drive] branch_refresh`): a branch is rebased only when every gate passes. The drive loop resolves the inputs. |
| `src/supervisor/claim.rs` | Exclusive per-pane keystroke claim. Every sender — the drive loop's nudge and buffered-input recovery, the bundled `sweep.sh approve` in its own process, and `sweep.sh tell` through the hidden `git paw __send` — atomically creates `<repo>/.git-paw/tmp/approve-pane-<N>.claim` before sending a keystroke, so two can never both type into one pane. Non-blocking (a held pane is skipped, not waited on), released by RAII, and stealable once untouched past a 10s TTL so a hard-killed sender cannot wedge a pane. |
| `src/supervisor/drive.rs` | The `--unattended` drive loop, run in-process by the binary's entry layer once `commands::supervisor::supervisor` returns (or reports an existing session) and the drive-loop binding is taken: ~15 s sweeps of every coding-agent pane, non-blocking escalation of every live permission prompt as a broker review item (nothing is typed for it), buffered-input recovery, the optional correction loop and branch refresh, completion detection, and the exit summary. It sends no approval keystroke. |
| `src/supervisor/drive/decide.rs` | The drive loop's functional core. The loop runs observe → decide → apply: the shell in `drive.rs` observes (surfaces and their owners through the terminal port, screen captures, `/status`, new broker messages by cursor, merge states from git, the clock) and passes those facts to the pure decisions here — `decide_prompt`, `decide_message`, `decide_nudge` with `decide_reengaged` and `decide_recovery_step`, and `summarize`. Each returns the next state and an ordered list of `DriveEffect`s (record a manual decision, publish an escalation, record a learning, submit buffered input, re-engage a worker, refresh branches, record an exhausted branch, note a judgment call; there is no approval effect). The shell applies each effect in order through the existing ports and appends it, with its `EffectOutcome`, to an in-memory effect log: `drive_loop_logged` returns `DriveRun { summary, effect_log }` and `drive_loop` returns only the summary. No decision reads a port, the clock, git or the broker. |
| `src/supervisor/drive/budget.rs` | The budget guardrail: `BudgetGuard` compares attributed usage (workers plus the headless orchestrator invocations the loop started) against `[drive] budget_max_tokens` / `budget_max_cost`, read through the `UsageReader` port, with a `UsageLedger` that never subtracts spend already seen. |
| `src/supervisor/keys.rs` | The `KeyDispatcher` seam (`&self`), implemented by every terminal backend (`src/terminal/`) and used directly — no adapter — by the drive loop's nudge and input-recovery paths and by `__send`. |
| `src/supervisor/loop_binding.rs` | The drive-loop binding: a refreshed lease file (`.git-paw/tmp/drive-loop.binding`) that keeps at most one drive loop on a session instance, so a re-attach never runs a second loop beside a live one. |
| `src/supervisor/manual_approvals.rs` | Records each prompt the drive loop escalates for a human decision to `.git-paw/sessions/<session>.manual-approvals.jsonl`, aggregates the log, and suggests which of the agent CLI's own allowlists could absorb the pattern for `git paw approvals`. Each line is written through `manual_approvals/wire.rs` with a `schema_version`; lines from a newer schema are skipped with one notice. |
| `src/supervisor/permission_prompt.rs` | All permission-prompt detection over a screen read through the terminal port: the approval-marker scan, the live-prompt gate and its anchoring windows, input-box and rule-line parsing, and extraction of the prompted command slice or file-operation target path. Reports what is on screen; decides nothing about the command. Every detector is a pure function of `(captured text, &CompiledPromptProfile)` — e.g. `is_live_prompt(capture, profile)`, `extract_command_slice(capture, profile)` — taking the profile of the CLI on the surface it reads, so a recorded capture replays through it with no terminal or broker. |
| `src/supervisor/screen.rs` | Pure readers `__send` consults before it presses a key: whether a selection menu shows (the profile's `menu_cursor_glyphs` / `menu_footer_markers`) and whether the input box's text is drawn dim (a prompt suggestion, not typed text). |

### Per-surface prompt-shape profiles

Every prompt-shape decision reads the profile of the CLI on the surface it
inspects. `CliProfile::compiled_prompt_profile` resolves a CLI's
`CompiledPromptProfile` (the `[clis.<name>].prompt_profile` override over the
family's profile, with its pattern fields compiled once; config load rejects
an invalid pattern first). The drive loop keeps an `AgentProfiles` map —
agent id → profile and settle delay — built at loop start from each roster
entry's launch-recorded CLI (`AgentPane::cli`, from the session state) and
extended when the roster adds an agent; an agent with no recorded CLI
resolves the `generic` family. The broker's agent-published `cli` is display
only. The embedded default is read only by this resolution, never by a
detector (guarded in `tests/source_audit.rs`). The launch gate's first-run
dialogs come from the CLI's provider (`CliProfile::dialog_markers`), compiled
and never profile-sourced.

### Support rows and `read_surface`

Each roster entry carries a `SupportRow` (`src/agent_cli/support.rs`): the
CLI version and date it was verified against, and a status per lifecycle step
(`verified`, `gap` with a note, or `unverified`). The tier is derived from the
statuses by `derive_tier`, never stored. `src/surface_reading.rs` holds
`read_surface`, a pure function that runs every screen detector — readiness,
start-up dialogs, approval marker, live prompt, option 1, mode, mid-response,
buffered input, stuck shape, CLI unavailable — over one capture under a CLI's
profile. The conformance suite (`tests/cli_conformance.rs`) replays committed
captures under `tests/fixtures/clis/` through it, and through `sweep.sh` for
the cases the helper also reads, so a CLI release that changes a screen fails
offline. `src/live_cli.rs` is `doctor --live --cli`: it launches a named CLI
at `manual` on a private tmux server and reports the lifecycle checks.

### `src/specs/` modules

| File | Purpose |
|------|---------|
| `src/specs/mod.rs` | Public surface (`SpecBackend` trait, `SpecBackendKind`, `SpecEntry`) and the dispatch entry point (`scan_specs` / `scan_specs_with_override`). `resolve_specs_config` parses the `--specs-format` override or the `[specs] type` config — the only two sources (no filesystem auto-detection) — into a `SpecBackendKind` and a directory, once. |
| `src/specs/resolve.rs` | Resolves `--specs NAME[,NAME...]` against the scanned entries: exact id match, then Spec Kit feature-name and numeric-prefix matches; an unknown or ambiguous name fails the whole resolution. |
| `src/specs/openspec.rs` | OpenSpec backend: scans `<dir>/<change>/tasks.md` directories, skips `<dir>/archive/`. |
| `src/specs/markdown.rs` | Markdown backend: scans flat `.md` files with YAML frontmatter; only `paw_status: pending` is picked up. |
| `src/specs/speckit.rs` | Spec Kit backend: scans `specs/<feature>/` (legacy `.specify/specs/` when only it exists), decomposes the current phase into `[P]`-task worktrees plus one consolidated `phase/…` worktree; probes `<dir>/../memory/constitution.md`, then `<dir>/../.specify/memory/constitution.md`, for the governance auto-wire. |
| `src/specs/superpowers.rs` | Superpowers backend: scans `docs/superpowers/plans/*.md` plan files; each plan with incomplete steps becomes one entry (one worktree), never fanned out per task. |
| `src/specs/backend_pin_tests.rs` | Test-only: pins every per-format output (task prompt, path doctrine, MCP spec payloads, task parsing, opsx gating, governance auto-wire) for one fixture spec of each format. |

**The spec backend Strategy.** `SpecBackendKind` is the closed identity of a
spec format: every `SpecEntry` carries it, and it parses from and renders to
the wire name used by `[specs] type`, `--specs-format` and the MCP `backend`
field. `SpecBackend` is the Strategy that carries everything a format decides:
its conventional directory, scanning, the path-doctrine sentence, the task
prompt, a spec's location (its directory or single file, and the files its
tasks and title are read from), the artifacts and task list the MCP server
serves, whether the opsx role-gating applies, and governance
discovery (Spec Kit's constitution). `SpecBackendKind::backend()` is the only
exhaustive match from a kind to its behaviour; skills, the launch, the MCP
server, config loading, `init` and `doctor` all ask the kind for its backend
instead of matching on it or comparing strings, and
`tests/source_audit.rs` enforces that.

### `src/mcp/` modules

The MCP subsystem follows a strict one-way dependency direction — `query` knows
nothing about MCP, `tools` knows about MCP and `query`, and `server` only wires
`tools` onto a transport — so a future HTTP transport stays additive.

| File | Purpose |
|------|---------|
| `src/mcp/mod.rs` | Entry point: `cmd_mcp()`, `RepoContext`, and repository resolution (`--repo` wins, else nearest `.git` ancestor). `RepoContext` also records whether the server runs in the main working tree (a root session, decided once with `RepoLayout::is_linked_worktree`) and, for a root session only, the session's authority credential (redacted from `Debug`), plus the startup-resolved `allow_repo_writes` consent. |
| `src/mcp/server.rs` | stdio transport setup, tool-registry wiring, and process lifecycle (exits when stdin closes). The lifecycle and verdict routers are merged only for a root session; `call_tool` answers a worktree's by-name call to a root-only tool with an error naming the restriction. The spec-authoring write router is merged only when `repo_write_access` passes, and a by-name call otherwise gets the refusal (the switch, or the worktree restriction). |
| `src/mcp/repo_write.rs` | The repository-write gate (`repo_write_access`, a pure decision over root session × `allow_repo_writes`) and write confinement: lexical checks on `change`/`path`, canonical checks that the spec directory lies inside the repository (not the root, `.git` or `.git-paw`), per-component symlink checks against the change directory, temp file + rename. |
| `src/mcp/logging.rs` | Minimal in-tree logger (no tracing dependency) — diagnostics to stderr at a `RUST_LOG`-controlled level (default `warn`) and, with `--log-file`, tee'd to a file; stdout stays reserved for the JSON-RPC stream. |
| `src/mcp/query/*` | Data-layer reads (no MCP types): `conflicts.rs`, `docs.rs`, `events.rs`, `git.rs`, `governance.rs`, `intents.rs`, `learnings.rs`, `session.rs`, `source.rs`, `specs.rs`, plus `mod.rs`. Built from broker HTTP state, files on disk, and git output. `events.rs` is the cursor read behind `wait_for_events`: it long-polls `/log` and returns the new entries, the new cursor, the broker epoch, and the wave. |
| `src/mcp/tools/*` | MCP tool surfaces (one file per category): `coordination.rs`, `docs.rs`, `git.rs`, `governance.rs`, `project.rs`, `publish.rs`, `session.rs`, `source.rs`, `spec_authoring.rs`, plus `mod.rs`. Each read tool maps a `query` reader onto an MCP tool definition. `publish.rs` holds the publish tools: `publish_status`, `publish_artifact`, `publish_blocked`, and `publish_question`, built with the `src/broker/publish.rs` helpers, with the publishing id derived from the session (a worktree's branch, or `orchestrator` in the main working tree; no tool accepts one), plus the root-only `publish_verified` / `publish_feedback`, which attach the session credential read from the receipt at call time. `session.rs` adds the root-only lifecycle tools (`start_session`, `pause_session`, `stop_session`, `purge_session`), each an in-process call into `git_paw::commands` with a capturing output sink — never prompting, never attaching, never running the drive loop. `spec_authoring.rs` adds the gated `create_spec` / `write_spec_artifact` and the read-only `validate_spec`, thin adapters over the pure scaffold and structural check in `src/specs/openspec.rs`. |

### `src/coordination/` modules

| File | Purpose |
|------|---------|
| `src/coordination/mod.rs` | Public surface for the user→agent coordination helpers. |
| `src/coordination/inventory.rs` | Agent inventory + target-validation helpers (unknown-target rejection) shared by the orchestrator routing commands. |
| `src/coordination/tell.rs` | Pure logic behind the `/tell` orchestrator command — argument parsing and delivery-mode selection. The send itself (`sweep.sh tell` or a broker publish) is driven by the orchestrator skill. |

## Domain value objects

`src/domain.rs` holds the types that carry identifiers git-paw builds from user-influenced
input. Each is built once, at a named constructor, so downstream code never re-derives or
re-sanitizes a raw string.

| Type | Built by | Feeds |
|------|----------|-------|
| `BranchName` | `BranchName::new(branch)`; `BranchName::from_log_file_stem(stem)` | every branch-derived name below |
| `AgentId` | `BranchName::agent_id()`, `AgentId::root()`, `AgentId::from_wire(id)` | broker `agent_id`, boot blocks, skills, MCP publish identity |
| `BranchSlug` | `BranchName::worktree_slug()` | `.git-paw/worktrees/<slug>/` |
| log file stem (`String`) | `BranchName::log_file_stem()` | `.git-paw/logs/<record>/<stem>.cast` (`.log` in older records), read back by `replay --raw` and `--cast` |
| `SessionName` | `SessionName::from_project(project)`; `SessionName::from_recorded(name)` for a name read back from a session file | the tmux session name and the session file stem |
| `WorktreePath` | `WorktreePath::new(path)` | the worktree directory |

The three branch derivations differ on purpose, and each output is persisted or on the
wire. For `feat/Auth#2`:

- `agent_id()` gives `feat-auth-2`: lowercase, every character outside `[a-z0-9]` becomes
  `-`, runs collapse, ends trim, nothing left gives `agent-unnamed`, a single word gets an
  `agent-` prefix.
- `worktree_slug()` gives `feat-Auth2`: `/` becomes `-`, `[A-Za-z0-9._-]` is kept, anything
  else is dropped.
- `log_file_stem()` gives `feat--Auth#2`: `/` becomes `--`, and `from_log_file_stem` reverses
  it.

The older free functions (`broker::messages::slugify_branch`,
`logging::sanitize_branch_for_filename` / `unsanitize_branch_from_filename`,
`git::branch_slug`) delegate to `BranchName`. The bundled helpers' one shell copy of the
agent-id rule, `_paw_common.sh`'s `slugify`, is pinned to `BranchName::agent_id` by
`tests/slugify_parity.rs`.

These types are also what crosses a boundary. The terminal backend port, the session store
(`Session.session_name`, `WorktreeEntry.worktree_path`), the command entry points and the
broker publish identity take `SessionName`, `AgentId` and `WorktreePath`. They are turned back
into strings and paths only at a seam: tmux argv in the adapter (`src/tmux/`,
`src/terminal/tmux.rs`), filesystem path joins, the session-file wire DTOs, and output structs.
The session file keeps the same bytes: the wire types in `src/session/wire.rs` hold plain
strings and paths, and decoding wraps the recorded name with `SessionName::from_recorded`
(the constructor for any recorded or operator-supplied name, such as `--session`),
verbatim, so a session recorded before project-name sanitisation (`paw-my.app`) still
recovers under its own name.

## Start Flow

The `start` command is the primary flow. `main.rs` resolves the start mode and
dispatches it to one of three use cases in `git_paw::commands`: `supervisor::supervisor` when coordinated mode
resolves on (`--coordinated` or `--unattended`, else `default_mode`, else bare
on `--dry-run`, else the prompt "Start in coordinated mode?"; `--bare`
always wins), `start::start_with_specs` for a spec-driven launch
(`--from-all-specs` / `--specs`) in bare mode, and `start::start`
otherwise. All three run the same existing-session check first, and all three
return a `LaunchOutcome` instead of touching the terminal — `main.rs` attaches,
reattaches or refuses, or runs the unattended drive loop from it. Here's what
`start::start` does step by step:

```
git paw start
     │
     ▼
┌─ Validate git repo ──────────────────────────────────────┐
│  git::validate_repo() → repo root path                   │
└──────────────────────────────────────────────────────────┘
     │
     ▼
┌─ Check for existing session ─────────────────────────────┐
│                                                          │
│  Active, tmux session gone?  ──yes──► Recover on the     │
│         │ no                           recorded          │
│         │                              worktrees         │
│  Paused + tmux alive?        ──yes──► Restart broker,    │
│         │ no                           reattach          │
│  Active + tmux alive?        ──yes──► Reattach           │
│         │ no                                             │
│  Stopped session?            ──yes──► Recover            │
│         │ no                                             │
│  No session                  ──────► Fresh start         │
└──────────────────────────────────────────────────────────┘
     │
     ▼ (fresh start)
┌─ Load config ────────────────────────────────────────────┐
│  config::load_config() → merged PawConfig                │
│  (default_mode = "coordinated" → supervisor())           │
└──────────────────────────────────────────────────────────┘
     │
     ▼
┌─ Detect CLIs ────────────────────────────────────────────┐
│  detect::detect_clis() → Vec<CliInfo>                    │
│  (auto-detected + custom, deduplicated)                  │
└──────────────────────────────────────────────────────────┘
     │
     ▼
┌─ Interactive selection ──────────────────────────────────┐
│  interactive::run_selection()                            │
│  → Vec<(branch, cli)> mappings                           │
│  (skipped if --cli + --branches provided)                │
└──────────────────────────────────────────────────────────┘
     │
     ▼
┌─ Create worktrees ───────────────────────────────────────┐
│  git::create_worktree() for each branch                  │
│  → .git-paw/worktrees/<slug>/   (child placement)        │
│    or ../<project>-<slug>/       (sibling placement)     │
│  worktree_provision::provision_worktree()                │
│  → env-file copies, port slot, on_create hook            │
└──────────────────────────────────────────────────────────┘
     │
     ▼
┌─ Build tmux session ─────────────────────────────────────┐
│  TmuxSessionBuilder::new(project)                        │
│    .session_name("paw-project")                          │
│    .mouse_mode(true)                                     │
│    .border_affordances(true)                             │
│    .add_pane(PaneSpec { branch, worktree,                │
│                         cli_command }) × N               │
│    .build() → TmuxSession with command sequence          │
└──────────────────────────────────────────────────────────┘
     │
     ▼
┌─ Pane layout by mode ────────────────────────────────────┐
│  dashboard    → Pane 0 = `git paw __dashboard`           │
│  (broker on and                                          │
│   [dashboard] enabled                                    │
│   or --dashboard)                                        │
│                 Pane 1..N = per-agent CLIs               │
│  no dashboard → Pane 0..N-1 = per-agent CLIs             │
│                 (also when the broker runs)              │
│                                                          │
│  Coordinated mode builds it with                         │
│  tmux::build_supervisor_session; the orchestrator runs   │
│  outside the session. With the broker on, the tmux       │
│  session environment carries GIT_PAW_BROKER_URL into     │
│  every pane, and a dashboard pane is a client of the     │
│  broker host started next.                               │
└──────────────────────────────────────────────────────────┘
     │
     ▼
┌─ Start the broker host (broker on) ──────────────────────┐
│  helpers::start_broker_host()                            │
│  → detached window `broker` (outside window 0's grid)    │
│    running `git paw __broker --session <name>            │
│                              --log-path <log>`           │
│  → wait ≤10s for GET /status (git_paw + repo_root);      │
│    a host that exits or never answers fails the launch   │
│    naming the port, before any receipt is saved          │
│  helpers::register_agents_with_host()                    │
│  → POST /watch per agent (agent id, worktree, CLI,       │
│    spec id)                                              │
└──────────────────────────────────────────────────────────┘
     │
     ▼
┌─ Save session state ─────────────────────────────────────┐
│  SessionStore::create() → locked atomic JSON write       │
│  + per-repo discovery file, under the same lock          │
└──────────────────────────────────────────────────────────┘
     │
     ▼
┌─ Attach (entry layer, from LaunchOutcome::Attach) ───────┐
│  attach_or_print_hint() → user enters tmux session       │
│  (prints an attach hint when stdin is not a TTY)         │
└──────────────────────────────────────────────────────────┘
```

### Per-repo session discovery file

Alongside the global receipt under `~/.local/share/git-paw/sessions/`, `git paw
start` writes a **per-repo** discovery file at
`<repo>/.git-paw/sessions/<session>.json`. This is the surface the bundled
`sweep.sh` orchestrator helper reads to find the active session and its agent
roster from inside the repo (without reaching into the XDG state dir). `git paw
add` / `remove` rewrite it with the updated roster; `purge` removes it.

**Every path that creates or rebuilds the session's panes (re)writes it**, not
just the first launch — the bare launch, the spec-driven launch with or
without coordinated mode, the coordinated launch, **recovery of a stopped
session**, and **restart of a paused session**. The last two matter because
they change the layout: recovery rebuilds every pane from the saved receipt,
and a resume of a session with a dashboard splits a fresh dashboard pane into
the live session at whatever index tmux assigns when the old one is gone. A file left by the original launch would then record pane
indices that no longer describe the session. Recovery rewrites it from the
offsets of the layout it just rebuilt; the resume path reads each agent's pane
index back from the running session (`list-panes` matched on
`pane_current_path`) rather than assuming the launch-time offsets.

Its shape — stable for sweep.sh and forward-compatible (consumers ignore
unknown keys):

```json
{
  "session_name": "paw-myproject",
  "agents": [
    {
      "branch_id": "feat-add-auth",
      "worktree_path": "/abs/path/to/myproject/.git-paw/worktrees/feat-add-auth",
      "cli": "claude",
      "pane_index": 1
    }
  ]
}
```

`branch_id` is the broker agent id (slugified branch); `pane_index` is the
agent's tmux pane within the session window. When the file is absent (e.g. a
orchestrator attached to a pre-existing `paw-*` session), `sweep.sh` falls back to
resolving the session name from `$TMUX` / `tmux display-message -p '#S'`, so the
file never needs to be hand-authored.

The `agents` roster lists coding agents only. No `orchestrator` entry is
written: the orchestrator runs outside the session, so no pane is its own. A
file written by an earlier release may still carry one; it deserializes with
`#[serde(default)]`, so such a file loads unchanged, and `sweep.sh` — which
reads `agents` and `session_name` by name — ignores it.

## Broker Architecture

When `[broker] enabled = true`, the broker runs in its own process, `git paw __broker`, in a detached service surface of the session — on tmux, a window named `broker`, outside window 0's pane grid, so pane indices are untouched. The launcher hands it the session name and the per-session log path on argv (a fresh launch saves its receipt only after the panes exist); when a saved receipt with that name exists (recovery, restart from pause) the host seeds its watch targets, the agent → spec mapping, and the broker port and bind from it. On a fresh launch the agents arrive through `POST /watch` instead, each with its spec id. The dashboard pane runs `git paw __dashboard`, a thin client that polls the host over HTTP; closing it never affects the broker.

```
Broker host process (git paw __broker, window `broker`):
├── tokio runtime (background threads)
│   ├── axum HTTP server on 127.0.0.1:<port> (pinned, or per repository in 9120–9919)
│   │   ├── POST /publish
│   │   ├── POST /watch   (register a worktree as a live watch target,
│   │   │                  optionally with the agent's spec id)
│   │   ├── DELETE /watch (withdraw a worktree: stop its watcher, drop its agent
│   │   │                  from the conflict detector; authority credential required)
│   │   ├── GET /messages/:agent_id?since=N
│   │   ├── GET /status
│   │   └── GET /log?since=N[&wait=S]   (full message log, cursor-paged and
│   │       long-pollable; read by the dashboard, the drive loop and the MCP server)
│   ├── Worktree watchers (src/broker/watcher.rs), one task per worktree
│   │   └── `git --no-optional-locks status --porcelain` + `rev-parse HEAD` every
│   │       2s (never taking index.lock); publishes agent.status on change, but
│   │       not mid rebase / merge / cherry-pick / revert; marks wave progress on
│   │       a moved branch tip; stops on DELETE /watch or a vanished worktree
│   └── Conflict detector (src/broker/conflict.rs), coordinated mode only
│       └── Forward / in-flight / ownership shapes
├── Log flush thread (std::thread, 5s interval)
│   └── Appends new messages to <session_name>.broker.log
├── Learnings flush thread (std::thread; opt-in via [drive.learnings] enabled = true)
│   └── Flushes the aggregator (src/broker/learnings.rs), fed on every publish,
│       to .git-paw/session-learnings.md (default every 60s, plus once at shutdown)
└── Main thread
    └── waits for SIGHUP, reparent-to-init, or its terminal hanging up

Dashboard pane process (git paw __dashboard, pane 0; only when the session has a dashboard):
└── ratatui dashboard (800ms idle tick; a keystroke wakes it immediately)
    ├── each tick: GET /status + GET /log?since=<cursor> through BrokerClient
    └── usage reader thread: the status --json usage query every 10s
```

**Verdict authority.** `POST /publish` refuses a verdict — any `agent.verified`, and any `agent.feedback` whose `from` is the root identity `orchestrator` (or its deprecated spelling `supervisor`) — — and `DELETE /watch`, which withdraws an agent from the conflict detector — unless the request's `X-Paw-Authority` header matches the session's authority credential (constant-time compare; `403 {"error":"authority required"}`, no state change). The launcher mints the credential, persists it in the user-data `Session` (`0600`) with the receipt, and hands it to the host through a one-shot `0600` file in the sessions directory (never argv or env); the host reads it from there, else from the saved `Session`, and back-fills one only for a session saved before the credential existed. `BrokerState` holds it as an `Option` — `None` accepts no verdict. In-process publishers (conflict detector, role guard) are not gated; root-side HTTP publishers (the drive loop, `sweep.sh` verdict verbs via `git paw __authority`) attach the header. See [Security Posture](user-guide/security-posture.md#broker-verdict-authority).

The host renders nothing and needs no `$TMUX`. It exits — dropping `BrokerHandle`, so the final broker-log flush and the learnings flush run — on `SIGHUP` (tmux kills its window on `pause` and every window on `stop`), on reparent-to-init (`getppid() == 1`, Unix only), or when a terminal it was given hangs up. It ignores `SIGINT`, sends no keystrokes to any surface, and a bind or probe failure exits non-zero with a diagnostic naming the port rather than retrying.

The dashboard's render loop is bound to the session's lifecycle the same way: a single exit gate checked every iteration (on all paths, including the degraded branch) terminates it on reparent-to-init or when the controlling terminal is gone (a poll error or a failed terminal write — catching reparent-to-a-lingering-shell). An unreachable broker is never an exit condition: the dashboard keeps its broker-log rows, keeps refreshing usage, shows "broker unreachable" in its status line, and reconnects on its own. See the [Dashboard chapter](user-guide/dashboard.md#lifecycle-and-exit-conditions) for the user-facing description.

### Broker state

The broker state is an `Arc<BrokerState>` defined in `src/broker/mod.rs`: an
`RwLock` around the agent records, inboxes, and message log, plus a
lock-free `AtomicU64` sequence counter. Lock guards are never held across an
`.await` (the `clippy::await_holding_lock` lint is set to deny). The state is
shared between the axum server handlers, the watchers, the conflict detector,
and the learnings aggregator, all inside the broker host. The server
validates incoming messages (`src/broker/server.rs`) and hands them to
`src/broker/delivery.rs`, which sequences, logs, and routes them; the dashboard
reads `GET /status` and new log entries each tick.

The log flush thread periodically appends new messages to the session's broker
log in the session-state directory
(`~/.local/share/git-paw/sessions/<session_name>.broker.log`, recorded as
`broker_log_path` in the session file — one log per session, so two
repositories never write to or purge the same file), one human-readable line
per message
(`[seq] <unix-seconds> [agent_id] <summary>`). This runs on a plain
`std::thread` to avoid contention with the tokio runtime.

### Environment injection

When the broker is enabled, git-paw sets `GIT_PAW_BROKER_URL=http://<bind>:<port>` (the port it bound: pinned, or the per-repository default) in the tmux environment for the session when it builds it. Each agent pane inherits this variable and can use it to communicate with the broker.

## Coordinated Mode Layout

When `--coordinated` is active (or `default_mode = "coordinated"`), the tmux
session is laid out as a row-major agent grid, below the dashboard's
full-width top row when the session has a dashboard. No pane runs an
orchestrator CLI. With a dashboard:

```
┌─────────────────────────────────────────────────────┐
│  pane 0: dashboard                                  │
├──┬──┬──┬──┬──┬──────────────────────────────────────┤
│ 1│ 2│ 3│ 4│ 5│  agent grid (row 1)                  │
├──┴──┴──┴──┴──┤                                      │
│ 6│..│..│..│ N│  agent grid (row 2..M)               │
└──┴──┴──┴──┴──┴──────────────────────────────────────┘
```

Without a dashboard (the default, also when the broker runs) there is no top
row: the agents start at pane 0 and the grid uses the whole window.

```
┌──┬──┬──┬──┬──┬──────────────────────────────────────┐
│ 0│ 1│ 2│ 3│ 4│  agent grid (row 1)                  │
├──┴──┴──┴──┴──┤                                      │
│ 5│..│..│..│ N│  agent grid (row 2..M)               │
└──┴──┴──┴──┴──┴──────────────────────────────────────┘
```

With a dashboard, pane 0 hosts it and pane indices 1 onwards host one CLI per
agent; without one, pane 0 onwards do. The dashboard needs the broker and is
opt-in (`[dashboard] enabled = true` or `git paw start --dashboard`). The
broker host never takes a grid pane: it runs in the detached `broker` window.
The **orchestrator runs outside the tmux session** — the operator's own
agent session, pointed at the repo-root sidecar `.git-paw/AGENTS.local.md` that
the launch writes and names. It drives the run through the broker, the bundled
helpers (`.git-paw/skills/orchestrator/scripts/sweep.sh`, `broker.sh`) or the MCP server;
`git paw status` shows each agent's broker-reported state, and the dashboard,
when present, shows usage and the broker log.

A live session saved by an earlier release (orchestrator CLI at pane 0,
dashboard at pane 1, agents from 2) keeps resolving until it ends: every
consumer derives the first agent pane from the recorded `dashboard_pane`
(`n` → agents from `n + 1`), and neither of that session's first two panes is
ever treated as a coding agent. Recovering such a session rebuilds the layout
above.

### One layout for every session

There is a single pane layout. Bare `start`, spec-driven `start` and
coordinated-mode `start` — and the recovery of any of them — all build the grid
above through one routine, so the geometry never depends on how the session
was launched. Without a dashboard (not enabled, or no broker) the agent rows
start at pane 0 and share the full window height instead of the 50% the
dashboard row leaves.

A session keeps the dashboard it was built with. It records `dashboard_pane`
only when its launch created a dashboard pane, alongside its layout, and
recovery and restart from pause rebuild exactly what it recorded: a session
started without a dashboard never gains one, and one started with a
dashboard gets it back, whatever the current `[dashboard] enabled` or
`--dashboard` would select. A session saved before the layout record existed
is treated as having a dashboard when it recorded a broker.

This is why `git paw add` and `git paw remove` work on every session. The grid
is laid out by explicit `split-window` + `resize-pane` calls with predictable,
stable pane indices, which is what lets it be re-tiled incrementally for a new
agent count. Bare sessions were previously laid out with tmux's whole-window
`select-layout tiled` / `main-horizontal` layouts, which cannot be extended in
place; those layouts are no longer used for coding agents anywhere.

Each session records the layout it was built with (`Session.layout`), so a
live session started by an earlier binary — which recorded none, and for a
bare session therefore was tiled — is refused by `add` / `remove` rather than
re-tiled under the user. Recovery rebuilds such a session as a grid and
records it.

### Row-height proportions

With a dashboard, the top row is always half the session height — the
dashboard spans its full width — and the agent rows share the remaining 50%
evenly, each taking `50 / agent_rows` percent. This is a fixed rule rather
than a per-agent-count table: adding agents shrinks the agent rows, never the
top row. Without a dashboard the agent rows share the full height, each
taking `100 / agent_rows` percent.

| Agent rows | Top row | Each agent row |
|------------|---------|----------------|
| 1 | 50% | 50% |
| 2 | 50% | 25% |
| 3 | 50% | 16.7% |
| 4 | 50% | 12.5% |
| 5 | 50% | 10% |

### Pane order

Every agent's pane index is its row-major position: agent *i* is pane
`first_agent + i`. That holds because every split targets the session's
**last** pane, and tmux places a split's new pane right after its target in
the pane list: a sibling in the current row is `split-window -h` off the
previous pane, and a new row is a full-width `split-window -v -f` off the
previous pane, so the row spans the window below the rows above it. Splitting
a new row off the previous row's *first* pane instead would put the new pane
mid-list and shift every later pane by one, so each launch command and prompt
typed by index would land in the wrong agent's pane. `git paw add` uses the
same two splits, so an added agent takes the next index without renumbering
any existing pane.

### Equal-width agent columns

Agent panes are spliced into a row by successive `tmux split-window -h`. At
launch each split is sized in columns of the 480-column launch canvas so the
split pane keeps one share of the row (a plain split halves the pane, which
would render a 3-agent row 50/25/25 and leave no room past about nine panes);
`git paw add` halves the row's last pane once. Neither leaves the row exactly
even, and attaching a terminal rescales it. `select-layout tiled` is deliberately **not** used for the whole
window because it would scramble the predictable pane-index ordering the rest
of the system relies on. Instead, after the panes for a row exist, git-paw
rebalances that row to equal width: `tmux::rebalance_agent_rows` queries the
live window width and issues `tmux resize-pane -x <cols>` so each pane in the
row gets an equal column share (the last pane absorbs the rounding remainder),
leaving the row equal-width within a one-column tolerance. The rebalance runs
on every path that changes the grid — `git paw start` (bare, spec-driven and
coordinated, and the recovery of each), `git paw add`, and `git paw remove` —
so an incrementally-built grid matches a start-time grid of
the same agent count. It never touches the full-width dashboard row nor the
per-row vertical heights. Each row's share is computed from the row's full
width — never from the pane a split just cut — and the division's
remainder is spread one column per pane, so any sequence of `add` and
`remove` leaves every row equal-width within one column. No agent row exceeds
the session's `agents_per_row` panes, bounding the smallest equal-width target
to `100 / agents_per_row` percent of the window.

### Grid settings

The grid's two numbers are `GridSettings { max_agents, agents_per_row }`,
resolved once per launch: `max_agents` from `git paw start --max-agents`, else
`[layout] max_agents`, else 25; `agents_per_row` from `[layout]
agents_per_row`, else 5. The launch records them on the session (`grid`, an
additive field), and `add`, `remove` and recovery read the recorded values —
a session saved without them uses the defaults that built it — so a session
keeps its grid whatever the config says later. The launching command checks
the cap before any worktree exists; the tmux builders never do, which lets
recovery rebuild a session past a since-lowered cap. `src/surface.rs` and the rebalance in `src/tmux/layout.rs`
are the source of truth.

### Launch-readiness gate

Before injecting an agent's boot block (the initial prompt, paste-handling
notes, and the task prose; the spec format's workflow entry point follows
later, as its own message once the pane is idle) into a pane, git-paw verifies the pane's CLI
has actually reached an interactive state rather than relying on a fixed
wall-clock sleep. `tmux::gate_pane_for_injection` polls the pane with
`tmux capture-pane` for a CLI-readiness marker; only once the marker appears is
the boot block injected. If the readiness budget elapses while the pane is
still a bare shell (the CLI never started), git-paw relaunches the CLI command
into that pane and polls again, up to a small relaunch budget, before falling
back to injection. The gate is conservative: an unrecognised CLI whose UI
matches no known marker simply falls back to injecting after the budget, so
launch behaviour is never worse than the previous fixed-sleep launch. This
prevents the multi-line boot block from being typed into a bare shell, where
it would be interpreted line-by-line as failing commands. The same gate also
recognises a first-run trust/bypass acceptance dialog and fails the launch
loudly rather than risk a blind `Enter` accepting it. Before readiness markers
it checks two more provider-declared kinds: a *notice* (a post-update banner),
dismissed with its declared key at most once per attempt — the only place
git-paw sends `Escape`, which interrupts a running turn in some CLIs — and a
*blocking* dialog (a usage limit), never answered: the launch fails quoting
the line the CLI drew. The gate guards every
pane that receives an injected prompt: bare `git paw start` (with the broker
enabled), a spec-driven launch (`--specs` / `--from-all-specs`, with or
without `--coordinated`), and `git paw add`. Session recovery and a
broker-less bare launch spawn panes without ever calling the gate — harmless,
since neither path injects anything into them.

## Bare Mode Layout

When coordinated mode is off (bare mode), the layout is the same agent grid.
With the broker on and the dashboard enabled, the dashboard occupies pane 0 as
the full-width top row and the agent CLIs occupy panes 1 onwards:

```
┌───────────────────────────────────────────────────────┐
│  pane 0: dashboard                                    │
├──┬──┬──┬──┬──┬────────────────────────────────────────┤
│ 1│ 2│ 3│ 4│ 5│  agent grid (row 1)                   │
├──┴──┴──┴──┴──┤                                       │
│ 6│..│..│..│ N│  agent grid (row 2..M)                │
└──┴──┴──┴──┴──┴───────────────────────────────────────┘
```

Without a dashboard (not enabled, or the broker is off), every pane from 0 is
an agent CLI and the grid uses the whole window.

## Worktree Lifecycle

Git worktrees are the foundation of git-paw's parallel workflow.

### Creation

Where a worktree goes is set by `worktree_placement` in the config
(`git::worktree_path_for`). `git paw init` writes `worktree_placement = "child"`,
which nests worktrees inside the repo. For a project named `my-app` and
branches `feature/auth-flow` and `feat/api`:

```
my-app/                             ← main repo (current directory)
└── .git-paw/worktrees/
    ├── feature-auth-flow/          ← worktree (created by git-paw)
    └── feat-api/                   ← worktree (created by git-paw)
```

A child worktree is named by the branch slug: slashes become hyphens and
characters outside `[A-Za-z0-9._-]` are dropped.

A config with no `worktree_placement` key resolves to `"sibling"`, the earlier
layout, which creates worktrees beside the main repo directory:

```
my-app/                         ← main repo (current directory)
my-app-feature-auth-flow/       ← worktree (created by git-paw)
my-app-feat-api/                ← worktree (created by git-paw)
```

The sibling naming convention is `<project>-<sanitized-branch>`, where every
non-alphanumeric character becomes a hyphen.

### Lifecycle states

```
create_worktree()          stop              start (recover)
     │                      │                     │
     ▼                      ▼                     ▼
  [exists on disk]  →  [still on disk]  →  [reused as-is]
                                                  │
                                            purge │
                                                  ▼
                                          [removed from disk]
```

Key points:
- **Stop** preserves worktrees — uncommitted work survives
- **Recover** reuses existing worktrees — no data loss
- **Purge** removes worktrees — per worktree it removes the
  `[worktree.shared_deps]` cache links, runs the configured
  `[worktree.hooks] on_remove` command, then `git worktree remove --force`, then
  decides the branch's fate. There is no prune step. The branch is deleted only
  when git-paw created it **and** `git merge-base --is-ancestor
  refs/heads/<branch> refs/heads/<target>` succeeds for the default branch or
  for the branch recorded as the worktree's base; otherwise it is kept and
  printed with its tip SHA and a resume/discard hint. Each step is best-effort:
  a failure is reported as a `warning:` and never aborts the teardown.
- **Start** prunes stale worktree registrations (`git worktree prune`) before creating new worktrees

## Session State

Session state is persisted as JSON under `~/.local/share/git-paw/sessions/`
(`~/Library/Application Support/git-paw/sessions/` on macOS):

```json
{
  "schema_version": 1,
  "session_name": "paw-my-app",
  "repo_path": "/home/you/projects/my-app",
  "project_name": "my-app",
  "created_at": "2025-01-15T10:30:00Z",
  "status": "active",
  "worktrees": [
    {
      "branch": "feat/auth",
      "worktree_path": "/home/you/projects/my-app/.git-paw/worktrees/feat-auth",
      "cli": "claude",
      "branch_created": true
    },
    {
      "branch": "feat/api",
      "worktree_path": "/home/you/projects/my-app/.git-paw/worktrees/feat-api",
      "cli": "codex",
      "branch_created": false
    }
  ],
  "broker_port": 9119,
  "broker_bind": "127.0.0.1",
  "broker_log_path": "/home/you/.local/share/git-paw/sessions/paw-myproject.broker.log",
  "mode": "bare",
  "dashboard_pane": 0
}
```

`status` is `active`, `paused`, or `stopped`. `broker_port`, `broker_bind`,
and `broker_log_path` are present only when the broker is enabled.
`dashboard_pane` is present only when the launch created a dashboard pane;
recovery and restart from pause rebuild the dashboard from it, never from the
current config.
`orchestrator_invocations` lists each headless orchestrator invocation the
unattended drive loop started (`cli` and, when its CLI assigns one,
`cli_session_id`), so `git paw status --json` and the dashboard can attribute
its usage; it is omitted when empty. `git paw status` uses the bind and port to probe the broker, and
`git paw purge` uses `broker_log_path` to clean up that session's broker log. `mode` (`bare`
or `supervisor`, the coordinated spelling git-paw keeps writing until v1.0.0 so older releases can read the file; `coordinated` is read as the same) records the pane layout so recovery rebuilds the same shape.
`branch_created` records whether git-paw created the branch (rather than
reusing an existing one). A worktree entry can also carry `base_branch` (the
branch a git-paw-created branch started from, so teardown can tell an
already-merged branch from an unmerged one), `pending_boot_prompt`,
`runtime_slot`, `cli_session_id`, and `spec_id` (the id of the spec the agent
was launched from, absent for a bare `git paw start` or a `git paw add`
without `--from-spec`); each is omitted when unset.

`schema_version` is the file format's version, written first. A file without
it was written before the field existed and reads as version 1. The format
grows only additively within a version. When the session lookup finds a file
for the current repository that declares a newer version than this binary
supports, the command fails with an error naming the file and both versions
and asking you to upgrade git-paw. It does not report "no session", and
`git paw start` never overwrites that file. A newer file belonging to another
repository is skipped. The per-repo discovery file
(`.git-paw/sessions/<session>.json`) carries a `schema_version` too; `sweep.sh`
ignores it.

### Atomic writes

Session state is written atomically. Each write serializes to a temporary file
named for the writing process and call (`<name>.json.<pid>.<counter>.tmp`),
flushes it to disk, then renames it over `<name>.json`. A failed write removes
its temporary file. Two writers never share a temporary file, and a reader
always sees a complete session file. Temporary files are never read as
sessions.

### The session store and its lock

Every write to a session file goes through the session store
(`src/session/store.rs`, `SessionStore`): `create` for a new session, `update`
for a read-modify-write, and `delete` for purge. Each one runs under an
exclusive OS advisory lock on `<name>.lock` beside the session files.

- `update` loads the session after taking the lock, applies its change, and
  saves. It never saves a session loaded before the lock was taken, so two
  git-paw processes changing one session (say `add` appending a worktree while
  `pause` records its status) both keep their change.
- When an operation rewrites the per-repo discovery file, it does so inside the
  same `create` or `update`, after the session file and before the lock is
  released. The discovery file therefore always matches the session file.
- A writer that finds the lock held retries every 50 ms for up to 10 s. It
  then fails with an error naming the session and the lock file.
- Readers (`status`, `attach`, the drive loop, MCP) take no lock.
- The OS releases the lock when its holder exits, including on a crash, so no
  stale lock ever needs clearing by hand.

**Lock order.** An operation that needs both locks (`add`, `remove`) takes the
repository's add/remove lock first and the session lock second, never the
reverse. `add` and `remove` take the add/remove lock before they read the
session. A session lock is held only for the file write itself, never across
tmux calls, readiness waits, sleeps, or a drive-loop sweep — except the single
non-waiting liveness probe `git paw doctor --fix` makes under the lock before it
marks a session stopped or drops a worktree entry. This rules out
deadlock and keeps the 10 s wait theoretical in practice.

**Lock files persist by design.** Neither `delete` nor `purge` removes a lock
file. Unlinking a lock file while another process waits on it would let a third
process lock a fresh file, so two holders would exist at once. A lock file is
empty and costs nothing to keep.

### Effective status

The on-disk status may not reflect reality (e.g., tmux was killed externally). git-paw checks the actual tmux state:

| File status | tmux alive? | Effective status |
|-------------|-------------|-----------------|
| `active` | Yes | Active (reattach) |
| `active` | No (session gone) | Stale — `start` invalidates the receipt and launches fresh |
| `paused` | Yes | Paused (restart the broker, reattach) |
| `paused` | No | Stopped (recover) |
| `stopped` | N/A | Stopped (recover) |
| No file | N/A | No session |

For an `active` receipt, "alive" also requires at least one agent pane running
something other than a bare shell once the session is past a ~30-second launch
grace period; a session whose every agent CLI has exited is treated as Stopped
and recovered.

## Tmux Builder Pattern

The tmux module uses a builder pattern that accumulates operations as data structures rather than immediately executing shell commands. This enables:

- **Testability** — generate commands without executing them
- **Dry run** — render the plan (`command_strings()`) without side effects
- **Atomicity** — validate the full plan before running anything

```rust
TmuxSessionBuilder::new("my-app")
    .session_name(resolved_name)   // e.g. "paw-my-app"
    .mouse_mode(true)
    .border_affordances(true)
    .set_environment("GIT_PAW_BROKER_URL", &broker_url)
    .add_pane(PaneSpec { branch, worktree, cli_command })
    .add_pane(PaneSpec { ... })
    .build()?
    // → TmuxSession { name, commands: Vec<TmuxCommand> }
```

The built `TmuxSession` can be inspected (`command_strings()`) or executed
(`execute()`). Coordinated-mode sessions are assembled the same way by
`tmux::build_supervisor_session`; `git paw add` splices a pane in with
`build_add_agent_commands` and `git paw remove` retiles with
`build_remove_retile_commands` — all in `src/tmux/command.rs`.

### CLI-launch robustness

Coordinated-mode sessions and panes hot-added by `git paw add` are created with
shell auto-update prompts suppressed
(`new-session`/session env set `DISABLE_AUTO_UPDATE=true` and
`DISABLE_UPDATE_PROMPT=true`) so an interactive framework prompt (e.g.
oh-my-zsh's `Would you like to update? [Y/n]`) cannot fire as the pane's
shell reads its rc and swallow the first keystroke of the CLI-launch command.
As a second layer, those builders send a `C-u` line-clear immediately before
each CLI-launch command, so any stray pending input cannot corrupt it. Every
headless `new-session` canvas is sized (480×140) to tile a coordinated session
with several agents when no client is attached; a real terminal resizes the
session on attach.

## Error Strategy

All errors flow through `PawError` (defined with `thiserror`). Each variant carries an actionable message telling the user what went wrong and how to fix it. No panics in non-test code — all `Result` propagation.

Exit codes:
- **0** — success
- **1** — operational error, including `PawError::BudgetExhausted`, an
  unattended run abandoned on a budget cap (`error: Budget: …`)
- **2** — not attempted (`PawError::NotAttempted`): the user cancelled, or a
  check refused before anything changed, such as a spec-mode `start` whose
  specs have uncommitted changes
- **3** — `finish` refused the integration under its merge policy

## Configuration warnings

Loading configuration never prints. `config::load_config`,
`load_config_from`, `load_repo_config` and the file loader return a
`#[must_use]` `Loaded { config, warnings }`, where each `ConfigWarning` names
its file and carries the line to show: a migration note, a worktree-runtime
warning, or a deprecated key or table. The loader keeps no process-global
state, so two loads in one process each return the same warnings.

The command emits them through its output sink, once:
`CommandContext::config(out)` writes them on the load that reads the files,
and returns the cached config afterwards. A second load in the same command,
a background process (the broker host, the dashboard), an agent helper and
the MCP server call `Loaded::discard_warnings` instead, so dropping them is a
visible choice rather than a forgotten value. An in-process caller with a
`CaptureOutput` sink holds the warnings, and nothing reaches stderr.

## Struct-literal rule

A struct built by a literal at more than three sites outside its defining
module is built from a base outside it, so adding a field with a default
edits only the struct, its default and the code that reads the field:

- Most such structs implement `Default`, and every literal of them outside
  the module ends with `..Default::default()`.
- A struct that persists to disk or crosses the wire (`Session`,
  `WorktreeEntry`, the broker's status records), or that holds a value with
  no neutral default (a domain enum, a borrowed package), has a fixture
  builder in its module's `test_support`. Test literals end with
  `..test_support::<builder>()`; production literals stay exhaustive, so the
  compiler still flags a forgotten field where it matters.

`tests/struct_literal_audit.rs` enforces it. Its `COVERED` table lists the
structs (adding one is one line), it fails naming the file, line and struct
of an exhaustive literal outside the module, and it fails when a struct not
in the table crosses the threshold. `clippy::needless_update` is allowed, so a
literal that lists every field today keeps its base.
