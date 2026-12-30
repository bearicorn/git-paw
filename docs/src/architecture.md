# Architecture

git-paw is one Rust binary that lands branches, and from v0.25.0 runs batches of agent tasks.
It knows git, processes and its config file. Everything it knows about an agent CLI, a code
host, a multiplexer, a task source or a project's checks comes from the config, or from presets
that ship with git-paw as data and that the config can override.

This page describes the design v0.24.0 is built on. Parts marked v0.25.0 or later are planned
and not in this release. In the diagrams, a solid outline is v0.24.0, a dashed one v0.25.0 and
a dotted one v0.25.x or later; the blue outline marks the part the diagram is about, as its
legend says.

## The shape

- **One binary, four ways to run.** The command you type; from v0.25.0 a detached run loop and
  one wrapper process per worker; from v0.25.x an MCP server over stdin and stdout.
- **A pure core behind six ports.** The core decides; it never touches files or processes.
  Everything outside goes through six ports: `Git`, `Files`, `Procs`, `Store`, `Clock` and
  `Ask` (the person at the terminal). `cli/wire.rs` builds the real ones once and hands each use
  case its environment, so a test hands it fakes instead.
- **State outside the repository.** JSON files in the person's own state folder, never in the
  working tree, and nothing a worker can write to.
- **No vendor code.** Agent output is read by selectors in preset data, a request's state comes
  from a host preset's command in one documented form, and the keep-awake check is a config
  command with a default per OS.
- **Commands are argument lists.** No shell, no screen reading, no typing into panes, no async
  runtime and no network server.

## System context

<figure style="--w:max(100%, min(1400px, calc(100vw - 360px)));width:var(--w);margin-left:calc((100% - var(--w)) / 2);margin-right:0">
<div style="overflow-x:auto">
<svg style="display:block;width:100%;min-width:900px;height:auto" xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1100 700" role="img" aria-label="git-paw sits between the person's orchestrator session and git, agent CLIs, code host CLIs and config-named commands" font-family="system-ui, sans-serif" font-size="11" fill="currentColor">
<defs><marker id="c1-arrow" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto"><path d="M0 0L10 5L0 10z" fill="currentColor"/></marker></defs>
<g fill="currentColor" fill-opacity="0.08" stroke="currentColor" stroke-width="1.2">
<circle cx="160" cy="26" r="11"/>
<rect x="60" y="40" width="200" height="80" rx="6"/>
<rect x="450" y="40" width="200" height="80" rx="6"/>
<rect x="840" y="40" width="200" height="80" rx="6" stroke-dasharray="2 3"/>
<rect x="60" y="310" width="200" height="80" rx="6" stroke-dasharray="6 4"/>
<rect x="840" y="310" width="200" height="80" rx="6"/>
<rect x="40" y="560" width="200" height="80" rx="6" stroke-dasharray="6 4"/>
<rect x="300" y="560" width="200" height="80" rx="6" stroke-dasharray="6 4"/>
<rect x="600" y="560" width="200" height="80" rx="6" stroke-dasharray="2 3"/>
<rect x="860" y="560" width="200" height="80" rx="6"/>
</g>
<rect x="430" y="300" width="240" height="100" rx="6" fill="currentColor" fill-opacity="0.04" stroke="#2f7fd8" stroke-width="2"/>
<g fill="none" stroke="currentColor" stroke-width="1.2" marker-end="url(#c1-arrow)">
<line x1="260" y1="80" x2="450" y2="80"/>
<polyline points="200,120 200,200 470,200 470,300"/>
<line x1="550" y1="120" x2="550" y2="300"/>
<polyline points="940,120 940,200 630,200 630,300"/>
<line x1="430" y1="350" x2="260" y2="350"/>
<line x1="670" y1="350" x2="840" y2="350"/>
<polyline points="460,400 460,480 140,480 140,560"/>
<line x1="490" y1="400" x2="490" y2="560"/>
<line x1="610" y1="400" x2="610" y2="560"/>
<polyline points="640,400 640,480 960,480 960,560"/>
</g>
<g text-anchor="middle">
<text x="160" y="66" font-size="13" font-weight="600">Person</text>
<text x="160" y="84">[Person]</text>
<text x="160" y="102">lands agent-built branches</text>
<text x="550" y="66" font-size="13" font-weight="600">Harness session</text>
<text x="550" y="84">[External: orchestrator]</text>
<text x="550" y="102">the person's own agent session</text>
<text x="940" y="66" font-size="13" font-weight="600">Desktop app</text>
<text x="940" y="84">[External: MCP client]</text>
<text x="940" y="102">cannot run commands itself</text>
<text x="160" y="336" font-size="13" font-weight="600">Agent CLIs</text>
<text x="160" y="354">[External: any vendor]</text>
<text x="160" y="372">workers, reviewer, headless calls</text>
<text x="550" y="336" font-size="13" font-weight="600">git-paw</text>
<text x="550" y="356">[Software system]</text>
<text x="550" y="376">provisions, verifies, lands; runs batches</text>
<text x="940" y="336" font-size="13" font-weight="600">Git and the repository</text>
<text x="940" y="354">[External: system git]</text>
<text x="940" y="372">branches, worktrees, a remote</text>
<text x="140" y="586" font-size="13" font-weight="600">Task sources</text>
<text x="140" y="604">[External: files or a command]</text>
<text x="140" y="622">specs, a task list, a script</text>
<text x="400" y="586" font-size="13" font-weight="600">Notifier</text>
<text x="400" y="604">[External: config command]</text>
<text x="400" y="622">reaches the person</text>
<text x="700" y="586" font-size="13" font-weight="600">Display command</text>
<text x="700" y="604">[External: config command]</text>
<text x="700" y="622">a multiplexer, display only</text>
<text x="960" y="586" font-size="13" font-weight="600">Code host CLIs</text>
<text x="960" y="604">[External: host preset]</text>
<text x="960" y="622">gh or glab, with their own --jq</text>
<text x="355" y="72">asks, reads answers</text>
<text x="345" y="328">starts headless,</text>
<text x="345" y="342">reads JSON lines</text>
<text x="755" y="328">fetches, rebases,</text>
<text x="755" y="342">pushes with lease</text>
</g>
<text x="210" y="192">may type any command directly</text>
<text x="558" y="146">runs land and status; from v0.25.0</text>
<text x="558" y="162">starts runs, waits, answers calls</text>
<text x="930" y="192" text-anchor="end">calls tools of git paw mcp over stdio</text>
<text x="150" y="472">lists tasks from a glob, a file or a command</text>
<text x="482" y="516" text-anchor="end">sends one notice</text>
<text x="482" y="530" text-anchor="end">when nobody is attached</text>
<text x="618" y="516">opens and closes</text>
<text x="618" y="530">a window per task</text>
<text x="950" y="472" text-anchor="end">runs request, state and retarget commands</text>
<g stroke="currentColor" stroke-width="1.2">
<line x1="40" y1="676" x2="70" y2="676"/>
<line x1="150" y1="676" x2="180" y2="676" stroke-dasharray="6 4"/>
<line x1="260" y1="676" x2="290" y2="676" stroke-dasharray="2 3"/>
</g>
<rect x="420" y="670" width="30" height="12" fill="none" stroke="#2f7fd8" stroke-width="2"/>
<text x="76" y="680">v0.24.0</text>
<text x="186" y="680">v0.25.0</text>
<text x="296" y="680">v0.25.x or later</text>
<text x="456" y="680">the system in scope</text>
</svg>
</div>
<figcaption>System Context: the person talks to one orchestrator session, which drives git-paw; git-paw in turn uses git, agent CLIs, code host CLIs and commands named in config, and a desktop app can drive it over MCP from v0.25.x.</figcaption>
</figure>

| Outside git-paw | How git-paw works with it | From |
|---|---|---|
| The person | Talks to the orchestrator; can type any command | v0.24.0 |
| The orchestrator session | The person's own agent session in any harness, pointed at `git paw help agents` (or opened by `git paw orchestrate`); runs `land` and `status`, and from v0.25.0 starts runs, keeps `git paw wait` running and answers calls | v0.24.0 |
| Git and the repository | Fetch, forecast with `git merge-tree`, rebase, fast-forward, push with a lease; the base branch also holds the repository's config | v0.24.0 |
| Code host CLIs | `request`, `state`, `retarget` and `login` commands from a host preset (`gh`, `glab`) or the config | v0.24.0 |
| Agent CLIs | Started headless as workers, reviewer and headless orchestrator; output read as JSON lines through preset selectors | v0.25.0 |
| Task sources | A glob, a list file or a command that prints tasks | v0.25.0 |
| Notifier | A config command, used when no orchestrator is attached | v0.25.0 |
| Display command | A config command that opens and closes a window per task, display only | v0.25.x |
| Desktop app | Drives a run through `git paw mcp` | v0.25.x |

## Containers

<figure style="--w:max(100%, min(1400px, calc(100vw - 360px)));width:var(--w);margin-left:calc((100% - var(--w)) / 2);margin-right:0">
<div style="overflow-x:auto">
<svg style="display:block;width:100%;min-width:900px;height:auto" xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1400 630" role="img" aria-label="One binary runs as four kinds of process over a state store, three config layers, compiled presets and worktrees" font-family="system-ui, sans-serif" font-size="11" fill="currentColor">
<defs><marker id="c2-arrow" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto"><path d="M0 0L10 5L0 10z" fill="currentColor"/></marker></defs>
<rect x="200" y="116" width="958" height="320" rx="8" fill="none" stroke="currentColor" stroke-opacity="0.4"/>
<g fill="currentColor" fill-opacity="0.08" stroke="currentColor" stroke-width="1.2">
<rect x="220" y="20" width="180" height="70" rx="6" stroke-dasharray="2 3"/>
<rect x="470" y="20" width="180" height="70" rx="6"/>
<rect x="1220" y="150" width="160" height="80" rx="6" stroke-dasharray="6 4"/>
<rect x="720" y="500" width="180" height="80" rx="6"/>
<rect x="970" y="500" width="180" height="80" rx="6"/>
</g>
<g fill="currentColor" fill-opacity="0.04" stroke="currentColor" stroke-width="1.2">
<rect x="220" y="150" width="180" height="80" rx="6" stroke-dasharray="2 3"/>
<rect x="720" y="150" width="180" height="80" rx="6" stroke-dasharray="6 4"/>
<rect x="970" y="150" width="180" height="80" rx="6" stroke-dasharray="6 4"/>
<rect x="220" y="330" width="180" height="80" rx="6"/>
<rect x="470" y="330" width="180" height="80" rx="6"/>
<rect x="970" y="330" width="180" height="80" rx="6"/>
</g>
<g fill="currentColor" fill-opacity="0.04" stroke="#2f7fd8" stroke-width="2">
<rect x="470" y="150" width="180" height="80" rx="6"/>
<rect x="720" y="330" width="180" height="80" rx="6"/>
</g>
<g fill="none" stroke="currentColor" stroke-width="1.2" marker-end="url(#c2-arrow)">
<line x1="310" y1="90" x2="310" y2="150"/>
<line x1="560" y1="90" x2="560" y2="150"/>
<line x1="400" y1="190" x2="470" y2="190"/>
<line x1="650" y1="190" x2="720" y2="190"/>
<line x1="900" y1="190" x2="970" y2="190"/>
<line x1="1150" y1="190" x2="1220" y2="190"/>
<polyline points="510,230 510,282 310,282 310,330"/>
<line x1="560" y1="230" x2="560" y2="330"/>
<polyline points="610,230 610,282 770,282 770,330"/>
<line x1="830" y1="230" x2="830" y2="330"/>
<polyline points="1010,230 1010,292 870,292 870,330"/>
<polyline points="1300,230 1300,370 1150,370"/>
<line x1="810" y1="436" x2="810" y2="500"/>
<line x1="1060" y1="436" x2="1060" y2="500"/>
<polyline points="310,410 310,540 720,540"/>
</g>
<g text-anchor="middle">
<text x="310" y="46" font-size="13" font-weight="600">Desktop app</text>
<text x="310" y="64">[External: MCP client]</text>
<text x="560" y="46" font-size="13" font-weight="600">Person and harness</text>
<text x="560" y="64">[Person, External]</text>
<text x="310" y="176" font-size="13" font-weight="600">git paw mcp</text>
<text x="310" y="194">[Container: stdio JSON-RPC]</text>
<text x="310" y="212">one tool per command</text>
<text x="560" y="176" font-size="13" font-weight="600">git paw &lt;command&gt;</text>
<text x="560" y="194">[Container: Rust binary]</text>
<text x="560" y="212">land, verify, provision, status</text>
<text x="810" y="176" font-size="13" font-weight="600">Run loop</text>
<text x="810" y="194">[Container: detached process]</text>
<text x="810" y="212">one thread, polls every 5 s</text>
<text x="1060" y="176" font-size="13" font-weight="600">__exec wrapper</text>
<text x="1060" y="194">[Container: one per worker]</text>
<text x="1060" y="212">own process group</text>
<text x="1300" y="176" font-size="13" font-weight="600">Agent CLI</text>
<text x="1300" y="194">[External: any vendor]</text>
<text x="1300" y="212">headless worker</text>
<text x="310" y="356" font-size="13" font-weight="600">Config layers</text>
<text x="310" y="374">[Store: three TOML files]</text>
<text x="310" y="392">user, base branch, local</text>
<text x="560" y="356" font-size="13" font-weight="600">Compiled presets</text>
<text x="560" y="374">[Data: TOML in the binary]</text>
<text x="560" y="392">host and OS defaults</text>
<text x="810" y="356" font-size="13" font-weight="600">State store</text>
<text x="810" y="374">[Store: JSON files, XDG state]</text>
<text x="810" y="392">repo-level and per-run records</text>
<text x="1060" y="356" font-size="13" font-weight="600">Worktrees</text>
<text x="1060" y="374">[Store: linked git worktrees]</text>
<text x="1060" y="392">one per branch, plus scratch</text>
<text x="810" y="526" font-size="13" font-weight="600">Git repository</text>
<text x="810" y="544">[External: clone and remote]</text>
<text x="810" y="562">base branch, refs/paw/held</text>
<text x="1060" y="526" font-size="13" font-weight="600">Code host CLI</text>
<text x="1060" y="544">[External: host preset]</text>
<text x="1060" y="562">gh or glab</text>
<text x="435" y="170">calls same</text>
<text x="435" y="183">use cases</text>
<text x="685" y="170">starts,</text>
<text x="685" y="183">detached</text>
<text x="935" y="170">spawns,</text>
<text x="935" y="183">reads files</text>
<text x="1189" y="170">runs,</text>
<text x="1189" y="183">waits</text>
</g>
<text x="318" y="108">speaks MCP over stdio</text>
<text x="568" y="108">run commands, read --json</text>
<text x="320" y="274">reads three layers</text>
<text x="568" y="312">expands presets</text>
<text x="618" y="274">reads, writes under locks</text>
<text x="838" y="256">saves the batch</text>
<text x="1002" y="284" text-anchor="end">writes pid, log, exit</text>
<text x="1166" y="362">edits, commits</text>
<text x="802" y="472" text-anchor="end">runs system git through the Git port</text>
<text x="1068" y="472">runs request, state, retarget</text>
<text x="320" y="532">reads the base-branch layer with git show</text>
<text x="1148" y="428" text-anchor="end" font-weight="600">git-paw [System boundary]</text>
<g stroke="currentColor" stroke-width="1.2">
<line x1="40" y1="612" x2="70" y2="612"/>
<line x1="150" y1="612" x2="180" y2="612" stroke-dasharray="6 4"/>
<line x1="260" y1="612" x2="290" y2="612" stroke-dasharray="2 3"/>
</g>
<rect x="420" y="606" width="30" height="12" fill="none" stroke="#2f7fd8" stroke-width="2"/>
<text x="76" y="616">v0.24.0</text>
<text x="186" y="616">v0.25.0</text>
<text x="296" y="616">v0.25.x or later</text>
<text x="456" y="616">where v0.24.0's new work sits</text>
</svg>
</div>
<figcaption>Containers: one Rust binary runs as the foreground command (v0.24.0), the detached run loop and its <code>__exec</code> wrappers (v0.25.0) and the stdio MCP server (v0.25.x), all over the same state store, config layers, compiled presets and worktrees.</figcaption>
</figure>

| Container | What it is | From |
|---|---|---|
| `git paw <command>` | The foreground process: one command, one use case, text or versioned JSON out, an exit code | v0.24.0 |
| Run loop | The same binary, detached with `setsid`; one thread polling every five seconds; one per repository, under a lock | v0.25.0 |
| `__exec` wrapper | One hidden process per worker turn, in its own process group; waits for the agent and writes its exit code atomically, so the loop only reads pid, log and exit files | v0.25.0 |
| `git paw mcp` | A JSON-RPC loop on stdin and stdout, one tool per command | v0.25.x |
| State store | JSON files under `$XDG_STATE_HOME/git-paw/<repo>/` (see "The store") | v0.24.0 |
| Config layers | A user-level file, the repository's file read from the base branch, and a local file for one clone | v0.24.0 |
| Compiled presets | TOML compiled into the binary: host presets and per-OS defaults, then agent and task presets | v0.24.0, v0.25.0 |
| Worktrees | Linked git worktrees, one per branch or task, plus scratch ones | v0.24.0 |

In the git folder git-paw writes only exclude entries, `refs/paw/held/` refs for failed gates,
`refs/paw/deleted/` refs for the last commits of branches it deleted and what `land --base` left out of branches that are gone, `refs/paw/left-out/` ones for a branch as it was before `land --base` left a part of it out, and, with `[guards] provisioned`, per-worktree config; that needs `extensions.worktreeConfig`
set in the repository's own config, which guards turn on.

## Components

<figure style="--w:max(100%, min(1400px, calc(100vw - 360px)));width:var(--w);margin-left:calc((100% - var(--w)) / 2);margin-right:0">
<div style="overflow-x:auto">
<svg style="display:block;width:100%;min-width:900px;height:auto" xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1220 830" role="img" aria-label="The binary is cli over app use cases, a pure core, six ports and thin adapters" font-family="system-ui, sans-serif" font-size="11" fill="currentColor">
<defs><marker id="c3-arrow" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto"><path d="M0 0L10 5L0 10z" fill="currentColor"/></marker></defs>
<g fill="currentColor" fill-opacity="0.04" stroke="currentColor" stroke-width="1.2">
<rect x="40" y="30" width="1120" height="80" rx="6"/>
<rect x="40" y="170" width="320" height="130" rx="6"/>
<rect x="440" y="170" width="720" height="130" rx="6"/>
<rect x="40" y="370" width="960" height="200" rx="6"/>
<rect x="40" y="600" width="1120" height="80" rx="6"/>
</g>
<g fill="none" stroke="currentColor" stroke-width="1.2">
<rect x="456" y="222" width="688" height="20" rx="3"/>
<rect x="456" y="246" width="688" height="20" rx="3" stroke-dasharray="6 4"/>
<rect x="456" y="270" width="688" height="20" rx="3" stroke-dasharray="2 3"/>
<rect x="60" y="486" width="215" height="64" rx="5" stroke-dasharray="6 4"/>
<rect x="295" y="486" width="215" height="64" rx="5" stroke-dasharray="6 4"/>
<rect x="530" y="486" width="215" height="64" rx="5" stroke-dasharray="6 4"/>
<rect x="765" y="486" width="215" height="64" rx="5" stroke-dasharray="6 4"/>
<rect x="240" y="612" width="140" height="56" rx="5"/>
<rect x="392" y="612" width="140" height="56" rx="5"/>
<rect x="544" y="612" width="140" height="56" rx="5"/>
<rect x="696" y="612" width="140" height="56" rx="5"/>
<rect x="848" y="612" width="140" height="56" rx="5"/>
<rect x="1000" y="612" width="140" height="56" rx="5"/>
<rect x="240" y="732" width="140" height="56" rx="5"/>
<rect x="392" y="732" width="140" height="56" rx="5"/>
<rect x="544" y="732" width="140" height="56" rx="5"/>
<rect x="696" y="732" width="140" height="56" rx="5"/>
<rect x="848" y="732" width="140" height="56" rx="5"/>
<rect x="1000" y="732" width="140" height="56" rx="5"/>
</g>
<g fill="none" stroke="#2f7fd8" stroke-width="2">
<rect x="60" y="406" width="215" height="64" rx="5"/>
<rect x="295" y="406" width="215" height="64" rx="5"/>
<rect x="530" y="406" width="215" height="64" rx="5"/>
<rect x="765" y="406" width="215" height="64" rx="5"/>
</g>
<g fill="none" stroke="currentColor" stroke-width="1.2" marker-end="url(#c3-arrow)">
<line x1="800" y1="110" x2="800" y2="170"/>
<line x1="440" y1="235" x2="360" y2="235"/>
<line x1="720" y1="300" x2="720" y2="370"/>
<line x1="1080" y1="300" x2="1080" y2="600"/>
<line x1="310" y1="732" x2="310" y2="668"/>
<line x1="462" y1="732" x2="462" y2="668"/>
<line x1="614" y1="732" x2="614" y2="668"/>
<line x1="766" y1="732" x2="766" y2="668"/>
<line x1="918" y1="732" x2="918" y2="668"/>
<line x1="1070" y1="732" x2="1070" y2="668"/>
</g>
<text x="56" y="54" font-size="13" font-weight="600">main.rs and cli/</text>
<text x="56" y="72">[Component: clap, text or versioned JSON, exit codes]</text>
<text x="56" y="92">Cli (clap), wire.rs, removed-command answers; args.rs and output.rs beside it hold what every layer shares</text>
<text x="56" y="194" font-size="13" font-weight="600">config/</text>
<text x="56" y="212">[Component: pure parse and merge]</text>
<text x="56" y="234">load(): three layers -&gt; Loaded { config }</text>
<text x="56" y="252">Provenance, presets compiled in as data</text>
<text x="56" y="270">expand(template, vars) -&gt; Argv</text>
<text x="56" y="288">check: unknown keys; v2: what became of old ones</text>
<text x="456" y="194" font-size="13" font-weight="600">app/</text>
<text x="500" y="194">[Component: use cases over the ports]</text>
<text x="466" y="236">land · verify · provision · clean · status · doctor · init · config_check</text>
<text x="466" y="260">run_loop · exec · wait · answer · instruct · add · remove · logs · attach · stop</text>
<text x="466" y="284">mcp::serve · status --watch · display</text>
<text x="56" y="392" font-size="13" font-weight="600">core/</text>
<text x="100" y="392">[Component: pure functions; an architecture test bans std::fs, std::process and adapters]</text>
<g font-size="12" font-weight="600">
<text x="70" y="424">Landing planner</text>
<text x="305" y="424">Forecast, collision scoring</text>
<text x="540" y="424">Verify rules</text>
<text x="775" y="424">Provision rules</text>
<text x="70" y="504">Batch state machine</text>
<text x="305" y="504">Selectors</text>
<text x="540" y="504">Brief and prompt text</text>
<text x="775" y="504">Task rules</text>
</g>
<text x="70" y="442">parents(), order(), host_action()</text>
<text x="70" y="458">pick() a request, has_landed()</text>
<text x="305" y="442">standings(pairs), overlap()</text>
<text x="305" y="458">tick-only overlaps ignored</text>
<text x="540" y="442">checks_to_run(), reusable()</text>
<text x="540" y="458">base_broken(): whose failure</text>
<text x="775" y="442">free_slot(), unique_id()</text>
<text x="775" y="458">port values, the .env.local block</text>
<text x="70" y="522">step(batch, event, policy)</text>
<text x="70" y="538">-&gt; (batch, effects); stop rules</text>
<text x="305" y="522">Selector { from_event, where, path }</text>
<text x="305" y="538">final, session, usage, outcome</text>
<text x="540" y="522">brief(), handover(), call_prompt()</text>
<text x="540" y="538">parse_answer(): one JSON shape</text>
<text x="775" y="522">skip reasons, after-cycles</text>
<text x="775" y="538">slots under the parallel limits</text>
<text x="56" y="634" font-size="13" font-weight="600">ports.rs</text>
<text x="56" y="652">[Component: six traits]</text>
<text x="56" y="754" font-size="13" font-weight="600">adapters/</text>
<text x="56" y="772">[Component: thin I/O]</text>
<g text-anchor="middle">
<text x="310" y="634" font-size="12" font-weight="600">Git</text>
<text x="310" y="652">refs, merge-tree, rebase</text>
<text x="462" y="634" font-size="12" font-weight="600">Files</text>
<text x="462" y="652">read, write, links</text>
<text x="614" y="634" font-size="12" font-weight="600">Procs</text>
<text x="614" y="652">argv, activity, signals</text>
<text x="766" y="634" font-size="12" font-weight="600">Store</text>
<text x="766" y="652">records, locks, journal</text>
<text x="918" y="634" font-size="12" font-weight="600">Clock</text>
<text x="918" y="652">wall and awake time</text>
<text x="1070" y="634" font-size="12" font-weight="600">Ask</text>
<text x="1070" y="652">yes or no, a choice</text>
<text x="310" y="754" font-size="12" font-weight="600">git_cli.rs</text>
<text x="310" y="772">system git, argv only</text>
<text x="462" y="754" font-size="12" font-weight="600">files_fs.rs</text>
<text x="462" y="772">files in worktrees</text>
<text x="614" y="754" font-size="12" font-weight="600">procs_unix.rs</text>
<text x="614" y="772">groups; /proc or lsof</text>
<text x="766" y="754" font-size="12" font-weight="600">store_fs.rs</text>
<text x="766" y="772">JSON, rename, locks</text>
<text x="918" y="754" font-size="12" font-weight="600">clock_sys.rs</text>
<text x="918" y="772">Instant, SystemTime</text>
<text x="1070" y="754" font-size="12" font-weight="600">term.rs</text>
<text x="1070" y="772">the terminal</text>
<text x="400" y="214">resolves</text>
<text x="400" y="227">config</text>
</g>
<text x="808" y="144">parses arguments, calls one use case, renders its result</text>
<text x="728" y="340">gives facts, gets a plan or effects</text>
<text x="1088" y="440">reads facts,</text>
<text x="1088" y="454">carries out</text>
<text x="1088" y="468">effects,</text>
<text x="1088" y="482">saves state</text>
<text x="353" y="706">implements</text>
<text x="583" y="706">implements</text>
<text x="813" y="706">implements</text>
<text x="1043" y="706">implements</text>
<g stroke="currentColor" stroke-width="1.2">
<line x1="40" y1="812" x2="70" y2="812"/>
<line x1="150" y1="812" x2="180" y2="812" stroke-dasharray="6 4"/>
<line x1="260" y1="812" x2="290" y2="812" stroke-dasharray="2 3"/>
</g>
<rect x="420" y="806" width="30" height="12" fill="none" stroke="#2f7fd8" stroke-width="2"/>
<text x="76" y="816">v0.24.0</text>
<text x="186" y="816">v0.25.0</text>
<text x="296" y="816">v0.25.x or later</text>
<text x="456" y="816">the pure core v0.24.0 fills first</text>
</svg>
</div>
<figcaption>Components: <code>cli/</code> calls one <code>app/</code> use case, which resolves config, asks the pure <code>core/</code> for a plan or effects and carries them out through the six ports that <code>adapters/</code> implement and <code>cli/wire.rs</code> builds.</figcaption>
</figure>

| Component | Responsibility | From |
|---|---|---|
| `main.rs`, `cli/` | Arguments, text or versioned JSON output, exit codes; the stubs that name what replaces each removed v0.23.0 command | v0.24.0 |
| `cli/wire.rs` | The composition root: finds the repository and the person's folders, builds the real adapters once and hands them to the use case as its `Env` | v0.24.0 |
| `args.rs`, `output.rs` | The arguments of each command as plain values, and `Output`, which prints text or one JSON document; `cli/` fills them in and `app/` uses them, so `app/` never reaches into `cli/` | v0.24.0 |
| `config/` | Parse and merge the three layers with provenance, presets as data, templates expanded to argument lists, unknown-key and version checks, and what became of each version 2 key (`v2`) | v0.24.0 |
| `core/land` | Targets, stacks, the order, what to do with a branch and its request in host mode, whether a branch has landed, the exit code | v0.24.0 |
| `core/own` | Whose commits a branch holds: what it would land, what stays out and why to ask, from git's log of the branch and git-paw's note | v0.24.0 |
| `core/requests` | A request's state in its one form, and which of a branch's requests is its own | v0.24.0 |
| `core/forecast` | Collisions from merge-tree results | v0.24.0 |
| `core/ticks` | Conflicts made only of ticks, and the file that keeps every tick | v0.24.0 |
| `core/verify` | Which checks run, when a kept result counts, whether a failure is the branch's or the base's | v0.24.0 |
| `core/provision` | Worktree ids and paths, port slots and values, the block in `.env.local` | v0.24.0 |
| `core/batch` | The batch state machine and the stop rules: `step(batch, event, policy) -> (batch, effects)` | v0.25.0 |
| `core/selectors` | Picking values out of an agent's JSON lines: `final`, `session`, `usage`, and `outcome` matching | v0.25.0 |
| `core/brief`, `core/tasks` | Brief, handover and call prompts, the answer shape; skip rules and slots | v0.25.0 |
| `app/` | Use cases, one file per command (`land/` is a folder: the plan, one branch's attempt, local mode, host mode): each takes an `Env` (its ports, folders and config) and an `Output`, reads facts through the ports, calls the core, carries out its effects and saves state | v0.24.0 |
| `ports.rs` | The six traits | v0.24.0 |
| `adapters/` | System git, files in worktrees, process spawning and activity per OS, JSON state files and locks, the system clock, the terminal | v0.24.0 |
| `error.rs` | Typed errors and the exit-code contract | v0.24.0 |

**The dependency rule.** `core/` uses no `std::process`, no `std::fs`, no environment, no clock,
no printing and nothing in `adapters/`, `app/`, `cli/`, `args.rs` or `output.rs`. `app/` reaches
the outside only through the ports in the `Env` it is handed: no processes, files, environment
variables, terminal or adapters, and it prints only through `Output`. It may ask whether a path
exists and what its real name is, since tests give it real folders. Only `adapters/` implements
the ports, and only `cli/wire.rs` builds them. `tests/architecture.rs` fails the build on a break of either rule. Host commands, check commands, hooks, the notifier
and agent CLIs all run through `Procs` as argument lists, so no port knows a host or a vendor.

The ports, shortened (`src/ports.rs` is the reference):

```rust
trait Git {
    fn tip(&self, rev: &str) -> Result<Option<Sha>>;
    fn merge_tree(&self, a: &str, b: &str) -> Result<MergeTree>;             // clean tree or conflicting paths
    fn show_file(&self, rev: &str, path: &str) -> Result<Option<String>>;    // the base branch's config
    fn rebase(&self, wt: &Path, onto: &str, upstream: Option<&str>) -> Result<RebaseOutcome>;
    fn update_ref(&self, name: &str, new: &str, expect: Option<&str>) -> Result<()>;
    fn push(&self, remote: &str, branch: &str, sha: &str, lease: &Lease) -> Result<()>;
    fn worktrees(&self) -> Result<Vec<WorktreeEntry>>;                       // with one stopped in a rebase or bisect
    fn own_merges(&self, rev: &str, not: &[String]) -> Result<Vec<(Sha, Vec<String>)>>; // merges a rebase would lose
    fn newest_change(&self, wt: &Path) -> Result<Option<u64>>;               // for the in-use check
    // fetch, ahead_behind, worktree_add and _remove, dirty_paths, config_set, is_ignored, ...
}
trait Files {
    fn read_file(&self, dir: &Path, rel: &str) -> Result<Option<String>>;
    fn write_file(&self, dir: &Path, rel: &str, text: &str) -> Result<()>;
    fn link_shared(&self, main: &Path, wt: &Path, rel: &str) -> Result<bool>; // [worktree] shared
    fn copy_file(&self, from: &Path, to: &Path, rel: &str) -> Result<bool>;   // never over a real file, or out of `to`
    // unlink_shared, exists, list_dir, remove_path, make_executable
}
trait Procs {
    fn run(&self, argv: &[String], opts: &RunOpts) -> Result<RunOutput>;     // cwd, env, stdin, timeout, own group
    fn which(&self, program: &str) -> Option<PathBuf>;
    fn working_under(&self, dir: &Path) -> Activity;                         // found, none found, or unknown
    fn interrupted(&self) -> Option<i32>;                                    // SIGINT, SIGTERM, SIGHUP
    fn own_pid(&self) -> u32;                                                // recorded in journals
    fn pid_alive(&self, pid: u32) -> bool;                                   // a scratch worktree's command still running
    // v0.25.0: spawn_detached, alive (with the pid's start time)
}
trait Store {
    fn read(&self, rel: &str) -> Result<Option<String>>;
    fn write(&self, rel: &str, text: &str) -> Result<()>;                    // temp file, fsync, rename
    fn append(&self, rel: &str, line: &str) -> Result<()>;
    fn lock(&self, name: &str, wait: Duration) -> Result<Box<dyn LockGuard>>;
    // root, remove, list; typed, versioned records sit on top in app/records.rs
}
trait Clock {
    fn now(&self) -> u64;          // wall time, seconds
    fn awake(&self) -> Duration;   // does not advance while the machine sleeps
}
trait Ask {
    fn can_ask(&self) -> bool;     // a terminal on stdin and stderr, where questions go
    fn yes_no(&self, question: &str) -> bool;
    fn choice(&self, question: &str, options: &[&str]) -> Option<usize>;
}
```

### How it is tested

The layers are tested where each is cheapest to run:

- **`core/`**: plain functions with facts in and a plan out; no repository, no processes.
- **`app/`**: each use case runs in-process against a scratch repository driven by real git
  (merge-tree, rebase and worktrees are git's behaviour, not ours to fake), with fakes for the
  rest from `src/testing.rs`: scripted check, hook and host commands, worktrees that look busy,
  a signal after the nth command, a clock set by hand, the person's answers at a terminal, and
  `Output` captured in memory. A test asserts on the JSON document, the refs and the records.
- **`tests/`**: a few runs of the built binary for what only a real process shows: argument
  parsing, exit codes, a real signal, a real check process timing out, the activity lookup.
- **`tests/architecture.rs`**: the dependency rule, with a check that it catches a break.

## Task states (v0.25.0)

<figure style="--w:max(100%, min(1400px, calc(100vw - 360px)));width:var(--w);margin-left:calc((100% - var(--w)) / 2);margin-right:0">
<div style="overflow-x:auto">
<svg style="display:block;width:100%;min-width:900px;height:auto" xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1160 800" role="img" aria-label="A task moves from pending to landed through fixed events, with held as the only state that waits on the person" font-family="system-ui, sans-serif" font-size="11" fill="currentColor">
<defs><marker id="c4-arrow" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto"><path d="M0 0L10 5L0 10z" fill="currentColor"/></marker></defs>
<g fill="currentColor" fill-opacity="0.05" stroke="currentColor" stroke-width="1.2" stroke-dasharray="6 4">
<rect x="470" y="40" width="140" height="40" rx="20"/>
<rect x="470" y="120" width="140" height="40" rx="20"/>
<rect x="470" y="200" width="140" height="40" rx="20"/>
<rect x="470" y="280" width="140" height="40" rx="20"/>
<rect x="470" y="360" width="140" height="40" rx="20"/>
<rect x="470" y="440" width="140" height="40" rx="20"/>
<rect x="470" y="520" width="140" height="40" rx="20"/>
<rect x="380" y="620" width="140" height="40" rx="20"/>
<rect x="560" y="620" width="140" height="40" rx="20"/>
<rect x="760" y="360" width="140" height="40" rx="20"/>
<rect x="1000" y="360" width="120" height="40" rx="20"/>
</g>
<rect x="470" y="710" width="140" height="40" rx="20" fill="currentColor" fill-opacity="0.05" stroke="#2f7fd8" stroke-width="2"/>
<g fill="none" stroke="currentColor" stroke-width="1.2" marker-end="url(#c4-arrow)">
<line x1="540" y1="80" x2="540" y2="120"/>
<line x1="540" y1="160" x2="540" y2="200"/>
<line x1="540" y1="240" x2="540" y2="280"/>
<line x1="540" y1="320" x2="540" y2="360"/>
<line x1="540" y1="400" x2="540" y2="440"/>
<line x1="540" y1="480" x2="540" y2="520"/>
<polyline points="510,560 510,590 450,590 450,620"/>
<polyline points="570,560 570,590 630,590 630,620"/>
<polyline points="450,660 450,730 470,730"/>
<polyline points="630,660 630,730 610,730"/>
<polyline points="470,300 390,300 390,234 470,234"/>
<polyline points="470,380 250,380 250,220 470,220"/>
<polyline points="470,540 110,540 110,206 470,206"/>
<polyline points="610,300 800,300 800,360"/>
<line x1="610" y1="380" x2="760" y2="380"/>
<polyline points="860,360 860,220 610,220"/>
<polyline points="610,540 860,540 860,400"/>
<polyline points="800,400 800,460 610,460"/>
<line x1="900" y1="380" x2="1000" y2="380"/>
</g>
<g text-anchor="middle" font-size="13" font-weight="600">
<text x="540" y="65">pending</text>
<text x="540" y="145">provisioning</text>
<text x="540" y="225">running</text>
<text x="540" y="305">stopped</text>
<text x="540" y="385">reviewing</text>
<text x="540" y="465">ready</text>
<text x="540" y="545">integrating</text>
<text x="450" y="645">integrated</text>
<text x="630" y="645">requested</text>
<text x="540" y="735">landed</text>
<text x="830" y="385">held</text>
<text x="1060" y="385">dropped</text>
</g>
<text x="548" y="104">slot free, tasks it waits on integrated</text>
<text x="548" y="184">worktree provisioned, worker started</text>
<text x="548" y="264">process exited or task timeout</text>
<text x="548" y="344">finished (no reviewer: on to ready)</text>
<text x="548" y="424">approved</text>
<text x="548" y="504">target free, hooks compare passed</text>
<text x="442" y="596" text-anchor="end">local: gate passed,</text>
<text x="442" y="609" text-anchor="end">fast-forwarded to paw/&lt;base&gt;</text>
<text x="638" y="596">host: gate passed,</text>
<text x="638" y="609">pushed, request open</text>
<text x="442" y="700" text-anchor="end">land lands paw/&lt;base&gt;</text>
<text x="638" y="700">state reports merged</text>
<text x="382" y="262" text-anchor="end">resumed: fixed rule</text>
<text x="382" y="276" text-anchor="end">or answered call</text>
<text x="242" y="296" text-anchor="end">blocking finding:</text>
<text x="242" y="310" text-anchor="end">worker resumed</text>
<text x="118" y="460">gate check failed or rebase conflict: worker resumed</text>
<text x="618" y="292">a stop rule reached its limit</text>
<text x="618" y="372">rounds used, tip moved</text>
<text x="618" y="212">person: retry or move (counters reset)</text>
<text x="618" y="532">follow-ups used up</text>
<text x="618" y="452">person: accept findings</text>
<text x="950" y="372" text-anchor="middle">person: drop</text>
<text x="1060" y="418" text-anchor="middle">remove: from any state</text>
<g stroke="currentColor" stroke-width="1.2">
<line x1="40" y1="782" x2="70" y2="782"/>
<line x1="150" y1="782" x2="180" y2="782" stroke-dasharray="6 4"/>
</g>
<rect x="260" y="776" width="30" height="12" fill="none" stroke="#2f7fd8" stroke-width="2"/>
<text x="76" y="786">v0.24.0</text>
<text x="186" y="786">v0.25.0</text>
<text x="296" y="786">landed: already recorded by v0.24.0's land</text>
</svg>
</div>
<figcaption>Task states: each task follows <code>pending → provisioning → running → stopped → reviewing → ready | held → integrating → integrated or requested → landed</code> on process exits, reviews, check results and merged requests, and only <code>held</code> waits on the person (whose <code>done</code> answer, not drawn, sends a held task back to its review).</figcaption>
</figure>

Each task in a run moves through these states inside `step`. A task that lands in host mode
stops at `requested` until `state` reports its request merged; in local mode it stops at
`integrated`, on the integration branch `paw/<base>`, until `land` lands that branch. `landed`
is recorded by v0.24.0's `land` already.

## Landing over two days

<figure style="--w:max(100%, min(1400px, calc(100vw - 360px)));width:var(--w);margin-left:calc((100% - var(--w)) / 2);margin-right:0">
<div style="overflow-x:auto">
<svg style="display:block;width:100%;min-width:900px;height:auto" xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1340 860" role="img" aria-label="Host-mode land opens one request per stacked branch on day one and restacks the child with rebase --onto after the parent merges" font-family="system-ui, sans-serif" font-size="11" fill="currentColor">
<defs><marker id="f5-arrow" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto"><path d="M0 0L10 5L0 10z" fill="currentColor"/></marker></defs>
<g stroke="currentColor" stroke-opacity="0.35">
<line x1="80" y1="64" x2="80" y2="815"/>
<line x1="300" y1="64" x2="300" y2="815"/>
<line x1="520" y1="64" x2="520" y2="815"/>
<line x1="760" y1="64" x2="760" y2="815"/>
<line x1="1000" y1="64" x2="1000" y2="815"/>
<line x1="1240" y1="64" x2="1240" y2="815"/>
<line x1="20" y1="470" x2="1320" y2="470"/>
</g>
<g fill="currentColor" fill-opacity="0.08" stroke="currentColor" stroke-width="1.2">
<rect x="10" y="20" width="140" height="44" rx="6"/>
<rect x="920" y="20" width="160" height="44" rx="6"/>
<rect x="680" y="20" width="160" height="44" rx="6"/>
</g>
<g fill="currentColor" fill-opacity="0.04" stroke="currentColor" stroke-width="1.2">
<rect x="220" y="20" width="160" height="44" rx="6"/>
<rect x="1160" y="20" width="160" height="44" rx="6"/>
</g>
<rect x="440" y="20" width="160" height="44" rx="6" fill="currentColor" fill-opacity="0.04" stroke="#2f7fd8" stroke-width="2"/>
<g text-anchor="middle">
<text x="80" y="39" font-size="13" font-weight="600">Person or agent</text>
<text x="80" y="55">[Person]</text>
<text x="300" y="39" font-size="13" font-weight="600">core planner</text>
<text x="300" y="55">[Component: pure]</text>
<text x="520" y="39" font-size="13" font-weight="600">git paw land</text>
<text x="520" y="55">[Component: app use case]</text>
<text x="760" y="39" font-size="13" font-weight="600">Git</text>
<text x="760" y="55">[External: clone, remote]</text>
<text x="1000" y="39" font-size="13" font-weight="600">Host CLI or stub</text>
<text x="1000" y="55">[External]</text>
<text x="1240" y="39" font-size="13" font-weight="600">State store</text>
<text x="1240" y="55">[Store: repo-level files]</text>
</g>
<g fill="none" stroke="currentColor" stroke-width="1.2" marker-end="url(#f5-arrow)">
<line x1="80" y1="110" x2="520" y2="110"/>
<line x1="520" y1="138" x2="760" y2="138"/>
<line x1="520" y1="166" x2="1000" y2="166"/>
<line x1="520" y1="194" x2="300" y2="194"/>
<line x1="300" y1="222" x2="520" y2="222"/>
<line x1="520" y1="250" x2="1240" y2="250"/>
<line x1="520" y1="278" x2="760" y2="278"/>
<line x1="520" y1="306" x2="760" y2="306"/>
<line x1="520" y1="334" x2="1000" y2="334"/>
<line x1="520" y1="362" x2="760" y2="362"/>
<line x1="520" y1="390" x2="1000" y2="390"/>
<line x1="520" y1="418" x2="1240" y2="418"/>
<line x1="520" y1="446" x2="80" y2="446"/>
<line x1="80" y1="516" x2="520" y2="516"/>
<line x1="520" y1="544" x2="760" y2="544"/>
<line x1="520" y1="572" x2="1000" y2="572"/>
<line x1="520" y1="600" x2="300" y2="600"/>
<line x1="300" y1="628" x2="520" y2="628"/>
<line x1="520" y1="656" x2="1240" y2="656"/>
<line x1="520" y1="684" x2="760" y2="684"/>
<line x1="520" y1="712" x2="760" y2="712"/>
<line x1="520" y1="740" x2="1000" y2="740"/>
<line x1="520" y1="768" x2="1240" y2="768"/>
<line x1="520" y1="796" x2="80" y2="796"/>
</g>
<text x="20" y="88" font-size="12" font-weight="600">Day 1</text>
<text x="88" y="105">runs git paw land A B</text>
<text x="528" y="133">fetches the base and both branches</text>
<text x="528" y="161">asks state of A and B: no request</text>
<text x="512" y="189" text-anchor="end">gives facts, asks for a plan</text>
<text x="308" y="217">plan: A onto main, B onto A</text>
<text x="528" y="245">locks target, journals old tips</text>
<text x="528" y="273">rebases A onto origin/main, gates it</text>
<text x="528" y="301">pushes A with a lease</text>
<text x="528" y="329">opens request: A into main</text>
<text x="528" y="357">rebases B onto A, gates, pushes</text>
<text x="528" y="385">opens request: B into A</text>
<text x="528" y="413">records parent tip, pushed tips, ids</text>
<text x="512" y="441" text-anchor="end">prints links and the next command</text>
<text x="20" y="492" font-size="12" font-weight="600">Day 2</text>
<text x="88" y="511">runs git paw land</text>
<text x="528" y="539">fetches</text>
<text x="528" y="567">asks state: A merged, B open</text>
<text x="512" y="595" text-anchor="end">gives facts, asks for a plan</text>
<text x="308" y="623">plan: A landed, B onto main</text>
<text x="528" y="651">records A landed, journals B's tip</text>
<text x="528" y="679">rebase --onto origin/main &lt;A's tip&gt; B</text>
<text x="528" y="707">gates B, pushes with a lease</text>
<text x="528" y="735">retargets request B to main</text>
<text x="528" y="763">saves tips, clears journal, logs use</text>
<text x="512" y="791" text-anchor="end">prints what landed and what moved</text>
<line x1="40" y1="842" x2="70" y2="842" stroke="currentColor" stroke-width="1.2"/>
<rect x="150" y="836" width="30" height="12" fill="none" stroke="#2f7fd8" stroke-width="2"/>
<text x="76" y="846">v0.24.0</text>
<text x="186" y="846">the use case this flow follows</text>
</svg>
</div>
<figcaption>Host-mode <code>land</code> over two days: day one plans, rebases, gates, pushes with a lease and opens a request per branch with the child targeting its parent; day two sees the parent merged through <code>state</code>, restacks the child with <code>git rebase --onto</code> from the recorded parent tip and retargets its request.</figcaption>
</figure>

Day one, `git paw land A B`, where B contains A's commits:

1. Read the config from the base branch and the local file.
2. Fetch the base and each branch; run `state` for each: no request yet.
3. Plan: A targets `main`, B targets A; A lands first.
4. Lock the target and write the journal of old tips before any rebase.
5. A: rebase onto the remote's `main`, gate the rebased commit, push with its upstream set, open
   a request.
6. B: rebase onto A's new tip, gate, push, open a request that targets A.
7. Save each branch's parent, parent tip, pushed tips and request id; delete the journal; log
   the landing.

Day two, after someone squash-merged A, `git paw land`:

1. Fetch; `state` says A is merged and B is open.
2. Record A as landed (by `state`, not by its commits, since a squash merge leaves A's tip out
   of `main`).
3. Journal B's old tip, then `git rebase --onto origin/main <A's recorded tip> B`, so A's
   squashed commits aren't replayed.
4. Gate B, push it with `--force-with-lease=B:<the tip just fetched>`, retarget its request to
   `main`.
5. Save the tips, clear the journal, log the landing.

A conflict, a failed gate, Ctrl-C or a kill at any point puts each rebased branch back on its
journaled tip; a failed gate also keeps `refs/paw/held/<branch>` for the person.

## The run loop (v0.25.0)

<figure style="--w:max(100%, min(1400px, calc(100vw - 360px)));width:var(--w);margin-left:calc((100% - var(--w)) / 2);margin-right:0">
<div style="overflow-x:auto">
<svg style="display:block;width:100%;min-width:900px;height:auto" xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1260 740" role="img" aria-label="The detached loop turns events from files into effects through one pure step function, and reaches the orchestrator only through the state store" font-family="system-ui, sans-serif" font-size="11" fill="currentColor">
<defs><marker id="f6-arrow" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto"><path d="M0 0L10 5L0 10z" fill="currentColor"/></marker></defs>
<rect x="540" y="150" width="380" height="480" rx="8" fill="none" stroke="currentColor" stroke-opacity="0.5" stroke-dasharray="6 4"/>
<g fill="currentColor" fill-opacity="0.08" stroke="currentColor" stroke-width="1.2">
<circle cx="120" cy="187" r="10"/>
<rect x="20" y="200" width="200" height="60" rx="6"/>
<rect x="20" y="330" width="200" height="80" rx="6" stroke-dasharray="6 4"/>
<rect x="1020" y="190" width="220" height="70" rx="6" stroke-dasharray="6 4"/>
<rect x="1020" y="360" width="220" height="70" rx="6" stroke-dasharray="6 4"/>
<rect x="1020" y="500" width="220" height="70" rx="6" stroke-dasharray="6 4"/>
</g>
<g fill="currentColor" fill-opacity="0.04" stroke="currentColor" stroke-width="1.2" stroke-dasharray="6 4">
<rect x="20" y="60" width="200" height="70" rx="6"/>
<rect x="300" y="180" width="140" height="440" rx="6"/>
<rect x="640" y="200" width="240" height="50" rx="6"/>
<rect x="640" y="400" width="240" height="50" rx="6"/>
<rect x="640" y="500" width="240" height="50" rx="6"/>
</g>
<rect x="640" y="300" width="240" height="50" rx="6" fill="currentColor" fill-opacity="0.04" stroke="#2f7fd8" stroke-width="2" stroke-dasharray="6 4"/>
<g fill="none" stroke="currentColor" stroke-width="1.2" marker-end="url(#f6-arrow)">
<polyline points="220,95 730,95 730,150"/>
<line x1="120" y1="260" x2="120" y2="330"/>
<line x1="300" y1="348" x2="220" y2="348"/>
<line x1="220" y1="392" x2="300" y2="392"/>
<line x1="440" y1="225" x2="540" y2="225"/>
<line x1="540" y1="525" x2="440" y2="525"/>
<line x1="760" y1="250" x2="760" y2="300"/>
<line x1="760" y1="350" x2="760" y2="400"/>
<line x1="760" y1="450" x2="760" y2="500"/>
<polyline points="760,550 760,600 590,600 590,225 640,225"/>
<line x1="920" y1="225" x2="1020" y2="225"/>
<line x1="920" y1="395" x2="1020" y2="395"/>
<line x1="920" y1="535" x2="1020" y2="535"/>
<polyline points="1130,570 1130,680 370,680 370,620"/>
</g>
<g text-anchor="middle">
<text x="120" y="84" font-size="13" font-weight="600">git paw run</text>
<text x="120" y="101">[Container: command]</text>
<text x="120" y="118">checks, starts, returns</text>
<text x="120" y="226" font-size="13" font-weight="600">Person</text>
<text x="120" y="244">[Person]</text>
<text x="120" y="356" font-size="13" font-weight="600">Orchestrator session</text>
<text x="120" y="374">[External: harness]</text>
<text x="120" y="392">runs wait and answer</text>
<text x="370" y="204" font-size="13" font-weight="600">State store</text>
<text x="370" y="222">[Store: run folder]</text>
<text x="370" y="270">inbox/</text>
<text x="370" y="292">calls/, lease.json</text>
<text x="370" y="436">tasks/&lt;id&gt;.json</text>
<text x="370" y="458">pid, log, exit files</text>
<text x="370" y="480">events.jsonl</text>
<text x="370" y="570">instructions.json</text>
<text x="760" y="222" font-size="13" font-weight="600">Gather events</text>
<text x="760" y="239">exits, inbox, commits, timeouts, wake</text>
<text x="760" y="322" font-size="13" font-weight="600">step(batch, event, policy)</text>
<text x="760" y="339">[Component: pure core]</text>
<text x="760" y="422" font-size="13" font-weight="600">Carry out effects</text>
<text x="760" y="439">through Git, Procs, Store, Clock</text>
<text x="760" y="522" font-size="13" font-weight="600">Save the batch</text>
<text x="760" y="539">a restart continues from here</text>
<text x="1130" y="216" font-size="13" font-weight="600">Git and check commands</text>
<text x="1130" y="233">[External]</text>
<text x="1130" y="250">one task at a time per target</text>
<text x="1130" y="386" font-size="13" font-weight="600">Headless agent call</text>
<text x="1130" y="403">[External: agent CLI]</text>
<text x="1130" y="420">orchestrator fallback, reviewer</text>
<text x="1130" y="526" font-size="13" font-weight="600">__exec and worker CLI</text>
<text x="1130" y="543">[Container, External]</text>
<text x="1130" y="560">own process group, outlives the loop</text>
<text x="260" y="340">wait reads</text>
<text x="260" y="384">answer writes</text>
<text x="490" y="204">reads inbox,</text>
<text x="490" y="217">exit files</text>
<text x="490" y="504">saves batch,</text>
<text x="490" y="517">log, calls</text>
<text x="970" y="204">rebases, gates,</text>
<text x="970" y="217">pushes</text>
<text x="970" y="374">asks or reviews,</text>
<text x="970" y="387">one at a time</text>
<text x="970" y="514">starts, resumes,</text>
<text x="970" y="527">never waits</text>
</g>
<text x="552" y="172" font-size="13" font-weight="600">Run loop</text>
<text x="552" y="188">[Container: detached process, polls every 5 s]</text>
<text x="230" y="87">starts detached (setsid), prints the pid, returns</text>
<text x="128" y="300">talks to</text>
<text x="768" y="280">one event at a time</text>
<text x="768" y="380">returns batch, effects</text>
<text x="768" y="480">then saves</text>
<text x="600" y="592">sleeps, then polls again</text>
<text x="380" y="672">writes pid, log and exit files; the loop only reads them</text>
<g stroke="currentColor" stroke-width="1.2">
<line x1="40" y1="718" x2="70" y2="718"/>
<line x1="150" y1="718" x2="180" y2="718" stroke-dasharray="6 4"/>
</g>
<rect x="260" y="712" width="30" height="12" fill="none" stroke="#2f7fd8" stroke-width="2"/>
<text x="76" y="722">v0.24.0</text>
<text x="186" y="722">v0.25.0</text>
<text x="296" y="722">the pure step this flow turns on</text>
</svg>
</div>
<figcaption>The run loop: <code>run</code> starts a detached loop that gathers events from files, calls the pure <code>step</code>, carries out its effects (git and checks, one headless call at a time, workers through <code>__exec</code>) and saves the batch, while the orchestrator session reaches it only through <code>wait</code> and <code>answer</code> on the state store.</figcaption>
</figure>

1. `git paw run` checks it can write the state folder, takes the run lock, starts the loop
   detached and returns its pid.
2. Each poll gathers events: exit files that appeared, inbox files, answered calls, new commits,
   request states, timeouts, and a wake (the wall clock moved further than the awake time).
3. For one event at a time, `step` returns the new batch and its effects.
4. The loop carries out the effects through the ports: provision, start or resume a worker
   through `__exec`, run a check, review, rebase, open a call, notify, integrate, push, record a
   landing. Headless orchestrator and reviewer calls run one at a time.
5. It saves the batch before the next event, so a restarted `run` goes on where it stopped.
6. A call goes to the attached orchestrator through `git paw wait`. With no answer in
   `answer_timeout`, the same prompt goes to the orchestrator role headless. Calls for the
   person never go headless.
7. The loop ends itself when nothing can move without the person; `add` or `answer` starts it
   again.

## The store

Everything lives under `$XDG_STATE_HOME/git-paw/<repo>/` (by default
`~/.local/state/git-paw/<repo>/`), folders `0700` and files `0600`, never written through a
symlink. Rules for every file:

- Every JSON file starts with `"version": 1`, and a git-paw that reads a higher number refuses,
  naming the file.
- Every JSON file is written to a temporary file, then fsynced and renamed, under
  `locks/state.lock`, held only for that write. Logs (`usage.jsonl`, `events.jsonl`, check and
  turn logs) are only appended to, a whole line at a time, so a reader following one sees whole
  lines. Locks are the OS's file locks, so a killed command leaves none.
- Files for the repository serve v0.24.0, which has no run; run folders sit under `runs/`.
- During a run only the loop writes task files. `add`, `instruct`, `remove` and `stop` each
  drop one request in the run's `inbox/`, which the loop reads on its next poll. `answer` writes
  the call's answer file with a create-only open, so the first answer wins and a later one is
  refused at once.

**For the repository, `<repo>/`**

| File | Written by | Holds |
|---|---|---|
| `repo.json` | the first command that writes state | the clone's canonical path, so `doctor` can tell a moved clone, and the logins that requests git-paw opened show as their author, which tell your branches from others' |
| `worktrees.json` | `provision`, `land` and `verify` (scratch worktrees), `clean`, `doctor --fix`; from v0.25.0 the loop and `remove` | per worktree: id, path, branch, type, purpose, who made it, whether git-paw created the branch, port slot, the `setup` it last ran with, the branch's tip when it was set up, and for a scratch one the pid of the command using it. Changed under its own lock, so worktrees set up at once keep their records and slots apart |
| `branches/<id>.json` | `land`, `clean`, `doctor --fix` | target, whether only its request told so, where `--into` sent it until it gets there, parent and parent tip, every branch it was stacked on, the tips git-paw pushed (the last 20), the one whose push nobody saw arrive, and whether the branch followed no remote copy before git-paw pushed it, the request (id, link, head, target, author, whether git-paw opened it), the last gate, a hold with its kind (`gate`, `conflict`, `other`), files, failed checks and next steps, the tip that landed and its request's head at that merge, the ids of merged requests, the remote tips git-paw force-pushed over, and when git-paw last changed its worktree. `clean` removes it, but keeps a landed branch's while the branch is there, an unlanded one is stacked on it or its remote copy is still to delete. `land` also makes one for a parent only another clone has, so `clean` can give it up |
| `land/<target>.journal.json` | `land`, before its first rebase | per branch: worktree, old tip, rebased tip and phase, so the next `land` or `doctor --fix` puts back what a killed one left. A branch with commits, edits or a rebase of your own since is never reset: git-paw marks its rebases in git's reflog as `git-paw rebase`, and undoes no other. The target's lock says whether that `land` still runs |
| `verify/<commit>.json`, `verify/<commit>/<check>.log` | `verify`, `land` | when the first command started, each check's result (pass, fail or timeout), time taken, the argument lists it ran with, and its output. `clean` drops those over 30 days old, except a followed branch's last gate |
| `landed.json` | `land`, and `clean` or `provision --remove --delete` for a merge they are the first to see; from v0.25.0 the loop | branch, task, tip, the tip before its rebase and the commit that rebase started after, target, whether that was its parent, how it landed and when. A child landed later is rebased without the ones of those it has |
| `starts.json` | `provision`, and `land` after a yes to its question or with `--base` | per branch: the commit its own work starts after, the branch it was made from, the tip that was true for and which line of the branch's log that was, and for an answer the target it was given for. A note goes with its branch: when git-paw deletes that, else with the next write |
| `given-up.json` | `clean` | each branch you gave up before it landed, with its tip then: a bare `land` in local mode leaves it out while it is there |
| `usage.jsonl` | `land`, one line per run that landed, opened or updated something | time, mode, branches landed, requests opened and updated |
| `notices.json` | any command | when each once-a-day warning was last shown |
| `v023-sessions.json` | `doctor --fix` | each v0.23.0 worktree's branch, path, CLI and session id |
| `locks/` | | `state.lock` for single writes, `target-<id>.lock` for a whole landing, one each for `worktrees.json`, `landed.json`, `given-up.json`, `starts.json` and git's exclude file while it is changed, `run.lock` (v0.25.0). A command waits up to a minute for a lock held for one write, and two seconds for a landing's |

**For each run, `<repo>/runs/<run>/` (v0.25.0)**

| File | Written by | Holds |
|---|---|---|
| `run.json` | the loop | its pid and start time, the last poll, awake and slept totals, the hooks-and-config baseline |
| `tasks/<id>.json` | the loop only | state and reason, branch, worktree, agent, session id, counters, awake time, usage, last check, findings |
| `tasks/<id>/` | the loop (brief), `__exec` (each turn's pid, log and exit file) | the brief and one set of files per turn |
| `calls/<id>.json`, `calls/<id>.answer.json` | the loop opens the call; `answer` writes the answer file with a create-only open, so the first answer wins | who it is for, the task, options, prompt, and the answer with who gave it and why |
| `lease.json` | `git paw wait` | the lease token and when the last `wait` ended |
| `inbox/` | `add`, `instruct`, `remove`, `stop` | one request per file |
| `instructions.json` | the loop | standing instructions |
| `events.jsonl` | the loop | one event or decision per line, with who decided and why |

The last `keep_runs` finished runs are kept, and `clean --all` removes them.

## Contracts

### A request's state

`[land] state` prints a JSON array, one object per request whose source branch is `{branch}`,
and `[]` when there is none; a single object is read as an array of one.

```json
[
  { "state": "open", "id": "412", "head": "9f2c1e…", "target": "main",
    "checks": "failing", "failing": ["test"], "conflicting": false,
    "review": "approved", "author": "octo", "fork": false,
    "url": "https://…" }
]
```

`state` (`open`, `merged` or `closed`) is required; every other field is optional. A
protection that needs a field the command doesn't print is off for that host. `doctor` reads the
`state` command, without running it, and names what is lost when `id`, `head`, `review`, `author`,
`fork` or `target` isn't in it; when a script prints the fields, it says it can't tell.

Requests git-paw already recorded as merged are dropped first (without ids, every merged request once
the branch is recorded as landed), and so are requests from a fork, unless it is the recorded one, or
the person's own login opened it from a commit git-paw pushed. git-paw then picks the branch's request in this order:

1. The request it recorded, by id or by the link `request` printed; if that request is gone, the
   branch is held, naming it.
2. Otherwise one whose head is a commit git-paw pushed for this branch: an open one first, then
   the newest.
3. Otherwise an open request whose head is in the local branch's history, or is its remote copy's tip when the local branch is only behind it, which git-paw adopts
   and records: one the person opened by hand after pushing the branch themselves.
4. For a host that gives no ids or heads, the only open request, or the only request.
5. With several left, the branch is held and they are listed. With none, `request` runs.

### The landing order

A branch is stacked on another when the other's tip is in its history and the other is ahead of the
base, or when it was made from the other or rebased onto it and that one still has those commits; its
parent is the nearest such branch, and a child always lands after its parent. One built on several, by
merging them, lands after all of them. Branches named land in the order named, moved only to keep a child
after its parent. A bare or `--all` land orders the rest by, in turn: no conflict with its target before a
conflict, fewer branches it collides with, fewer conflicting paths, then the branch name.

Two branches collide when one in-memory `git merge-tree --write-tree` of their tips conflicts in
a path that isn't a tick-only overlap in a `[land] ticks` file. Both changing a file that merges
cleanly is shown in the plan but not counted. The later of two colliding branches is marked
"needs a restack once the earlier branch merges".

### Reusing check results

A result is kept per commit and check, and counts only while the check's argument list and
`[verify] setup`'s are the ones it ran with. Editing one check's command reruns only that check;
no other config change reruns anything. A result isn't kept when files changed or appeared in the
worktree while the checks ran, or its commit is no longer the one checked out. `verify` runs where `land` would: in a branch's clean
worktree, refusing one with uncommitted changes or untracked files git doesn't ignore, or in a
scratch worktree for a branch checked out nowhere, so a result belongs to a commit and a new file an
agent never added can't sway it. Files git-paw puts in a worktree itself (env copies, shared links)
are kept out of `git status`, so they never count. Only `land <branch> --force` runs the checks with
untracked files there. git-paw's git and every command it runs start without the variables git sets
for hooks and aliases, such as `GIT_DIR`, so neither works on another repository by accident.

### Telling that a worktree is in use

In v0.24.0 a harness starts the agents and git-paw can't see them, so a bare `land` skips a
worktree that looks in use, and a named branch lands with a warning, but for git's index lock, or a
rebase or bisect stopped halfway, which skip it too (`clean` keeps a worktree for a process in it and
for a stopped rebase or bisect):

- another process of the person's, not git-paw or its children, has its working directory in the
  worktree: read from `/proc/<pid>/cwd` on Linux and from one `lsof -a -u <uid> -d cwd -F pcn`
  call on macOS;
- the worktree's index, its `HEAD` log or a file `git status` lists as changed or untracked was
  modified in the last two minutes, not counting git-paw's own rebases, restores and checks
  (ignored folders are never scanned, and git-paw reads status without refreshing the index, so
  looking never counts as a change);
- git's index lock is there.

When the process lookup fails, the other two checks still apply and the output says so. This is
the only per-OS code in v0.24.0, and it sits in `adapters/`.

## Exit codes

| Code | Meaning |
|---|---|
| `0` | Done. A `land` whose only branches left wait for a parent's request to merge also exits `0`. |
| `1` | Error, including `config check --strict` failing on a warning, and a `land` refused after it landed or tried a branch. |
| `2` | Nothing attempted: a refused config, a declined plan prompt, every branch left out or skipped as in use, a removed command, a missing role. |
| `3` | Ran but stopped short: a held branch or task, a branch skipped as in use or at a no to rewriting its remote copy, a named branch left out beside one that was tried, something `clean` kept that should have gone, a failed `verify` check (a failure the base shares says `base broken`). |
| `4` | `git paw wait` only: something needs the orchestrator (v0.25.0). |
| `129`, `130`, `143` | `land` or `verify` stopped by `SIGHUP`, Ctrl-C or `SIGTERM`: `land` puts back what it rebased first, `verify` removes its scratch worktree. |

## Requirements

- Linux and macOS; Windows through WSL. The code relies on Unix process groups, signals and
  atomic renames.
- git 2.38 or newer, for `git merge-tree --write-tree`. `doctor` checks it, and every command
  refuses an older git, naming the version found.
- Dependencies: clap with clap_complete, serde, serde_json, toml, signal-hook, which
  catches Ctrl-C, `SIGTERM` and `SIGHUP` so `land` can put back what it rebased, and libc, which
  signal-hook already pulls in, to stop a timed-out check's whole process group. Prompts, colour,
  `PATH` lookup, globs, timestamps and the fixed hash in `<repo>` are small helpers. `regex`
  comes in with v0.25.0, for `outcome` and `open` patterns.
