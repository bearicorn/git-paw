//! The tmux adapter for the terminal port.
//!
//! [`TmuxBackend`] answers every [`TerminalBackend`] operation by composing
//! the `src/tmux/` command builders and running them through the
//! [`CommandRunner`] seam. The argv it emits — content, order and stdio
//! disposition — is exactly what the orchestration path issued before the
//! port existed; the golden fixtures under `src/terminal/fixtures/` pin it.
//!
//! A [`SurfaceId`] made here is the pane's tmux target: `<session>:0.<index>`
//! for a surface addressed by its layout position (the index the session
//! records in `pane_index` / `dashboard_pane`), or the pane id `%N` for a
//! surface found by its owner. Both conversions live only in this file.

use std::path::Path;
use std::time::SystemTime;

use crate::command_runner::{CommandRunner, RealCommandRunner};
use crate::domain::SessionName;
use crate::error::PawError;
use crate::session::SessionMode;
use crate::tmux as substrate;

use super::{
    GridGeometry, Key, ServiceHandle, SessionLiveness, SessionPlan, SurfaceId, SurfaceInfo,
    SurfacePlacement, SurfaceSpec, TerminalBackend,
};

/// The tmux [`TerminalBackend`]: production wires [`TmuxBackend::new`], tests
/// inject a recording runner.
#[derive(Debug, Clone, Copy)]
pub struct TmuxBackend<R: CommandRunner = RealCommandRunner> {
    runner: R,
    /// The git-paw binary whose `__record` subcommand captures a surface.
    exe: fn() -> std::path::PathBuf,
}

impl TmuxBackend {
    /// The production backend, running real `tmux` processes.
    #[must_use]
    pub fn new() -> Self {
        Self {
            runner: RealCommandRunner,
            exe: || std::env::current_exe().unwrap_or_else(|_| std::path::PathBuf::from("git-paw")),
        }
    }
}

/// A [`CommandRunner`] that sends every `tmux` invocation to a private
/// server (`tmux -L <socket>`), so nothing it creates can touch the user's
/// own sessions. Every other program runs unchanged.
#[derive(Debug, Clone)]
pub struct PrivateSocketRunner {
    socket: String,
}

impl PrivateSocketRunner {
    /// The `-L` prefix and `args`, for a `tmux` call.
    fn with_socket<'a>(&'a self, program: &str, args: &[&'a str]) -> Vec<&'a str> {
        if program == "tmux" {
            let mut all = vec!["-L", self.socket.as_str()];
            all.extend_from_slice(args);
            all
        } else {
            args.to_vec()
        }
    }
}

impl CommandRunner for PrivateSocketRunner {
    fn run(
        &self,
        program: &str,
        args: &[&str],
    ) -> std::io::Result<crate::command_runner::CommandOutput> {
        RealCommandRunner.run(program, &self.with_socket(program, args))
    }

    fn run_inheriting_stdio(
        &self,
        program: &str,
        args: &[&str],
    ) -> std::io::Result<crate::command_runner::CommandStatus> {
        RealCommandRunner.run_inheriting_stdio(program, &self.with_socket(program, args))
    }

    fn run_with_env(
        &self,
        program: &str,
        args: &[&str],
        env: &[(&str, &str)],
    ) -> std::io::Result<crate::command_runner::CommandOutput> {
        RealCommandRunner.run_with_env(program, &self.with_socket(program, args), env)
    }
}

impl TmuxBackend<PrivateSocketRunner> {
    /// A backend on its own tmux server, named `socket`. Call
    /// [`Self::kill_server`] when done.
    #[must_use]
    pub fn on_private_socket(socket: &str) -> Self {
        Self {
            runner: PrivateSocketRunner {
                socket: socket.to_string(),
            },
            exe: || std::env::current_exe().unwrap_or_else(|_| std::path::PathBuf::from("git-paw")),
        }
    }

    /// Stops the private server and everything running on it.
    pub fn kill_server(&self) {
        let _ = self.runner.run("tmux", &["kill-server"]);
    }
}

impl Default for TmuxBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl<R: CommandRunner> TmuxBackend<R> {
    /// A backend whose `tmux` invocations go through `runner`.
    #[cfg(test)]
    pub(crate) fn with_runner(runner: R) -> Self {
        Self {
            runner,
            exe: || std::path::PathBuf::from("/opt/bin/git-paw"),
        }
    }

    /// The pane target of the surface at `position` in `session`'s window.
    fn target_at(session: &str, position: usize) -> String {
        format!("{session}:0.{position}")
    }

    /// Runs `tmux args`, capturing output; `None` when it cannot spawn or
    /// exits non-zero.
    fn read(&self, args: &[&str]) -> Option<Vec<u8>> {
        let out = self.runner.run("tmux", args).ok()?;
        out.success.then_some(out.stdout)
    }

    /// Runs `tmux args` with git-paw's stdio inherited, mapping a spawn
    /// failure or a non-zero exit to `PawError::TmuxError` naming `what`.
    fn act(&self, args: &[&str], what: &str) -> Result<(), PawError> {
        let status = self
            .runner
            .run_inheriting_stdio("tmux", args)
            .map_err(|e| PawError::TmuxError(format!("{what} failed: {e}")))?;
        if status.success {
            Ok(())
        } else {
            Err(PawError::TmuxError(format!(
                "{what} exited with {}",
                status
                    .code
                    .map_or_else(|| "a signal".to_string(), |c| format!("exit status: {c}"))
            )))
        }
    }

    /// The `PaneSpec` the `src/tmux/` builders take for `spec`.
    fn pane_spec(spec: &SurfaceSpec) -> substrate::PaneSpec {
        substrate::PaneSpec {
            branch: spec.label.clone(),
            worktree: spec.owner.to_string_lossy().to_string(),
            cli_command: spec.launch_command.clone(),
            ..Default::default()
        }
    }

    /// The geometry of a live grid of `agent_count` agents shaped like
    /// `grid`. The cap is the command's to check before it reaches the
    /// backend, so only the column count matters here.
    fn live_layout(grid: &GridGeometry, agent_count: usize) -> crate::surface::SupervisorLayout {
        crate::surface::GridSettings {
            agents_per_row: grid.agents_per_row,
            max_agents: crate::surface::GridSettings::default().max_agents,
        }
        .layout(agent_count, grid.has_top_row)
    }

    /// Builds the tmux session `plan` describes, without executing it.
    fn build_session(plan: &SessionPlan) -> Result<substrate::TmuxSession, PawError> {
        // A broker-first coordinated session without a dashboard opens before
        // any agent exists: pane 0 is a placeholder the grid fill replaces with
        // the first agent.
        if plan.mode == SessionMode::Coordinated
            && plan.dashboard.is_none()
            && plan.surfaces.is_empty()
        {
            return Ok(substrate::build_agentless_session(
                plan.name.as_str(),
                &plan.root.to_string_lossy(),
                plan.mouse,
                plan.show_labels,
                &plan.env,
            ));
        }
        // A coordinated session without a dashboard is the same pane-less
        // grid a bare one builds, so it takes the bare builder.
        if let (SessionMode::Coordinated, Some(dashboard)) = (plan.mode, plan.dashboard.as_ref()) {
            let agents: Vec<substrate::PaneSpec> =
                plan.surfaces.iter().map(Self::pane_spec).collect();
            return substrate::build_supervisor_session(
                plan.name.as_str(),
                Some(plan.name.to_string()),
                &Self::pane_spec(dashboard),
                &agents,
                plan.grid.layout(agents.len(), true),
                plan.mouse,
                plan.show_labels,
                &plan.env,
            );
        }
        let mut builder = substrate::TmuxSessionBuilder::new(plan.name.as_str())
            .session_name(plan.name.to_string())
            .mouse_mode(plan.mouse)
            .border_affordances(plan.show_labels)
            .grid(plan.grid);
        if let Some(dashboard) = &plan.dashboard {
            builder = builder.dashboard(Self::pane_spec(dashboard));
        }
        for (key, value) in &plan.env {
            builder = builder.set_environment(key, value);
        }
        for spec in &plan.surfaces {
            builder = builder.add_pane(Self::pane_spec(spec));
        }
        builder.build()
    }
}

impl<R: CommandRunner> TerminalBackend for TmuxBackend<R> {
    fn open_session(&self, plan: &SessionPlan) -> Result<(), PawError> {
        Self::build_session(plan)?
            .execute_creating_via(&self.runner)
            .map_err(|e| plan.grid.explain_no_space(e))
    }

    fn fill_grid(&self, plan: &SessionPlan) -> Result<(), PawError> {
        if plan.mode != SessionMode::Coordinated {
            return Err(PawError::TmuxError(
                "only a supervised session's grid is filled after it opens".to_string(),
            ));
        }
        let agents: Vec<substrate::PaneSpec> = plan.surfaces.iter().map(Self::pane_spec).collect();
        let commands = if plan.dashboard.is_some() {
            substrate::build_agent_grid_commands(
                plan.name.as_str(),
                &agents,
                plan.grid.layout(agents.len(), true),
                plan.show_labels,
            )
        } else {
            substrate::build_agent_grid_from_pane0_commands(
                plan.name.as_str(),
                &agents,
                plan.grid.layout(agents.len(), false),
                plan.show_labels,
            )
        };
        commands
            .execute_via(&self.runner)
            .map_err(|e| plan.grid.explain_no_space(e))
    }

    fn session_alive(&self, session: &SessionName) -> Result<bool, PawError> {
        let session = session.as_str();
        substrate::is_session_alive_with(&self.runner, session)
    }

    fn close_session(&self, session: &SessionName) -> Result<(), PawError> {
        let session = session.as_str();
        substrate::kill_session_with(&self.runner, session)
    }

    fn set_session_env(
        &self,
        session: &SessionName,
        key: &str,
        value: &str,
    ) -> Result<(), PawError> {
        let session = session.as_str();
        let out = self
            .runner
            .run("tmux", &["set-environment", "-t", session, key, value])
            .map_err(|e| PawError::TmuxError(format!("failed to run tmux: {e}")))?;
        if out.success {
            Ok(())
        } else {
            Err(PawError::TmuxError(
                String::from_utf8_lossy(&out.stderr).trim().to_owned(),
            ))
        }
    }

    fn liveness(
        &self,
        session: &SessionName,
        created_at: SystemTime,
        first_agent: usize,
    ) -> SessionLiveness {
        let session = session.as_str();
        substrate::session_liveness_for_with(
            &self.runner,
            session,
            created_at,
            first_agent,
            SystemTime::now(),
        )
    }

    fn surface_at(&self, session: &SessionName, position: usize) -> SurfaceId {
        let session = session.as_str();
        SurfaceId::new(Self::target_at(session, position))
    }

    fn list_surfaces(&self, session: &SessionName) -> Result<Vec<SurfaceInfo>, PawError> {
        let session = session.as_str();
        Ok(
            substrate::list_panes_with_indices_with(&self.runner, session)?
                .into_iter()
                .map(|(position, path)| SurfaceInfo {
                    id: SurfaceId::new(Self::target_at(session, position)),
                    position,
                    owner: Some(path.into()),
                })
                .collect(),
        )
    }

    fn surface_owned_by(
        &self,
        session: &SessionName,
        owner: &Path,
    ) -> Result<Option<SurfaceId>, PawError> {
        let session = session.as_str();
        Ok(
            substrate::resolve_pane_id_for_worktree_with(&self.runner, session, owner)?
                .map(SurfaceId::new),
        )
    }

    fn spawn_surface(
        &self,
        session: &SessionName,
        spec: &SurfaceSpec,
        placement: &SurfacePlacement,
    ) -> Result<SurfaceId, PawError> {
        let session = session.as_str();
        match placement {
            SurfacePlacement::AppendToGrid { grid, show_labels } => {
                let layout = Self::live_layout(grid, grid.agent_count + 1);
                substrate::build_add_agent_commands(
                    session,
                    &Self::pane_spec(spec),
                    grid.first_agent,
                    grid.agent_count,
                    layout,
                    *show_labels,
                )
                .execute_via(&self.runner)?;
                Ok(SurfaceId::new(Self::target_at(
                    session,
                    grid.first_agent + grid.agent_count,
                )))
            }
            SurfacePlacement::Before(anchor) => {
                // The new pane is split off before the anchor and takes the
                // anchor's index, so it is addressed by the anchor's target.
                let target = anchor.token();
                let owner = spec.owner.to_string_lossy().to_string();
                let split = self
                    .runner
                    .run_inheriting_stdio(
                        "tmux",
                        &["split-window", "-h", "-b", "-t", target, "-c", &owner],
                    )
                    .map_err(|e| {
                        PawError::TmuxError(format!("failed to spawn {} pane: {e}", spec.label))
                    })?;
                if !split.success {
                    return Err(PawError::TmuxError(format!(
                        "failed to recreate {} pane",
                        spec.label
                    )));
                }
                let _ = self.runner.run_inheriting_stdio(
                    "tmux",
                    &["select-pane", "-t", target, "-T", &spec.label],
                );
                let sent = self
                    .runner
                    .run_inheriting_stdio(
                        "tmux",
                        &["send-keys", "-t", target, &spec.launch_command, "Enter"],
                    )
                    .map_err(|e| {
                        PawError::TmuxError(format!("failed to send {} command: {e}", spec.label))
                    })?;
                if !sent.success {
                    return Err(PawError::TmuxError(format!(
                        "failed to send {} command",
                        spec.label
                    )));
                }
                Ok(anchor.clone())
            }
        }
    }

    fn kill(&self, surface: &SurfaceId) -> Result<(), PawError> {
        substrate::kill_pane_by_id_with(&self.runner, surface.token())
    }

    fn label_surface(&self, surface: &SurfaceId, label: &str) -> Result<(), PawError> {
        self.act(
            &["select-pane", "-t", surface.token(), "-T", label],
            "tmux select-pane",
        )
    }

    fn label_of(&self, surface: &SurfaceId) -> Option<String> {
        // Read regardless of exit status, as the inventory always has: a
        // vanished pane reads as an empty title, not an error.
        self.runner
            .run(
                "tmux",
                &[
                    "display-message",
                    "-t",
                    surface.token(),
                    "-p",
                    "#{pane_title}",
                ],
            )
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
    }

    fn send_text(&self, surface: &SurfaceId, text: &str) -> Result<(), PawError> {
        // `-l` immediately before the payload, so no token inside free text is
        // resolved through tmux's key table.
        self.act(
            &["send-keys", "-t", surface.token(), "-l", text],
            "tmux send-keys -l",
        )
    }

    fn prefill_text(&self, surface: &SurfaceId, text: &str) -> Result<(), PawError> {
        self.act(
            &["send-keys", "-l", "-t", surface.token(), text],
            "tmux send-keys -l",
        )
    }

    fn relaunch_surface(&self, surface: &SurfaceId, launch_command: &str) -> Result<(), PawError> {
        substrate::relaunch_cli_into_pane(&self.runner, surface.token(), launch_command);
        Ok(())
    }

    fn answer_dialog(&self, surface: &SurfaceId, option: u8) -> Result<(), PawError> {
        substrate::answer_dialog_in_pane(&self.runner, surface.token(), option);
        Ok(())
    }

    fn send_key(&self, surface: &SurfaceId, key: Key) -> Result<(), PawError> {
        let name = match key {
            Key::Enter => "Enter",
            Key::ClearLine => "C-u",
            Key::Escape => "Escape",
        };
        self.act(
            &["send-keys", "-t", surface.token(), name],
            "tmux send-keys",
        )
    }

    fn capture_tail(&self, surface: &SurfaceId) -> Option<String> {
        let out = self.read(&["capture-pane", "-p", "-t", surface.token()])?;
        String::from_utf8(out).ok()
    }

    fn capture_styled(&self, surface: &SurfaceId) -> Option<String> {
        let out = self.read(&["capture-pane", "-p", "-e", "-t", surface.token()])?;
        String::from_utf8(out).ok()
    }

    fn foreground_process(&self, surface: &SurfaceId) -> Option<String> {
        let out = self.read(&[
            "display-message",
            "-p",
            "-t",
            surface.token(),
            "#{pane_current_command}",
        ])?;
        Some(String::from_utf8_lossy(&out).trim().to_string())
    }

    fn stream_to(&self, surface: &SurfaceId, log: &Path) -> Result<(), PawError> {
        let mut session = substrate::TmuxSession::empty(surface.token());
        session.pipe_pane(surface.token(), &(self.exe)(), log);
        session.execute_via(&self.runner)
    }

    fn layout(&self, session: &SessionName, grid: &GridGeometry) -> Result<(), PawError> {
        let session = session.as_str();
        substrate::rebalance_agent_rows_with(
            &self.runner,
            session,
            grid.first_agent,
            grid.agent_count,
            grid.agents_per_row,
        )
    }

    fn reflow_rows(&self, session: &SessionName, grid: &GridGeometry) -> Result<(), PawError> {
        let session = session.as_str();
        let layout = Self::live_layout(grid, grid.agent_count);
        substrate::build_remove_retile_commands(session, grid.first_agent, grid.agent_count, layout)
            .execute_via(&self.runner)
    }

    fn attach(&self, session: &SessionName) -> Result<(), PawError> {
        let session = session.as_str();
        substrate::attach_with(&self.runner, session)
    }

    fn detach_clients(&self, session: &SessionName) -> Result<(), PawError> {
        let session = session.as_str();
        substrate::detach_client_with(&self.runner, session)
    }

    /// A service is a detached window named after it, created at the
    /// session's next free window index: window 0's panes — and so every
    /// recorded position — are untouched, and `kill-session` hangs it up with
    /// the rest of the session.
    fn spawn_service(
        &self,
        session: &SessionName,
        name: &str,
        command: &str,
        owner: &Path,
    ) -> Result<ServiceHandle, PawError> {
        let session = session.as_str();
        let target = format!("{session}:");
        let owner = owner.to_string_lossy();
        let out = self
            .runner
            .run(
                "tmux",
                &[
                    "new-window",
                    "-d",
                    "-n",
                    name,
                    "-t",
                    &target,
                    "-c",
                    &owner,
                    command,
                ],
            )
            .map_err(|e| PawError::TmuxError(format!("failed to start {name} service: {e}")))?;
        if !out.success {
            return Err(PawError::TmuxError(format!(
                "failed to start {name} service: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )));
        }
        Ok(ServiceHandle::new(session, name))
    }

    fn service(&self, session: &SessionName, name: &str) -> ServiceHandle {
        let session = session.as_str();
        ServiceHandle::new(session, name)
    }

    /// Kills the service's window, which hangs up its process. A failed kill
    /// is an error only while the window is still there.
    fn stop_service(&self, handle: &ServiceHandle) -> Result<(), PawError> {
        let target = format!("{}:{}", handle.session(), handle.name());
        let killed = self
            .runner
            .run("tmux", &["kill-window", "-t", &target])
            .is_ok_and(|out| out.success);
        if killed || !self.service_alive(handle)? {
            Ok(())
        } else {
            Err(PawError::TmuxError(format!(
                "failed to stop {} service",
                handle.name()
            )))
        }
    }

    fn service_alive(&self, handle: &ServiceHandle) -> Result<bool, PawError> {
        let out = self
            .runner
            .run(
                "tmux",
                &[
                    "list-windows",
                    "-t",
                    handle.session(),
                    "-F",
                    "#{window_name}",
                ],
            )
            .map_err(|e| PawError::TmuxError(format!("failed to run tmux: {e}")))?;
        // A session that is gone lists nothing — its service is not running.
        Ok(out.success
            && String::from_utf8_lossy(&out.stdout)
                .lines()
                .any(|line| line == handle.name()))
    }
}

#[cfg(test)]
#[path = "tmux_tests.rs"]
mod tests;
