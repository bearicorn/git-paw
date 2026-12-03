//! Tmux command and session assembly.
//!
//! The [`TmuxCommand`]/[`TmuxSession`] model, the [`TmuxSessionBuilder`], and
//! the supervisor/agent command builders. This is the builder + dry-run
//! surface: pure argv assembly plus the `execute`/`command_strings` methods on
//! a built session.

use crate::command_runner::{CommandRunner, RealCommandRunner};
use crate::error::PawError;

/// How the session executor reacts to a command's non-zero exit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FailureMode {
    /// Abort the build and propagate the error.
    Fatal,
    /// Warn on stderr naming the invocation, then continue. Used for the
    /// border-affordance `set-option` invocations, which older tmux versions
    /// may not recognise (design D4) — the user asked for that styling, so a
    /// silent drop would be surprising.
    Warn,
    /// Continue silently. Used for commands the user never asked for
    /// individually and that have no visible effect of their own, where a
    /// per-pane warning on every launch would be noise rather than signal.
    Silent,
}

/// A single tmux CLI invocation, stored as its argument list.
///
/// Can be inspected as a string (for dry-run / testing) or executed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TmuxCommand {
    args: Vec<String>,
    /// What a non-zero exit means for the build.
    on_failure: FailureMode,
}

impl TmuxCommand {
    /// Create a new tmux command from the given arguments. Its failure aborts
    /// the build.
    fn new(args: &[&str]) -> Self {
        Self {
            args: args.iter().map(|&s| s.to_owned()).collect(),
            on_failure: FailureMode::Fatal,
        }
    }

    /// Create a "soft" tmux command whose failure is non-fatal.
    ///
    /// On a non-zero exit (e.g. an option unsupported by an older tmux), the
    /// session executor emits a stderr warning naming the failed invocation
    /// and continues with the remaining commands. See [`TmuxSession::execute`].
    fn new_soft(args: &[&str]) -> Self {
        Self {
            args: args.iter().map(|&s| s.to_owned()).collect(),
            on_failure: FailureMode::Warn,
        }
    }

    /// Create a best-effort tmux command whose failure is ignored silently.
    ///
    /// For commands that are git-paw's own bookkeeping rather than something
    /// the user configured: a build on a tmux too old to support them still
    /// works, just with less information available, and warning once per pane
    /// on every launch would bury the warnings that matter.
    fn new_best_effort(args: &[&str]) -> Self {
        Self {
            args: args.iter().map(|&s| s.to_owned()).collect(),
            on_failure: FailureMode::Silent,
        }
    }

    /// Return a human-readable command string (e.g. `tmux new-session -d -s paw-proj`).
    // Not called by production code — used by `TmuxSession::command_strings()` for
    // dry-run contract tests that verify the commands shown to users via `--dry-run`.
    pub fn as_command_string(&self) -> String {
        format!("tmux {}", self.args.join(" "))
    }

    /// Execute the command against the live tmux server through `runner`.
    ///
    /// Behaviour is unchanged from the previous inline
    /// `Command::new("tmux")…output()`: on success the captured stdout is
    /// returned as UTF-8; on a non-zero exit the trimmed stderr becomes a
    /// [`PawError::TmuxError`]. Routing through the [`CommandRunner`] seam lets
    /// tests assert the exact argv and script success/failure without a live
    /// tmux server.
    fn execute(&self, runner: &dyn CommandRunner) -> Result<String, PawError> {
        let args: Vec<&str> = self.args.iter().map(String::as_str).collect();
        let output = runner
            .run("tmux", &args)
            .map_err(|e| PawError::TmuxError(format!("failed to run tmux: {e}")))?;

        if output.success {
            String::from_utf8(output.stdout)
                .map_err(|e| PawError::TmuxError(format!("invalid utf-8 in tmux output: {e}")))
        } else {
            let stderr = String::from_utf8_lossy(&output.stderr);
            Err(PawError::TmuxError(stderr.trim().to_owned()))
        }
    }
}

/// Specification for a single pane: which branch/worktree to `cd` into and which CLI to run.
#[derive(Debug, Clone, Default)]
pub struct PaneSpec {
    /// Branch name (e.g. `feat/auth`). Used for the pane title.
    pub branch: String,
    /// Absolute path to the git worktree directory.
    pub worktree: String,
    /// The CLI command to execute inside the pane.
    pub cli_command: String,
}

/// Push the five border-affordance `set-option` invocations onto `commands`,
/// scoped to `session` (`-t <session>`, never the server or other windows).
///
/// The options give git-paw-managed sessions heavier, labelled, and
/// active-highlighted pane borders so the supervisor↔agent boundary is
/// visually distinct (see `supervisor-pane-affordances` spec):
///
/// - `pane-border-lines double` — `═║` double-line borders (tmux 3.2+) that
///   read as a stronger row separator than single/heavy lines. tmux has no
///   inter-pane margin/padding (panes tile flush), so the divider weight plus
///   the label bar below are the only levers for perceived separation.
/// - `pane-border-style fg=colour238` — dim inactive borders
/// - `pane-active-border-style fg=colour45,bold` — focused pane pops
/// - `pane-border-status top` — label strip above each pane
/// - `pane-border-format '#[fg=colour39,bold,reverse] #{pane_index}: #{?#{@paw_role},#{@paw_role},#{pane_title}} #[default]'`
///   — a reverse-video colored label *bar* per pane (reads as a header chip,
///   not plain text on the line), preferring the git-paw-set `@paw_role` pane
///   option over `#{pane_title}`. The format prefers `@paw_role` because the
///   agent CLI emits OSC title escape sequences that overwrite `#{pane_title}`
///   with its current activity; the pane-scoped `@paw_role` option (set by
///   [`push_pane_title`]) is not clobbered, so the role label survives. A pane
///   without `@paw_role` (e.g. a user-created pane) falls back to `#{pane_title}`.
///
/// With `NO_COLOR` set in the session environment (copied there from
/// git-paw's own at launch) the styles carry attributes only:
/// `pane-border-style default`, `pane-active-border-style bold` and a
/// `#[bold,reverse]` label bar, so the focused pane stays distinct without
/// colour.
///
/// Each is queued as a *soft* command: a non-zero exit on an older tmux that
/// lacks the option produces a stderr warning and the build continues (D4).
fn push_border_affordances(
    commands: &mut Vec<TmuxCommand>,
    session: &str,
    env_vars: &[(String, String)],
) {
    let no_color = no_color_entry(env_vars).is_some();
    let (border, active, label) = if no_color {
        ("default", "bold", "#[bold,reverse]")
    } else {
        (
            "fg=colour238",
            "fg=colour45,bold",
            "#[fg=colour39,bold,reverse]",
        )
    };
    let format = format!(
        "{label} #{{pane_index}}: #{{?#{{@paw_role}},#{{@paw_role}},#{{pane_title}}}} #[default]"
    );
    for (option, value) in [
        ("pane-border-lines", "double"),
        ("pane-border-style", border),
        ("pane-active-border-style", active),
        ("pane-border-status", "top"),
        ("pane-border-format", format.as_str()),
    ] {
        commands.push(TmuxCommand::new_soft(&[
            "set-option",
            "-t",
            session,
            option,
            value,
        ]));
    }
}

/// `set-environment -r` for the orchestrator actor marker: every pane created
/// after it starts without `GIT_PAW_ACTOR`, even on a tmux server whose
/// global environment carries it, so an agent's commits are always published.
fn unset_actor_marker(session_name: &str) -> [&str; 5] {
    [
        "set-environment",
        "-t",
        session_name,
        "-r",
        crate::agents::ACTOR_ENV,
    ]
}

/// The `NO_COLOR` entry of `env_vars` when it asks for no colour.
fn no_color_entry(env_vars: &[(String, String)]) -> Option<&(String, String)> {
    env_vars.iter().find(|(key, value)| {
        key == crate::terminal_env::NO_COLOR
            && crate::terminal_env::no_color_requested(Some(std::ffi::OsStr::new(value)))
    })
}

/// `new-session` arguments that start pane 0's process with `NO_COLOR` already
/// set. `set-environment` only reaches processes started after it, and pane 0
/// starts with the session, so on a tmux server that was already running
/// without `NO_COLOR` the dashboard would otherwise never see it.
fn new_session_no_color_args(env_vars: &[(String, String)]) -> Vec<String> {
    no_color_entry(env_vars)
        .map(|(key, value)| vec!["-e".to_string(), format!("{key}={value}")])
        .unwrap_or_default()
}

/// Stops shell startup prompts, such as oh-my-zsh's update prompt, from eating
/// the first keystroke of a pane's launch command; shells that ignore these
/// variables are unaffected.
const SHELL_PROMPT_SUPPRESSION: [&str; 2] = ["DISABLE_AUTO_UPDATE", "DISABLE_UPDATE_PROMPT"];

/// `new-session` arguments that set [`SHELL_PROMPT_SUPPRESSION`] before pane
/// 0's process starts.
const NEW_SESSION_PROMPT_SUPPRESSION_ARGS: [&str; 4] = [
    "-e",
    "DISABLE_AUTO_UPDATE=true",
    "-e",
    "DISABLE_UPDATE_PROMPT=true",
];

/// What the placeholder pane 0 of [`build_agentless_session`] runs: a no-op
/// that outlives any launch, executed directly rather than through a shell.
const PLACEHOLDER_COMMAND: [&str; 2] = ["sleep", "2147483647"];

/// Queue the session-environment entries that carry
/// [`SHELL_PROMPT_SUPPRESSION`] to every pane started after the session (the
/// `new-session -e` flags only reach pane 0's first process).
fn push_shell_prompt_suppression(commands: &mut Vec<TmuxCommand>, session_name: &str) {
    for key in SHELL_PROMPT_SUPPRESSION {
        commands.push(TmuxCommand::new(&[
            "set-environment",
            "-t",
            session_name,
            key,
            "true",
        ]));
    }
}

/// Queue the pane-title invocations that label a pane. The title is the pane's
/// role or branch id (`supervisor`, `dashboard`, or e.g. `feat/foo`).
///
/// Two commands are queued:
/// - `select-pane -T <title>` sets `#{pane_title}` (the OSC-style title). It
///   renders in the `pane-border-format` strip configured by
///   [`push_border_affordances`], so it is queued only when
///   `border_affordances` is enabled — it is purely visual.
/// - `set-option -p @paw_role <title>` sets a pane-scoped user option. It is
///   queued **unconditionally**: it has no visual effect on its own (only the
///   border format renders it), and the agent-pane liveness probe
///   ([`crate::tmux::session_liveness_for`]) identifies coding-agent panes by
///   it. Gating it on border affordances would leave an affordances-off
///   session with no way to tell an agent pane from the dashboard except its
///   index — and pane indices shift when `git paw pause` kills the dashboard
///   pane, which made a live session read as "agent panes exited".
///
/// Both carry the same label, but the agent CLI overwrites `#{pane_title}` via
/// its own OSC title escape sequences as it works, so the `select-pane -T`
/// value does not survive. The pane-scoped `@paw_role` option is git-paw's and
/// is never clobbered, so the border-format prefers it (see
/// [`push_border_affordances`]) and the role label stays stable for the life
/// of the pane.
fn push_pane_title(
    commands: &mut Vec<TmuxCommand>,
    border_affordances: bool,
    target: &str,
    title: &str,
) {
    if border_affordances {
        commands.push(TmuxCommand::new(&[
            "select-pane",
            "-t",
            target,
            "-T",
            title,
        ]));
    }
    // Pane-scoped user option: stable, not clobbered by the CLI's OSC title
    // sequences. The border-format prefers this over `#{pane_title}`, and the
    // liveness probe classifies panes by it.
    //
    // Best-effort rather than warn-on-failure: `set-option -p` needs tmux 3.0,
    // and this runs once per pane on every launch, `git paw add` and recovery.
    // Warning there would print a line per pane on every start — including for
    // users who disabled affordances and asked for nothing of the sort — to
    // report a degradation they cannot act on (the probe falls back to pane
    // positions by itself). The affordances the user *did* configure still
    // warn.
    commands.push(TmuxCommand::new_best_effort(&[
        "set-option",
        "-p",
        "-t",
        target,
        "@paw_role",
        title,
    ]));
}

/// `s` with tmux's format (`#`) and `strftime` (`%`) characters doubled, so
/// a command tmux expands before running reads them literally.
pub(crate) fn escape_format(s: &str) -> String {
    s.replace('#', "##").replace('%', "%%")
}

/// A fully-resolved tmux session ready to execute or inspect.
#[derive(Debug)]
pub struct TmuxSession {
    /// The resolved session name (e.g. `paw-myproject` or `paw-myproject-2`).
    pub name: String,
    commands: Vec<TmuxCommand>,
}

impl TmuxSession {
    /// Execute all accumulated tmux commands against the live tmux server.
    ///
    /// Soft commands (the border affordances) that fail produce a stderr
    /// warning naming the failed invocation and do not abort the build; any
    /// other command failure propagates as an error.
    pub fn execute(&self) -> Result<(), PawError> {
        self.execute_via(&RealCommandRunner)
    }

    /// [`execute`](Self::execute) through an injected runner, so the terminal
    /// backend's argv is assertable without a live tmux server.
    pub(crate) fn execute_via(&self, runner: &dyn CommandRunner) -> Result<(), PawError> {
        self.execute_with(|cmd| cmd.execute(runner).map(|_| ()), |w| eprintln!("{w}"))
    }

    /// Run a session-creating command list through `runner`, owning what it
    /// creates: the first command creates the session, and when a later
    /// command fails the session is killed before the error is returned, so
    /// no half-built session is left running agents. When the creating
    /// command itself fails nothing is killed — the session of that name, if
    /// any, belongs to someone else (a concurrent `start` that won the name).
    pub(crate) fn execute_creating_via(&self, runner: &dyn CommandRunner) -> Result<(), PawError> {
        let Some((create, rest)) = self.commands.split_first() else {
            return Ok(());
        };
        create.execute(runner)?;
        let result = Self::run_each(
            rest,
            |cmd| cmd.execute(runner).map(|_| ()),
            |w| eprintln!("{w}"),
        );
        if result.is_err() {
            let _ = runner.run("tmux", &["kill-session", "-t", &self.name]);
        }
        result
    }

    /// A session handle with no queued commands, for queueing follow-up
    /// commands (a `pipe-pane`) against a session that already exists.
    pub(crate) fn empty(name: &str) -> Self {
        Self {
            name: name.to_string(),
            commands: Vec::new(),
        }
    }

    /// Run every queued command via `run`, routing non-fatal warnings to
    /// `warn`. Pulled out of [`execute`](Self::execute) so the soft-failure
    /// contract (warn + continue for soft commands, abort for the rest) can be
    /// exercised without a live tmux server.
    pub(crate) fn execute_with<R, W>(&self, run: R, warn: W) -> Result<(), PawError>
    where
        R: FnMut(&TmuxCommand) -> Result<(), PawError>,
        W: FnMut(String),
    {
        Self::run_each(&self.commands, run, warn)
    }

    /// [`execute_with`](Self::execute_with) over a slice of the commands.
    fn run_each<R, W>(commands: &[TmuxCommand], mut run: R, mut warn: W) -> Result<(), PawError>
    where
        R: FnMut(&TmuxCommand) -> Result<(), PawError>,
        W: FnMut(String),
    {
        for cmd in commands {
            if let Err(e) = run(cmd) {
                match cmd.on_failure {
                    FailureMode::Fatal => return Err(e),
                    FailureMode::Warn => warn(format!(
                        "warning: tmux option not supported: {} ({e})",
                        cmd.args.join(" ")
                    )),
                    FailureMode::Silent => {}
                }
            }
        }
        Ok(())
    }

    /// Return all commands as human-readable strings (for dry-run / testing).
    // Not called by production code — used by unit tests as the dry-run contract
    // surface to verify the tmux commands shown to users via `--dry-run`.
    pub fn command_strings(&self) -> Vec<String> {
        self.commands
            .iter()
            .map(TmuxCommand::as_command_string)
            .collect()
    }

    /// Queue a `pipe-pane` command that records the pane's output into
    /// `log_path` through `exe`'s hidden `__record` subcommand.
    ///
    /// Appends `tmux pipe-pane -o -t <pane_target> "<exe> __record <log_path>
    /// --cols #{pane_width} --rows #{pane_height}"` to the command queue.
    /// Should be called after the pane has been created.
    ///
    /// tmux runs the argument through `/bin/sh -c`, so both paths are
    /// shell-quoted ([`crate::domain::shell_quote`]): a path with a space
    /// would otherwise split into two shell words. tmux first expands the
    /// argument as a format and through `strftime`, which is what fills in
    /// the pane's size, so each path's `#` and `%` are doubled to stay
    /// literal.
    pub fn pipe_pane(
        &mut self,
        pane_target: &str,
        exe: &std::path::Path,
        log_path: &std::path::Path,
    ) -> &mut Self {
        let word = |path: &std::path::Path| {
            escape_format(&crate::domain::shell_quote(&path.display().to_string()))
        };
        self.commands.push(TmuxCommand::new(&[
            "pipe-pane",
            "-o",
            "-t",
            pane_target,
            &format!(
                "{} __record {} --cols #{{pane_width}} --rows #{{pane_height}}",
                word(exe),
                word(log_path)
            ),
        ]));
        self
    }

    /// Queue a command to reapply the tiled layout after any resize operation.
    ///
    /// This ensures that the layout remains consistent even when tmux windows
    /// are resized from unattached clients. Should be called after any operation
    /// that might affect window dimensions.
    pub fn reapply_tiled_layout(&mut self, session_name: &str) -> &mut Self {
        self.commands.push(TmuxCommand::new(&[
            "select-layout",
            "-t",
            session_name,
            "tiled",
        ]));
        self
    }

    /// Queue a command to apply the main-horizontal layout for dashboard sessions.
    ///
    /// This layout puts the dashboard pane in a full-width row at the top,
    /// with worktree panes tiled below. Should be used when a dashboard pane
    /// is present (pane 0) and worktree panes follow.
    pub fn apply_dashboard_layout(&mut self, session_name: &str) -> &mut Self {
        self.commands.push(TmuxCommand::new(&[
            "select-layout",
            "-t",
            session_name,
            "main-horizontal",
        ]));
        self
    }
}

/// Builder that accumulates tmux operations for creating and configuring a session.
///
/// Can either execute operations against a live tmux server or return them
/// as command strings for testing and dry-run.
///
/// # Examples
///
/// ```no_run
/// use git_paw::tmux::{TmuxSessionBuilder, PaneSpec};
///
/// let session = TmuxSessionBuilder::new("my-project")
///     .add_pane(PaneSpec {
///         branch: "feat/auth".into(),
///         worktree: "/tmp/my-project-feat-auth".into(),
///         cli_command: "claude".into(),
///     })
///     .mouse_mode(true)
///     .build()?;
///
/// // Dry-run: inspect commands
/// for cmd in session.command_strings() {
///     println!("{cmd}");
/// }
///
/// // Or execute for real
/// session.execute()?;
/// # Ok::<(), git_paw::error::PawError>(())
/// ```
#[derive(Debug)]
pub struct TmuxSessionBuilder {
    project_name: String,
    panes: Vec<PaneSpec>,
    mouse_mode: bool,
    border_affordances: bool,
    session_name_override: Option<String>,
    env_vars: Vec<(String, String)>,
    has_dashboard: bool,
    grid: crate::surface::GridSettings,
}

impl TmuxSessionBuilder {
    /// Create a new builder for the given project name.
    ///
    /// The session will be named `paw-<project_name>` unless overridden
    /// with [`session_name`](Self::session_name).
    pub fn new(project_name: &str) -> Self {
        Self {
            project_name: project_name.to_owned(),
            panes: Vec::new(),
            mouse_mode: true,
            border_affordances: true,
            session_name_override: None,
            env_vars: Vec::new(),
            has_dashboard: false,
            grid: crate::surface::GridSettings::default(),
        }
    }

    /// Override the session name instead of deriving it from the project name.
    ///
    /// Use this with [`resolve_session_name`] to handle name collisions.
    #[must_use]
    pub fn session_name(mut self, name: String) -> Self {
        self.session_name_override = Some(name);
        self
    }

    /// Add a pane that will `cd` into the worktree and run the CLI command.
    #[must_use]
    pub fn add_pane(mut self, spec: PaneSpec) -> Self {
        self.panes.push(spec);
        self
    }

    /// Make `spec` the session's dashboard: pane 0, the full-width top row
    /// above the agent grid.
    ///
    /// The top row is decided by this call alone, never by a pane's branch
    /// name, so a coding agent whose branch is literally `dashboard` added
    /// through [`add_pane`](Self::add_pane) is an ordinary agent pane.
    #[must_use]
    pub fn dashboard(mut self, spec: PaneSpec) -> Self {
        self.panes.insert(0, spec);
        self.has_dashboard = true;
        self
    }

    /// Enable or disable mouse mode for the session (default: `true`).
    ///
    /// When enabled, users can click to switch panes, drag borders to resize,
    /// and scroll. This is set per-session and does not affect other tmux sessions.
    #[must_use]
    pub fn mouse_mode(mut self, enabled: bool) -> Self {
        self.mouse_mode = enabled;
        self
    }

    /// Enable or disable the border affordances for the session (default:
    /// `true`).
    ///
    /// When enabled, the session receives heavy borders, dim/active border
    /// styling, and a per-pane label strip, and each pane's title is set to
    /// its role/branch id. When disabled, none of these `set-option` or
    /// `select-pane -T` invocations are emitted and the session inherits the
    /// user's default tmux styling. Driven by `[layout].border_affordances`.
    #[must_use]
    pub fn border_affordances(mut self, enabled: bool) -> Self {
        self.border_affordances = enabled;
        self
    }

    /// Set the agent-grid settings (cap and columns per row) the session is
    /// built with. Defaults to [`GridSettings::default`](crate::surface::GridSettings).
    #[must_use]
    pub fn grid(mut self, grid: crate::surface::GridSettings) -> Self {
        self.grid = grid;
        self
    }

    /// Set a session-level environment variable.
    ///
    /// The resulting `tmux set-environment -t <session> <key> <value>` command
    /// is emitted before any `send-keys` commands so all panes inherit it.
    #[must_use]
    pub fn set_environment(mut self, key: &str, value: &str) -> Self {
        self.env_vars.push((key.to_owned(), value.to_owned()));
        self
    }

    /// Build the full sequence of tmux commands without executing anything.
    ///
    /// Returns a [`TmuxSession`] that can be executed or inspected.
    /// Returns an error if no panes have been added.
    #[allow(clippy::too_many_lines)]
    pub fn build(self) -> Result<TmuxSession, PawError> {
        if self.panes.is_empty() {
            return Err(PawError::TmuxError(
                "cannot create a session with no panes".to_owned(),
            ));
        }

        // An override carries a name already resolved through `SessionName`
        // (see `resolve_session_name`); otherwise derive it here so a project
        // directory named `my.app` or `My Project` still yields a valid tmux
        // target.
        let session_name = self.session_name_override.unwrap_or_else(|| {
            crate::domain::SessionName::from_project(&self.project_name).into_string()
        });
        let mut commands = Vec::new();

        // 1. Create detached session (pane 0 is implicit).
        // Use -c to set pane 0's working directory directly, avoiding a race
        // condition where send-keys fires before the shell is ready.
        // -x/-y give tmux explicit dimensions so it can start without an
        // attached client — required in non-TTY environments (CI, integration
        // tests). The user's real terminal resizes the session on attach.
        let first_worktree = &self.panes[0].worktree;
        let no_color_args = new_session_no_color_args(&self.env_vars);
        let mut new_session = vec![
            "new-session",
            "-d",
            "-s",
            &session_name,
            "-x",
            "480",
            "-y",
            "140",
        ];
        new_session.extend(NEW_SESSION_PROMPT_SUPPRESSION_ARGS);
        new_session.extend(no_color_args.iter().map(String::as_str));
        new_session.extend(["-c", first_worktree.as_str()]);
        commands.push(TmuxCommand::new(&new_session));
        commands.push(TmuxCommand::new(&unset_actor_marker(&session_name)));

        // 2. Pin default-size globally so subsequent split-window operations
        // have a fallback size context. On Linux tmux 3.4+, `-x/-y` on
        // new-session alone is insufficient — subsequent splits still fail
        // with `size missing` because the per-session dimensions aren't
        // propagated to the layout engine when no client is attached.
        // set-option requires a running server (new-session above starts it).
        commands.push(TmuxCommand::new(&[
            "set-option",
            "-g",
            "default-size",
            "480x140",
        ]));
        push_shell_prompt_suppression(&mut commands, &session_name);

        // 2. Mouse mode
        if self.mouse_mode {
            commands.push(TmuxCommand::new(&[
                "set-option",
                "-t",
                &session_name,
                "mouse",
                "on",
            ]));
        }

        // 3. Border affordances — heavy borders, dim/active styling, and the
        //    per-pane label strip. Gated by `border_affordances`; when off the
        //    session inherits the user's default tmux styling.
        if self.border_affordances {
            push_border_affordances(&mut commands, &session_name, &self.env_vars);
        }

        // 4. Session-level environment variables (before any send-keys)
        for (key, value) in &self.env_vars {
            commands.push(TmuxCommand::new(&[
                "set-environment",
                "-t",
                &session_name,
                key,
                value,
            ]));
        }

        // Pane 0 is the first agent, and its shell started with the session,
        // before the actor marker was unset: restart it so it starts from the
        // session environment set above, without `GIT_PAW_ACTOR`.
        if !self.has_dashboard {
            commands.push(TmuxCommand::new(&[
                "respawn-pane",
                "-k",
                "-t",
                &format!("{session_name}:0.0"),
            ]));
        }

        // 5. First pane — already exists as pane 0 (directory set by -c above).
        //    The title is the pane's role/branch id (not the CLI command) so it
        //    reads cleanly in the label strip configured above.
        let first = &self.panes[0];
        let pane_target = format!("{session_name}:0.0");
        push_pane_title(
            &mut commands,
            self.border_affordances,
            &pane_target,
            &first.branch,
        );
        commands.push(TmuxCommand::new(&[
            "send-keys",
            "-t",
            &pane_target,
            &first.cli_command,
            "Enter",
        ]));

        // 6. The remaining panes — the agent grid, identical to the one
        //    `build_supervisor_session` builds, so every pane-less session has
        //    one layout (`tmux-orchestration`: "Every pane-less session uses
        //    the agent grid"). A dashboard, when present, is pane 0 and
        //    becomes the full-width top row; without one the agent rows start
        //    at pane 0 and share the full height. The whole-window
        //    `select-layout tiled` / `main-horizontal` layouts are NOT used:
        //    neither can be re-tiled incrementally for `add` / `remove`, and
        //    `select-layout` reorders pane indices unpredictably.
        let has_top_row = self.has_dashboard;
        let agents = if has_top_row {
            &self.panes[1..]
        } else {
            &self.panes[..]
        };
        // The cap is the launching command's to check; recovery rebuilds a
        // recorded session past a since-lowered cap.
        let layout = self.grid.layout(agents.len(), has_top_row);
        push_agent_grid(
            &mut commands,
            &session_name,
            agents,
            layout,
            self.border_affordances,
            false,
        );

        Ok(TmuxSession {
            name: session_name,
            commands,
        })
    }
}

/// Builds the argv for `tmux send-keys` that injects `text` into
/// `<session_name>:0.<pane_index>` literally (`-l`) and *without* a trailing
/// `Enter` key.
///
/// Pulled out as a free function so the manual-mode boot-block injection in
/// `commands::start::start` and tests share a single source of truth: the call must be
/// `send-keys -l -t <target> <text>` (the `-l` flag must come *before* `-t`,
/// otherwise tmux parses it as a key spec rather than the literal flag).
pub fn build_boot_inject_args(session_name: &str, pane_index: usize, text: &str) -> Vec<String> {
    vec![
        "send-keys".to_string(),
        "-l".to_string(),
        "-t".to_string(),
        format!("{session_name}:0.{pane_index}"),
        text.to_string(),
    ]
}

/// Build the tmux commands that materialise the supervised pane layout
/// (`tmux-orchestration`, *Supervisor-mode pane layout*).
///
/// Pane ordering:
///
/// - Pane 0: dashboard, the full-width top row
/// - Panes 1..N: coding agents, row-major (left-to-right, top-to-bottom),
///   up to `layout.agents_per_row` columns per row
///
/// No pane runs an orchestrator CLI: the orchestrator drives from outside the
/// session.
///
/// Sequence:
///
/// 1. `new-session -d -c <repo root>` creates pane 0 (dashboard).
/// 2. `split-window -v -l <bottom_pct> -c <first worktree>` on pane 0 creates
///    the full-width agent area as pane 1, born in the first agent's
///    worktree.
/// 3. For each subsequent agent: `split-window -h` within the current row to
///    add a sibling, or a full-width `split-window -v -f` to start a new row —
///    every split carries `-c <that agent's worktree>`.
/// 4. Final pass: `resize-pane -t <pane> -y <pct>%` enforces the height
///    proportions from the layout table.
///
/// `select-layout` and `swap-pane` are intentionally avoided here — neither
/// preserves the predictable pane-index ordering the rest of the system
/// relies on.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
pub fn build_supervisor_session(
    project_name: &str,
    session_name_override: Option<String>,
    dashboard: &PaneSpec,
    agents: &[PaneSpec],
    layout: crate::surface::SupervisorLayout,
    mouse_mode: bool,
    border_affordances: bool,
    env_vars: &[(String, String)],
) -> Result<TmuxSession, PawError> {
    let session_name = session_name_override
        .unwrap_or_else(|| crate::domain::SessionName::from_project(project_name).into_string());
    let mut commands: Vec<TmuxCommand> = Vec::new();

    let push = |cmds: &mut Vec<TmuxCommand>, parts: &[&str]| {
        cmds.push(TmuxCommand::new(parts));
    };

    // 1. Create the detached session with pane 0 = dashboard, at the repo root.
    // -x/-y give tmux explicit dimensions so it can start without an attached
    // client (required in non-TTY environments like CI). The real terminal
    // resizes the session on attach.
    let no_color_args = new_session_no_color_args(env_vars);
    let mut new_session = vec![
        "new-session",
        "-d",
        "-s",
        &session_name,
        "-x",
        "480",
        "-y",
        "140",
    ];
    new_session.extend(NEW_SESSION_PROMPT_SUPPRESSION_ARGS);
    new_session.extend(no_color_args.iter().map(String::as_str));
    new_session.extend(["-c", dashboard.worktree.as_str()]);
    push(&mut commands, &new_session);
    push(&mut commands, &unset_actor_marker(&session_name));

    // 2. Pin default-size globally so subsequent split-window operations
    // have a fallback size context. On Linux tmux 3.4+, `-x/-y` on
    // new-session alone is insufficient — subsequent splits fail with
    // `size missing` because the per-session dimensions aren't propagated
    // to the layout engine when no client is attached.
    push(
        &mut commands,
        &["set-option", "-g", "default-size", "480x140"],
    );

    push_shell_prompt_suppression(&mut commands, &session_name);

    // 2. Mouse + pane border config.
    if mouse_mode {
        push(
            &mut commands,
            &["set-option", "-t", &session_name, "mouse", "on"],
        );
    }
    if border_affordances {
        push_border_affordances(&mut commands, &session_name, env_vars);
    }

    // 3. Session-level environment variables (before any send-keys).
    for (key, value) in env_vars {
        push(
            &mut commands,
            &["set-environment", "-t", &session_name, key, value],
        );
    }

    // 4. Title the dashboard (pane 0) and run its command. Clear the input
    // line first (W2-2): a stray shell-startup prompt or buffered keystroke
    // could otherwise corrupt the leading character of the command. `C-u` on
    // a clean prompt is a no-op.
    let dashboard_target = format!("{session_name}:0.0");
    push_pane_title(
        &mut commands,
        border_affordances,
        &dashboard_target,
        &dashboard.branch,
    );
    push(
        &mut commands,
        &["send-keys", "-t", &dashboard_target, "C-u"],
    );
    push(
        &mut commands,
        &[
            "send-keys",
            "-t",
            &dashboard_target,
            &dashboard.cli_command,
            "Enter",
        ],
    );

    // 5. Populate the agent grid, and 6. the final per-row resize pass. Shared
    //    with the bare builder (`TmuxSessionBuilder::build`) so every
    //    pane-less session gets the same geometry, and with the add / remove
    //    re-tile path via `push_supervisor_resize_pass` so an incrementally
    //    re-tiled grid matches a start-time grid of the same agent count.
    push_agent_grid(
        &mut commands,
        &session_name,
        agents,
        layout,
        border_affordances,
        true,
    );

    Ok(TmuxSession {
        name: session_name,
        commands,
    })
}

/// Emit the agent-grid splits for `agents` plus the per-row `resize-pane`
/// pass, for the session whose pane 0 already exists.
///
/// Pane 0 is the full-width top row (the dashboard) when `layout.has_top_row`,
/// in which case the first agent is split off it and the agents run from pane
/// one. Without a top row pane 0 IS the first agent — already titled and
/// launched by the caller — so this emits splits for the remaining agents only
/// and the agent rows share the whole window height.
///
/// Within a row each agent is a `split-window -h` off its predecessor; each
/// new row is a full-width `split-window -v -f` off the immediately preceding
/// pane (the last pane so far). tmux inserts a split's new pane right after
/// its target in the window's pane list, so splitting off the last pane keeps
/// every agent's pane index equal to its computed index; splitting a new row
/// off the previous row's FIRST pane would insert it mid-row and shift every
/// later pane by one, misrouting each later `send-keys` (GP-81). `-f` makes
/// the row span the full window width, so it is a real row rather than a
/// half of the last pane. Every split carries `-c <that agent's worktree>` so
/// the pane's shell starts there rather than racing a `cd <worktree> && <cli>`
/// chain. `select-layout` and `swap-pane` are intentionally avoided — neither
/// preserves the predictable pane-index ordering the rest of the system relies
/// on.
///
/// `clear_input` sends `C-u` before each launch command (W2-2: a stray
/// shell-startup prompt could otherwise eat the command's leading character).
fn push_agent_grid(
    commands: &mut Vec<TmuxCommand>,
    session_name: &str,
    agents: &[PaneSpec],
    layout: crate::surface::SupervisorLayout,
    border_affordances: bool,
    clear_input: bool,
) {
    if agents.is_empty() {
        return;
    }

    let first_agent = usize::from(layout.has_top_row);

    let launch = |commands: &mut Vec<TmuxCommand>, pane_idx: usize, spec: &PaneSpec| {
        let pane_target = format!("{session_name}:0.{pane_idx}");
        push_pane_title(commands, border_affordances, &pane_target, &spec.branch);
        if clear_input {
            commands.push(TmuxCommand::new(&["send-keys", "-t", &pane_target, "C-u"]));
        }
        commands.push(TmuxCommand::new(&[
            "send-keys",
            "-t",
            &pane_target,
            &spec.cli_command,
            "Enter",
        ]));
    };

    if layout.has_top_row {
        // Split the top row vertically -> the full-width agent area becomes
        // pane 1, born in the first agent's worktree.
        //
        // Use `-l <N>%` (the modern tmux 3.1+ form) instead of the deprecated
        // `-p <N>`. On Linux tmux 3.4 (Ubuntu 24.04 apt-package), `-p`
        // resolves the percentage against the parent pane's laid-out size,
        // which is empty on a detached server with no attached client — tmux
        // bails with `cmd-split-window.c: "size missing"`. `-l <N>%` resolves
        // against the window's `-y` dimension instead, which is the value set
        // on `new-session -x … -y …`, so the split math succeeds in headless
        // mode. macOS tmux 3.6a tolerates either form.
        let top_target = format!("{session_name}:0.0");
        let bottom_pct = format!("{}%", 100u16 - u16::from(layout.top_row_pct));
        commands.push(TmuxCommand::new(&[
            "split-window",
            "-v",
            "-t",
            &top_target,
            "-l",
            &bottom_pct,
            "-c",
            &agents[0].worktree,
        ]));
        launch(commands, first_agent, &agents[0]);
    }

    for (i, agent) in agents.iter().enumerate().skip(1) {
        let pane_idx = first_agent + i;
        let starts_new_row = i.is_multiple_of(layout.agents_per_row);

        if starts_new_row {
            // Full-width vertical split off the last pane so far: the new row
            // spans the window below the existing rows and its pane lands at
            // the next index (GP-81).
            let prev_target = format!("{session_name}:0.{}", pane_idx - 1);
            commands.push(TmuxCommand::new(&[
                "split-window",
                "-v",
                "-f",
                "-t",
                &prev_target,
                "-c",
                &agent.worktree,
            ]));
        } else {
            // Horizontal split from the previous pane to add a sibling in the
            // same row. The previous pane holds the width of every pane still
            // to come in this row, so the new pane takes all of it but one
            // pane's share. A plain halving split would shrink the newest pane
            // geometrically and run out of columns around the tenth pane.
            let prev_target = format!("{session_name}:0.{}", pane_idx - 1);
            let row_start = i - i % layout.agents_per_row;
            let panes_in_row = (agents.len() - row_start).min(layout.agents_per_row);
            let new_cols = in_row_split_cols(panes_in_row, panes_in_row - (i - row_start));
            commands.push(TmuxCommand::new(&[
                "split-window",
                "-h",
                "-t",
                &prev_target,
                "-l",
                &new_cols,
                "-c",
                &agent.worktree,
            ]));
        }

        launch(commands, pane_idx, agent);
    }

    push_supervisor_resize_pass(commands, session_name, layout, first_agent, agents.len());
}

/// Build the tmux commands that populate the agent grid of a supervised
/// session whose dashboard (pane 0) [`build_supervisor_session`] already
/// opened with no agents: the same splits, launches and resize pass, in the
/// same order, that it would have emitted with `agents` — so a grid filled
/// after the session opened is laid out exactly like one built at once.
#[must_use]
pub fn build_agent_grid_commands(
    session_name: &str,
    agents: &[PaneSpec],
    layout: crate::surface::SupervisorLayout,
    border_affordances: bool,
) -> TmuxSession {
    let mut commands: Vec<TmuxCommand> = Vec::new();
    push_agent_grid(
        &mut commands,
        session_name,
        agents,
        layout,
        border_affordances,
        true,
    );
    TmuxSession {
        name: session_name.to_string(),
        commands,
    }
}

/// Build the tmux commands that open a supervised session with no dashboard
/// and no agents yet — the broker-first launch of a session without the
/// opt-in dashboard. Pane 0 is a placeholder at `root` running
/// [`PLACEHOLDER_COMMAND`] — no shell, so no rc file runs in a pane about to
/// go away — until [`build_agent_grid_from_pane0_commands`] replaces it with
/// the first agent.
#[must_use]
pub fn build_agentless_session(
    session_name: &str,
    root: &str,
    mouse_mode: bool,
    border_affordances: bool,
    env_vars: &[(String, String)],
) -> TmuxSession {
    let mut commands: Vec<TmuxCommand> = Vec::new();
    let no_color_args = new_session_no_color_args(env_vars);
    let mut new_session = vec![
        "new-session",
        "-d",
        "-s",
        session_name,
        "-x",
        "480",
        "-y",
        "140",
    ];
    new_session.extend(NEW_SESSION_PROMPT_SUPPRESSION_ARGS);
    new_session.extend(no_color_args.iter().map(String::as_str));
    new_session.extend(["-c", root]);
    new_session.extend(PLACEHOLDER_COMMAND);
    commands.push(TmuxCommand::new(&new_session));
    commands.push(TmuxCommand::new(&unset_actor_marker(session_name)));
    commands.push(TmuxCommand::new(&[
        "set-option",
        "-g",
        "default-size",
        "480x140",
    ]));
    push_shell_prompt_suppression(&mut commands, session_name);
    if mouse_mode {
        commands.push(TmuxCommand::new(&[
            "set-option",
            "-t",
            session_name,
            "mouse",
            "on",
        ]));
    }
    if border_affordances {
        push_border_affordances(&mut commands, session_name, env_vars);
    }
    for (key, value) in env_vars {
        commands.push(TmuxCommand::new(&[
            "set-environment",
            "-t",
            session_name,
            key,
            value,
        ]));
    }
    TmuxSession {
        name: session_name.to_string(),
        commands,
    }
}

/// Build the tmux commands that populate the agent grid of a session
/// [`build_agentless_session`] opened: the first agent's shell is split off
/// the placeholder in its worktree — from the session environment, without
/// the actor marker — and the placeholder is killed, so the agent becomes
/// pane 0; the remaining agents are split off it exactly as the bare builder
/// lays out a dashboard-less grid.
///
/// Not `respawn-pane`: without a command it reruns the pane's original one,
/// the placeholder, and there is no argv that names tmux's own default shell.
#[must_use]
pub fn build_agent_grid_from_pane0_commands(
    session_name: &str,
    agents: &[PaneSpec],
    layout: crate::surface::SupervisorLayout,
    border_affordances: bool,
) -> TmuxSession {
    let mut commands: Vec<TmuxCommand> = Vec::new();
    if let Some(first) = agents.first() {
        let pane_target = format!("{session_name}:0.0");
        commands.push(TmuxCommand::new(&[
            "split-window",
            "-t",
            &pane_target,
            "-c",
            &first.worktree,
        ]));
        commands.push(TmuxCommand::new(&["kill-pane", "-t", &pane_target]));
        push_pane_title(
            &mut commands,
            border_affordances,
            &pane_target,
            &first.branch,
        );
        commands.push(TmuxCommand::new(&["send-keys", "-t", &pane_target, "C-u"]));
        commands.push(TmuxCommand::new(&[
            "send-keys",
            "-t",
            &pane_target,
            &first.cli_command,
            "Enter",
        ]));
        push_agent_grid(
            &mut commands,
            session_name,
            agents,
            layout,
            border_affordances,
            true,
        );
    }
    TmuxSession {
        name: session_name.to_string(),
        commands,
    }
}

/// Columns of the canvas every session is built on (`new-session -x`); the
/// window resizes to the terminal when a client attaches.
const LAUNCH_CANVAS_COLS: usize = 480;

/// The `-l` size, in columns, of an in-row `split-window -h` in a row of
/// `panes_in_row` panes on the launch canvas, when `remaining` panes (the new
/// one included) are still to come: the new pane takes their equal shares and
/// the separators between them, so the split pane keeps exactly one share.
/// Absolute columns rather than a percentage, which would round to 100% or 0
/// in very wide rows. The row rebalance spreads the division's remainder.
fn in_row_split_cols(panes_in_row: usize, remaining: usize) -> String {
    let share = LAUNCH_CANVAS_COLS.saturating_sub(panes_in_row - 1) / panes_in_row;
    (remaining * (share + 1))
        .saturating_sub(1)
        .max(1)
        .to_string()
}

/// Build the tmux commands that splice ONE new agent pane into a running
/// grid session and re-tile the grid to `layout` (design D1, the add path).
///
/// `prev_agent_count` is the number of coding agents already in the session
/// (N); the new agent becomes agent index N (0-based), landing at pane
/// `first_agent + N`. `first_agent` is the session's first coding-agent pane
/// as its [`SessionLayout`](crate::surface::SessionLayout) answers it — `1`
/// for a session this binary built, `2` for a live pre-relocation one. The
/// split mirrors `build_supervisor_session`'s grid logic:
///
/// - When the new agent starts a fresh row (`N % layout.agents_per_row == 0`, N > 0),
///   a full-width `split-window -v -f` from the immediately preceding pane.
/// - Otherwise `split-window -h` from the immediately preceding pane.
///
/// Both split off the session's last pane, which tmux follows with the new
/// pane in its pane list, so the new pane's index is `first_agent + N` and no
/// existing pane is renumbered (GP-81).
///
/// `select-layout` is intentionally avoided (as in `build_supervisor_session`)
/// so existing panes keep their indices for in-flight `send-keys` targeting;
/// the new pane gets the next index. A final `resize-pane` pass per row
/// enforces `layout`'s height proportions for the new total (N+1).
///
/// Returns a [`TmuxSession`] so the caller runs it with
/// [`TmuxSession::execute`] and tests inspect it with
/// [`TmuxSession::command_strings`]. The boot-prompt submit is the caller's
/// responsibility (it differs for active vs. paused sessions).
#[must_use]
pub fn build_add_agent_commands(
    session_name: &str,
    new_agent: &PaneSpec,
    first_agent: usize,
    prev_agent_count: usize,
    layout: crate::surface::SupervisorLayout,
    border_affordances: bool,
) -> TmuxSession {
    let mut commands: Vec<TmuxCommand> = Vec::new();
    let i = prev_agent_count; // 0-based agent index of the new agent
    let pane_idx = first_agent + i;
    let pane_target = format!("{session_name}:0.{pane_idx}");

    if i > 0 && i.is_multiple_of(layout.agents_per_row) {
        // New row: full-width vertical split off the last pane, so the new
        // pane follows it in the pane list (GP-81).
        let prev = format!("{session_name}:0.{}", pane_idx - 1);
        commands.push(TmuxCommand::new(&[
            "split-window",
            "-v",
            "-f",
            "-t",
            &prev,
            "-c",
            &new_agent.worktree,
        ]));
    } else {
        // Same row: horizontal split from the immediately preceding pane.
        let prev = format!("{session_name}:0.{}", pane_idx - 1);
        commands.push(TmuxCommand::new(&[
            "split-window",
            "-h",
            "-t",
            &prev,
            "-c",
            &new_agent.worktree,
        ]));
    }

    push_pane_title(
        &mut commands,
        border_affordances,
        &pane_target,
        &new_agent.branch,
    );
    commands.push(TmuxCommand::new(&["send-keys", "-t", &pane_target, "C-u"]));
    commands.push(TmuxCommand::new(&[
        "send-keys",
        "-t",
        &pane_target,
        &new_agent.cli_command,
        "Enter",
    ]));

    push_supervisor_resize_pass(
        &mut commands,
        session_name,
        layout,
        first_agent,
        prev_agent_count + 1,
    );

    TmuxSession {
        name: session_name.to_string(),
        commands,
    }
}

/// Build the tmux commands that re-tile a grid session AFTER one
/// agent's pane has been killed (design D6, the remove path).
///
/// The caller kills the target pane first (via [`kill_pane`]); tmux then
/// renumbers the remaining panes to be contiguous, so each surviving row's
/// first pane is still addressable at `first_agent + row * layout.agents_per_row`,
/// `first_agent` being the session's first coding-agent pane as its
/// [`SessionLayout`](crate::surface::SessionLayout) answers it.
/// This emits the per-row `resize-pane` pass for `layout` (computed for the new,
/// smaller `remaining_agent_count`) so the grid re-flows to the proportions a
/// start of that many agents would produce, without leaving a hole.
///
/// Returns an empty command set when no agents remain (the dashboard top row
/// is left as-is). Branch→pane mapping for the survivors is re-derived via
/// `pane_current_path` each sweep, so the transient index shift is invisible
/// to targeting.
#[must_use]
pub fn build_remove_retile_commands(
    session_name: &str,
    first_agent: usize,
    remaining_agent_count: usize,
    layout: crate::surface::SupervisorLayout,
) -> TmuxSession {
    let mut commands: Vec<TmuxCommand> = Vec::new();
    if remaining_agent_count > 0 {
        push_supervisor_resize_pass(
            &mut commands,
            session_name,
            layout,
            first_agent,
            remaining_agent_count,
        );
    }
    TmuxSession {
        name: session_name.to_string(),
        commands,
    }
}

/// Push the per-row `resize-pane -y <pct>%` pass that enforces a supervisor
/// layout's height proportions: one resize for the top row (pane 0) and one
/// per agent row (targeting each row's first pane, counted from
/// `first_agent`). Shared by the start-time builder's final pass and the
/// add/remove re-tile builders.
///
/// The per-row equal-width rebalance is applied separately at runtime by
/// [`rebalance_agent_rows`] (design D4, G3): it needs the live window width to
/// resize each row to exact, equal columns, which a pure command builder
/// cannot know.
fn push_supervisor_resize_pass(
    commands: &mut Vec<TmuxCommand>,
    session_name: &str,
    layout: crate::surface::SupervisorLayout,
    first_agent: usize,
    agent_count: usize,
) {
    // The pass runs after the agent CLIs start, so a CLI that exits together
    // with its pane takes a resize target with it. Row heights are cosmetic:
    // each resize is soft (warn and continue), never a launch abort.
    //
    // Only a window WITH a top row has one to size. Without a dashboard pane 0
    // is the first agent, and resizing it here would fight the agent-row pass
    // below.
    if layout.has_top_row {
        let top_target = format!("{session_name}:0.0");
        let top_pct_str = format!("{}%", layout.top_row_pct);
        commands.push(TmuxCommand::new_soft(&[
            "resize-pane",
            "-t",
            &top_target,
            "-y",
            &top_pct_str,
        ]));
    }

    let agent_row_pct_str = format_supervisor_pct(layout.agent_row_pct);
    for row in 0..layout.agent_rows {
        let pane_idx = first_agent + row * layout.agents_per_row;
        if pane_idx < first_agent + agent_count {
            let target = format!("{session_name}:0.{pane_idx}");
            commands.push(TmuxCommand::new_soft(&[
                "resize-pane",
                "-t",
                &target,
                "-y",
                &agent_row_pct_str,
            ]));
        }
    }
}

/// Format a row-height percentage. Whole numbers render as "25%"; fractional
/// shares such as the 3-agent-row split render as "16.7%".
fn format_supervisor_pct(pct: f32) -> String {
    if (pct - pct.round()).abs() < 0.05 {
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let rounded = pct.round().clamp(0.0, 100.0) as u32;
        format!("{rounded}%")
    } else {
        format!("{pct:.1}%")
    }
}

/// Build the argv pair for submitting a supervisor-mode initial prompt to a
/// coding agent pane. The first argv pastes the prompt and sends `Enter`
/// (which paste-aware CLIs consume to confirm the paste buffer). The second
/// argv sends a second `Enter` to actually submit the buffered content. On
/// non-paste-aware CLIs the first `Enter` submits and the second `Enter` is
/// a benign no-op or blank prompt.
///
/// Returns a tuple `(first_argv, second_argv)`. Callers are expected to
/// invoke `tmux send-keys <first_argv>`, sleep `SUBMIT_DELAY_MS`, then invoke
/// `tmux send-keys <second_argv>` as a separate process invocation so the
/// CLI has wall-clock time to render the paste-buffer placeholder.
#[must_use]
pub fn build_supervisor_submit_argv_pair(
    session_name: &str,
    pane_index: usize,
    prompt: &str,
) -> (Vec<String>, Vec<String>) {
    let target = format!("{session_name}:0.{pane_index}");
    let first = vec![
        "send-keys".to_string(),
        "-t".to_string(),
        target.clone(),
        prompt.to_string(),
        "Enter".to_string(),
    ];
    let second = vec![
        "send-keys".to_string(),
        "-t".to_string(),
        target,
        "Enter".to_string(),
    ];
    (first, second)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command_runner::test_support::FakeCommandRunner;

    #[test]
    fn tmux_command_execute_sends_tmux_argv_and_returns_stdout() {
        let cmd = TmuxCommand::new(&["list-panes", "-t", "paw-x"]);
        let fake = FakeCommandRunner::succeeding("0\n1\n");
        let out = cmd.execute(&fake).expect("success returns stdout");
        assert_eq!(out, "0\n1\n");
        assert_eq!(
            fake.calls(),
            vec![(
                "tmux".to_string(),
                vec![
                    "list-panes".to_string(),
                    "-t".to_string(),
                    "paw-x".to_string()
                ]
            )],
            "execute must invoke `tmux` with the command's exact argv"
        );
    }

    #[test]
    fn tmux_command_execute_maps_failure_to_trimmed_stderr_error() {
        let cmd = TmuxCommand::new(&["has-session", "-t", "nope"]);
        let fake = FakeCommandRunner::failing("  no server running  ");
        match cmd.execute(&fake) {
            Err(PawError::TmuxError(msg)) => assert_eq!(msg, "no server running"),
            other => panic!("expected a trimmed TmuxError, got {other:?}"),
        }
    }

    #[test]
    fn tmux_session_execute_drives_each_command_through_the_runner_verbatim() {
        // The execute path must send exactly the argv that `command_strings`
        // (the dry-run surface) reports — the seam proves render == send.
        let session = TmuxSessionBuilder::new("proj")
            .border_affordances(false)
            .mouse_mode(false)
            .add_pane(PaneSpec {
                branch: "feat/x".into(),
                worktree: "/tmp/proj-feat-x".into(),
                cli_command: "claude".into(),
            })
            .build()
            .expect("build session");
        let fake = FakeCommandRunner::succeeding("");
        session
            .execute_with(|cmd| cmd.execute(&fake).map(|_| ()), |_| {})
            .expect("execute session");
        let sent: Vec<String> = fake
            .calls()
            .into_iter()
            .map(|(prog, args)| format!("{prog} {}", args.join(" ")))
            .collect();
        assert_eq!(sent, session.command_strings());
    }
}
