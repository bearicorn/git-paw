//! Small leaf helpers shared across the command families.

use super::Output;
use crate::config::PawConfig;
use crate::detect;
use crate::domain::SessionName;
use crate::error::PawError;
use crate::interactive;
use crate::session::Session;

/// Convert the config's `[clis.*]` table into the detector's custom-CLI
/// definitions so a configured CLI is resolvable on `PATH` at launch time.
pub(crate) fn config_to_custom_defs(config: &PawConfig) -> Vec<detect::CustomCliDef> {
    config
        .clis
        .iter()
        .map(|(name, cli)| detect::CustomCliDef {
            name: name.clone(),
            command: cli.command.clone(),
            display_name: cli.display_name.clone(),
        })
        .collect()
}

/// Converts a detected CLI info into the format expected by the interactive module.
pub(crate) fn to_interactive_cli(cli: &detect::CliInfo) -> interactive::CliInfo {
    interactive::CliInfo {
        display_name: cli.display_name.clone(),
        binary_name: cli.binary_name.clone(),
    }
}

/// Index of the first coding-agent pane in a session's tmux window. See
/// [`Session::agent_pane_offset`].
pub(crate) fn agent_pane_offset(session: &Session) -> usize {
    session.agent_pane_offset()
}

/// Streams each coding-agent surface's output into its capture file in
/// `record`, on every path that creates a coding-agent surface — every launch
/// mode, `git paw add` and recovery. Creates the record directory first, so a
/// record with terminal capture off still gets its directory.
///
/// `surfaces` pairs each agent's branch with its layout position (see
/// [`agent_pane_offset`]). Each capture file is created `0600` before its
/// stream starts, so the stream appends to an owner-only file; a capture path
/// that is a symbolic link is skipped with a warning, leaving the link and its
/// target untouched, and the other agents are still captured.
///
/// Must be called after the surfaces exist.
///
/// # Errors
/// Returns [`PawError`] when an output stream cannot be started.
pub(crate) fn attach_session_logging(
    backend: &dyn crate::terminal::TerminalBackend,
    session_name: &SessionName,
    record: &crate::logging::SessionRecord,
    surfaces: &[(&str, usize)],
    out: &mut dyn Output,
) -> Result<(), PawError> {
    if let Err(e) = record.create() {
        out.warn(&format!("warning: session record not written: {e}"));
        return Ok(());
    }
    if !record.capture_terminal {
        return Ok(());
    }
    for &(branch, position) in surfaces {
        let capture = record.capture_path(branch);
        let created = crate::logging::private::create_private_file(&capture)
            .and_then(|w| crate::logging::session_record::require_written(w, &capture));
        if let Err(e) = created {
            out.warn(&format!("warning: not capturing '{branch}': {e}"));
            continue;
        }
        backend.stream_to(&backend.surface_at(session_name, position), &capture)?;
    }
    Ok(())
}

/// A worktree's checked-out commit, or `None` when git cannot read it.
pub(crate) fn head_commit(worktree: &std::path::Path) -> Option<String> {
    crate::git::rev_parse(worktree, "HEAD").ok()
}

/// Writes a fresh launch's session record manifest once its session is
/// saved, then prunes the oldest records beyond `[logging] retain_sessions`.
/// A no-op without a record; a write that fails only warns.
pub(crate) fn write_launch_record(
    record: Option<&crate::logging::SessionRecord>,
    session: &Session,
    out: &mut dyn Output,
) {
    let Some(record) = record else {
        return;
    };
    if let Err(e) =
        record.write_launch_manifest(session, &head_commit, std::time::SystemTime::now())
    {
        out.warn(&format!(
            "warning: session record manifest not written: {e}"
        ));
    }
    match record.prune_older() {
        Ok(0) => {}
        Ok(n) => out.warn(&format!(
            "Pruned {n} old session record(s) from .git-paw/logs/ ([logging] retain_sessions)."
        )),
        Err(e) => out.warn(&format!("warning: old session records not pruned: {e}")),
    }
}

/// Records `branch`'s agent as detached in `session`'s record, with the
/// branch's current tip as its end commit. Call before the branch can be
/// deleted. A no-op for a session without a record; a failed write warns.
pub(crate) fn record_agent_detached(
    repo_root: &std::path::Path,
    session: &Session,
    branch: &str,
    out: &mut dyn Output,
) {
    let Some(record) = crate::logging::SessionRecord::existing(session) else {
        return;
    };
    let end_commit = crate::git::branch_tip(repo_root, branch).ok();
    if let Err(e) = record.record_detach(session, branch, end_commit, std::time::SystemTime::now())
    {
        out.warn(&format!(
            "warning: session record manifest not updated: {e}"
        ));
    }
}

/// Ends `session`'s record: every attached agent is detached with its
/// branch's current tip, and the record gets its end time. Call before any
/// branch is deleted. A no-op for a session without a record.
pub(crate) fn record_session_ended(
    repo_root: &std::path::Path,
    session: &Session,
    out: &mut dyn Output,
) {
    let Some(record) = crate::logging::SessionRecord::existing(session) else {
        return;
    };
    let tip = |branch: &str| crate::git::branch_tip(repo_root, branch).ok();
    if let Err(e) = record.record_end(session, &tip, std::time::SystemTime::now()) {
        out.warn(&format!(
            "warning: session record manifest not updated: {e}"
        ));
    }
}

/// Opens a launch's session through the terminal port: every surface in
/// `plan`, then (when `record` is set) each coding-agent surface's capture
/// stream, then the agent grid's even column
/// widths — the order every launch path issued before the port existed.
///
/// A failed width rebalance only warns: the session is up and usable, just
/// with uneven columns.
///
/// # Errors
/// Returns [`PawError`] when the session cannot be opened or a log stream
/// cannot be started. A session this launch created is closed first, so a
/// failed launch leaves no orphaned session with agents running in it; a
/// session it did not create (another `start` won the name) is never closed.
pub(crate) fn launch_session(
    backend: &dyn crate::terminal::TerminalBackend,
    plan: &crate::terminal::SessionPlan,
    layout: &crate::surface::SessionLayout,
    record: Option<&crate::logging::SessionRecord>,
    out: &mut dyn Output,
) -> Result<(), PawError> {
    // The backend tears down a session it half-built, and never one it did
    // not create.
    backend.open_session(plan)?;
    finish_session_grid(backend, plan, layout, record, out)
}

/// Fills the agent grid of a coordinated session opened earlier from `plan`
/// with no surfaces — the broker-first launch — then finishes it like
/// [`launch_session`]: log streams, then even column widths. The grid ends
/// exactly as [`launch_session`] would have laid it out.
///
/// # Errors
/// Returns [`PawError`] when the grid cannot be filled or a log stream cannot
/// be started; the session, this launch's own, is closed first.
pub(crate) fn fill_session_grid(
    backend: &dyn crate::terminal::TerminalBackend,
    plan: &crate::terminal::SessionPlan,
    layout: &crate::surface::SessionLayout,
    record: Option<&crate::logging::SessionRecord>,
    out: &mut dyn Output,
) -> Result<(), PawError> {
    if let Err(e) = backend.fill_grid(plan) {
        let _ = backend.close_session(&plan.name);
        return Err(e);
    }
    finish_session_grid(backend, plan, layout, record, out)
}

/// The tail every launch shares once its grid exists: each coding-agent
/// surface's log stream, then the grid's even column widths.
fn finish_session_grid(
    backend: &dyn crate::terminal::TerminalBackend,
    plan: &crate::terminal::SessionPlan,
    layout: &crate::surface::SessionLayout,
    record: Option<&crate::logging::SessionRecord>,
    out: &mut dyn Output,
) -> Result<(), PawError> {
    if let Some(record) = record {
        let first = layout.first_agent_index();
        let surfaces: Vec<(&str, usize)> = plan
            .surfaces
            .iter()
            .enumerate()
            .map(|(i, s)| (s.label.as_str(), first + i))
            .collect();
        if let Err(e) = attach_session_logging(backend, &plan.name, record, &surfaces, out) {
            // The session is this launch's own: it opened above.
            let _ = backend.close_session(&plan.name);
            return Err(e);
        }
    }
    // Rebalance each agent row to equal width on the live window (design D4,
    // G3): the splits leave each row's columns only roughly even, so a
    // column-precise resize evens them out now that the surfaces exist.
    if let Err(e) = backend.layout(
        &plan.name,
        &crate::terminal::GridGeometry {
            first_agent: layout.first_agent_index(),
            agent_count: plan.surfaces.len(),
            has_top_row: layout.has_top_row(),
            agents_per_row: plan.grid.agents_per_row,
            ..Default::default()
        },
    ) {
        out.warn(&format!(
            "warning: could not rebalance agent-row widths: {e}"
        ));
    }
    Ok(())
}

/// Whether `existing`'s session `name` is alive with at least one agent CLI
/// still running, probed through the terminal port — the liveness check the
/// launch paths make before deciding to reattach, revive or recover.
pub(crate) fn session_has_live_agents(name: &SessionName, existing: &Session) -> bool {
    use crate::terminal::TerminalBackend;
    let probed = crate::terminal::tmux::TmuxBackend::new().liveness(
        name,
        existing.created_at,
        existing.agent_pane_offset(),
    );
    matches!(
        existing.reconcile_liveness(probed),
        crate::terminal::SessionLiveness::Alive
    )
}

/// The command that launches the dashboard in its own tmux pane.
///
/// `tmux send-keys` types this into the pane, and the pane's **shell** parses
/// what it receives — so the installed-binary path from
/// [`std::env::current_exe`] is shell-quoted
/// ([`shell_quote`](crate::domain::shell_quote)). An unquoted path containing
/// a space word-splits and the shell tries to run the first fragment, so the
/// dashboard never starts; `send-keys -l` cannot help, because the splitting
/// happens in the shell rather than in tmux's key parsing.
///
/// Falls back to the bare `git-paw` name (resolved on `PATH`) when the current
/// executable cannot be read.
pub(crate) fn dashboard_command() -> String {
    dashboard_command_for(
        &std::env::current_exe().unwrap_or_else(|_| std::path::PathBuf::from("git-paw")),
    )
}

/// [`dashboard_command`] for an explicit executable path, so the quoting
/// contract is exercisable without reinstalling the binary.
pub(crate) fn dashboard_command_for(exe: &std::path::Path) -> String {
    format!(
        "{} __dashboard",
        crate::domain::shell_quote(&exe.display().to_string())
    )
}

/// The name of the session's detached service surface that hosts the broker.
pub(crate) const BROKER_SERVICE: &str = "broker";

/// How long a launch waits for a freshly started broker host to answer
/// `GET /status` before it fails, naming the port.
pub(crate) const BROKER_HOST_READY_BUDGET: std::time::Duration = std::time::Duration::from_secs(10);

/// How long a launch waits for a broker that already answers for this
/// repository — a host stopped a moment ago — to release the port.
const PREVIOUS_HOST_RELEASE_BUDGET: std::time::Duration = std::time::Duration::from_secs(5);

/// The command that runs the broker host for `session` in its service
/// surface, logging to `log_path`.
///
/// Every value is shell-quoted for the same reason as
/// [`dashboard_command`]: the surface's shell parses the command.
pub(crate) fn broker_host_command(
    session: &SessionName,
    log_path: &std::path::Path,
    port: Option<u16>,
) -> String {
    broker_host_command_for(
        &std::env::current_exe().unwrap_or_else(|_| std::path::PathBuf::from("git-paw")),
        session,
        log_path,
        port,
    )
}

/// [`broker_host_command`] for an explicit executable path.
pub(crate) fn broker_host_command_for(
    exe: &std::path::Path,
    session: &SessionName,
    log_path: &std::path::Path,
    port: Option<u16>,
) -> String {
    use crate::domain::shell_quote;
    let mut command = format!(
        "{} __broker --session {} --log-path {}",
        shell_quote(&exe.display().to_string()),
        shell_quote(session.as_str()),
        shell_quote(&log_path.display().to_string()),
    );
    if let Some(port) = port {
        command.push_str(" --port ");
        command.push_str(&port.to_string());
    }
    command
}

/// Starts the broker host for `session` in its detached service surface and
/// waits — bounded by [`BROKER_HOST_READY_BUDGET`] — for it to answer
/// `GET /status` as this repository's broker.
///
/// The host is handed the session name and log path on argv because a fresh
/// launch saves its receipt only after the surfaces exist. `authority`, when
/// given, is the session's broker authority credential: it goes to the host
/// through the one-shot `0600` hand-off file in the user-data sessions
/// directory — never on argv, in the environment or in the surface — and the
/// file is removed again when the host fails to start.
///
/// # Errors
/// Returns an error naming the broker port when the surface cannot be
/// created, or the host exits or does not answer within the budget. The
/// caller saves no receipt then, so persisted session state is untouched.
pub(crate) fn start_broker_host(
    backend: &dyn crate::terminal::TerminalBackend,
    session: &SessionName,
    repo_root: &std::path::Path,
    broker: &crate::config::BrokerConfig,
    log_path: &std::path::Path,
    authority: Option<&str>,
) -> Result<(), PawError> {
    start_broker_host_in(
        backend,
        session,
        repo_root,
        broker,
        log_path,
        authority,
        &crate::session::sessions_dir()?,
        BROKER_HOST_READY_BUDGET,
    )
}

/// [`start_broker_host`] with the hand-off file in `handoff_dir`, waiting
/// at most `ready_budget` for the host to answer.
#[allow(clippy::too_many_arguments)]
pub(crate) fn start_broker_host_in(
    backend: &dyn crate::terminal::TerminalBackend,
    session: &SessionName,
    repo_root: &std::path::Path,
    broker: &crate::config::BrokerConfig,
    log_path: &std::path::Path,
    authority: Option<&str>,
    handoff_dir: &std::path::Path,
    ready_budget: std::time::Duration,
) -> Result<(), PawError> {
    let started = spawn_broker_host(
        backend,
        session,
        repo_root,
        broker,
        log_path,
        authority,
        handoff_dir,
        ready_budget,
    );
    if started.is_err() && authority.is_some() {
        let _ = crate::session::discard_authority_handoff_in(session, handoff_dir);
    }
    started
}

/// [`start_broker_host_in`]'s body, without the hand-off cleanup on failure.
#[allow(clippy::too_many_arguments)]
fn spawn_broker_host(
    backend: &dyn crate::terminal::TerminalBackend,
    session: &SessionName,
    repo_root: &std::path::Path,
    broker: &crate::config::BrokerConfig,
    log_path: &std::path::Path,
    authority: Option<&str>,
    handoff_dir: &std::path::Path,
    ready_budget: std::time::Duration,
) -> Result<(), PawError> {
    // A broker for this repository already answering belongs to another
    // process — most often a host stopped a moment ago that is still
    // flushing. Give it a bounded moment to let go of the port; if it still
    // answers, starting a host beside it would leave the launcher talking to
    // a broker nothing in this session can stop.
    let client = crate::broker::client::BrokerClient::new(broker.url());
    let deadline = std::time::Instant::now() + PREVIOUS_HOST_RELEASE_BUDGET;
    while client.probe(Some(repo_root)) == crate::broker::ProbeResult::LiveBroker {
        if std::time::Instant::now() >= deadline {
            return Err(PawError::SessionError(format!(
                "a broker for this repository already serves port {} outside this session; \
                 stop it (`git paw stop`) and run `git paw start` again",
                broker.url_port()
            )));
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }

    // With no credential to hand over, a hand-off left by a launcher killed
    // mid-start must not be taken for this one: the host would enforce a
    // value no receipt records instead of back-filling one.
    match authority {
        Some(credential) => {
            crate::session::write_authority_handoff_in(session, credential, handoff_dir)?;
        }
        None => crate::session::discard_authority_handoff_in(session, handoff_dir)?,
    }
    let handle = backend.spawn_service(
        session,
        BROKER_SERVICE,
        &broker_host_command(session, log_path, broker.port),
        repo_root,
    )?;
    wait_for_broker_host(
        &broker.url(),
        broker.url_port(),
        repo_root,
        ready_budget,
        || backend.service_alive(&handle).unwrap_or(true),
    )
}

/// Polls `url` until it answers as `repo_root`'s broker, failing once
/// `budget` elapses or `host_alive` reports the host gone.
///
/// # Errors
/// Returns [`PawError::SessionError`] naming `port` when the broker does not
/// answer in time or its host exits first.
pub(crate) fn wait_for_broker_host(
    url: &str,
    port: u16,
    repo_root: &std::path::Path,
    budget: std::time::Duration,
    mut host_alive: impl FnMut() -> bool,
) -> Result<(), PawError> {
    let client = crate::broker::client::BrokerClient::new(url);
    let started = std::time::Instant::now();
    loop {
        if client.probe(Some(repo_root)) == crate::broker::ProbeResult::LiveBroker {
            return Ok(());
        }
        if !host_alive() {
            return Err(PawError::SessionError(format!(
                "the broker host exited before answering on port {port}; check that the port \
                 is free (`git paw doctor`) and run `git paw start` again"
            )));
        }
        if started.elapsed() >= budget {
            return Err(PawError::SessionError(format!(
                "the broker host did not answer on port {port} within {}s; check that the \
                 port is free (`git paw doctor`) and run `git paw start` again",
                budget.as_secs()
            )));
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// Registers every agent of a launch with the broker host through
/// `POST /watch`, carrying each agent's spec id when it was launched from a
/// spec — the path `git paw add` uses.
///
/// Best-effort per agent, like `add`: a failed registration is reported and
/// the agent still self-registers through its boot block.
pub(crate) fn register_agents_with_host(
    broker_url: &str,
    worktrees: &[crate::session::WorktreeEntry],
    out: &mut dyn Output,
) {
    let client = crate::broker::client::BrokerClient::new(broker_url);
    for wt in worktrees {
        let agent_id = crate::domain::BranchName::new(&wt.branch).agent_id();
        if let Err(e) = client.watch(
            &agent_id,
            wt.worktree_path.as_path(),
            &wt.cli,
            wt.spec_id.as_deref(),
        ) {
            out.warn(&format!(
                "warning: could not register '{}' with the broker: {e}",
                wt.branch
            ));
        }
    }
}

/// The exposure warning a launch command must print before it creates the
/// session, or `None` when the broker is disabled or bound to loopback.
///
/// The broker host prints the same warning, but into its detached `broker`
/// window, where nobody is looking — so that copy is effectively invisible. Every path that launches a session calls this and
/// prints the result on stderr *before* the session exists, while the
/// operator is still looking at their own terminal.
pub(crate) fn broker_exposure_warning(broker: &crate::config::BrokerConfig) -> Option<String> {
    (broker.enabled && !crate::broker::origin::is_loopback_bind(&broker.bind))
        .then(|| crate::broker::origin::non_loopback_bind_warning(&broker.bind))
}

/// Prints [`broker_exposure_warning`] on stderr when there is one.
pub(crate) fn warn_if_broker_is_exposed(
    broker: &crate::config::BrokerConfig,
    out: &mut dyn Output,
) {
    if let Some(warning) = broker_exposure_warning(broker) {
        out.warn(&warning);
    }
}

/// Error returned when add/remove is invoked on a live session an earlier
/// binary built with the whole-window tiled layout.
///
/// `add` and `remove` work on every session built with the agent grid, bare
/// and supervised alike — the grid is what the incremental re-tile builders
/// can extend. The tiled layout cannot be extended in place, and re-tiling a
/// live window into a grid would move every running pane under the user, so
/// the refusal names the layout (not the session's mode) and points at the one
/// thing that fixes it: stop the session and start it again, which rebuilds it
/// as a grid. No release version is cited — the user cannot act on one.
pub(crate) fn legacy_tiled_layout_unsupported(session_name: &SessionName, verb: &str) -> PawError {
    PawError::SessionError(format!(
        "`git paw {verb}` cannot change session '{session_name}': its panes are the earlier tiled \
         layout, which cannot be re-tiled while the session runs. Stop the session and run \
         `git paw start` to relaunch it in the agent grid layout, then `git paw {verb}` will work."
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The host command shell-quotes the binary, the session name and the log
    /// path, so a space in any of them cannot word-split in the surface's
    /// shell.
    #[test]
    fn broker_host_command_shell_quotes_every_value() {
        let cmd = broker_host_command_for(
            std::path::Path::new("/Users/My User/bin/git-paw"),
            &crate::domain::SessionName::from_recorded("paw-demo".to_string()),
            std::path::Path::new("/state dir/paw-demo.broker.log"),
            None,
        );
        assert_eq!(
            cmd,
            "'/Users/My User/bin/git-paw' __broker --session 'paw-demo' \
             --log-path '/state dir/paw-demo.broker.log'"
        );
        // The port the launcher chose rides along for a fresh launch.
        let with_port = broker_host_command_for(
            std::path::Path::new("/bin/git-paw"),
            &crate::domain::SessionName::from_recorded("paw-demo".to_string()),
            std::path::Path::new("/s/x.log"),
            Some(9321),
        );
        assert!(with_port.ends_with(" --port 9321"), "{with_port}");
    }

    /// A broker that is not answering fails the wait with the port named, and
    /// a host that exits fails it at once rather than after the budget.
    #[test]
    fn a_host_that_exits_fails_the_wait_naming_the_port_without_waiting_out_the_budget() {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let started = std::time::Instant::now();
        let err = wait_for_broker_host(
            &format!("http://127.0.0.1:{port}"),
            port,
            std::path::Path::new("/repo"),
            std::time::Duration::from_secs(10),
            || false,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains(&port.to_string()), "got {err}");
        assert!(started.elapsed() < std::time::Duration::from_secs(3));

        let err = wait_for_broker_host(
            &format!("http://127.0.0.1:{port}"),
            port,
            std::path::Path::new("/repo"),
            std::time::Duration::from_millis(300),
            || true,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains(&port.to_string()), "got {err}");
    }

    /// `broker-runtime` "A fresh launch registers its agents with the host":
    /// each agent's `POST /watch` carries its spec id when it has one.
    #[test]
    fn launch_registrations_carry_each_agents_spec_id() {
        use std::io::{Read, Write};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let mut bodies = Vec::new();
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = vec![0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                bodies.push(String::from_utf8_lossy(&buf[..n]).to_string());
                let _ = stream.write_all(
                    b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                );
            }
            bodies
        });

        let entry = |branch: &str, spec_id: Option<&str>| crate::session::WorktreeEntry {
            branch: branch.to_string(),
            worktree_path: crate::domain::WorktreePath::new(std::path::PathBuf::from(format!(
                "/repo/wt/{branch}"
            ))),
            cli: "claude".to_string(),
            profile: None,
            branch_created: false,
            base_branch: None,
            pending_boot_prompt: None,
            pending_entry_point: None,
            runtime_slot: None,
            cli_session_id: None,
            conversation_started: None,
            spec_id: spec_id.map(str::to_string),
            ..crate::session::test_support::worktree_entry()
        };
        register_agents_with_host(
            &format!("http://{addr}"),
            &[
                entry("feat/x", Some("003-user-list")),
                entry("feat/y", None),
            ],
            &mut crate::commands::CaptureOutput::default(),
        );

        let bodies = server.join().unwrap();
        assert!(bodies[0].starts_with("POST /watch"), "got {}", bodies[0]);
        assert!(
            bodies[0].contains(r#""agent_id":"feat-x""#)
                && bodies[0].contains(r#""spec_id":"003-user-list""#),
            "got {}",
            bodies[0]
        );
        assert!(
            bodies[1].contains(r#""agent_id":"feat-y""#) && !bodies[1].contains("spec_id"),
            "an agent with no spec registers without one; got {}",
            bodies[1]
        );
    }

    // Spec: safe-process-invocation — "Commands sent via send-keys are sent
    // literally or shell-quoted".

    #[test]
    fn dashboard_command_shell_quotes_the_binary_path() {
        for (exe, expected) in [
            // A spaced install path is quoted so the pane's shell keeps it whole.
            (
                "/Users/My User/bin/git-paw",
                "'/Users/My User/bin/git-paw' __dashboard",
            ),
            // A plain path behaves as before: the shell strips the quotes.
            (
                "/usr/local/bin/git-paw",
                "'/usr/local/bin/git-paw' __dashboard",
            ),
            // The `current_exe` fallback still resolves on PATH when quoted.
            ("git-paw", "'git-paw' __dashboard"),
        ] {
            assert_eq!(
                dashboard_command_for(std::path::Path::new(exe)),
                expected,
                "exe: {exe}"
            );
        }
    }

    #[test]
    #[serial_test::serial]
    fn a_spaced_binary_path_launches_the_dashboard_command_in_a_pane() {
        if std::process::Command::new("tmux")
            .arg("-V")
            .output()
            .is_err()
        {
            return;
        }

        // Stand in for an installed git-paw under a path with a space. The
        // stub records the subcommand it was invoked with, which is what
        // proves the pane's shell ran the whole path rather than its first
        // word.
        let dir = tempfile::TempDir::new().unwrap();
        let bin_dir = dir.path().join("My Bin");
        std::fs::create_dir_all(&bin_dir).unwrap();
        let exe = bin_dir.join("git-paw");
        let marker = dir.path().join("launched");
        std::fs::write(
            &exe,
            format!(
                "#!/bin/sh\nprintf %s \"$1\" > '{}'\n",
                marker.to_string_lossy()
            ),
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        }

        crate::test_support::assert_isolated();
        let session = "paw-dashboard-send-probe";
        let target = format!("{session}:0.0");
        let _ = std::process::Command::new("tmux")
            .args(["kill-session", "-t", session])
            .output();
        let created = std::process::Command::new("tmux")
            .args(["new-session", "-d", "-s", session, "-x", "200", "-y", "50"])
            .status()
            .expect("create probe session");
        assert!(created.success());

        let sent = std::process::Command::new("tmux")
            .args([
                "send-keys",
                "-t",
                &target,
                &dashboard_command_for(&exe),
                "Enter",
            ])
            .status()
            .expect("send dashboard command");
        assert!(sent.success());

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        let mut launched = String::new();
        while std::time::Instant::now() < deadline {
            launched = std::fs::read_to_string(&marker).unwrap_or_default();
            if !launched.is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }

        let _ = std::process::Command::new("tmux")
            .args(["kill-session", "-t", session])
            .output();

        assert_eq!(
            launched, "__dashboard",
            "the pane's shell did not launch the spaced binary path with its subcommand"
        );
    }

    // `git-add-remove-branch` — "Hot-attach works on every grid session": the
    // only refusal left names the tiled LAYOUT, never the session's mode.
    // (Replaces the tests that pinned the removed bare-session refusal.)

    #[test]
    fn the_tiled_layout_refusal_names_the_layout_and_the_fix() {
        for (session, verb) in [("test-session", "add"), ("my-session", "remove")] {
            let msg = legacy_tiled_layout_unsupported(
                &crate::domain::SessionName::from_recorded(session.to_string()),
                verb,
            )
            .to_string();

            assert!(msg.contains(session), "error must name the session: {msg}");
            assert!(msg.contains(verb), "error must name the command: {msg}");
            assert!(
                msg.contains("tiled"),
                "error must name the tiled layout as the reason: {msg}"
            );
            assert!(
                msg.contains("Stop the session") && msg.contains("git paw start"),
                "error must tell the user to stop and start the session again: {msg}"
            );
        }
    }

    #[test]
    fn the_tiled_layout_refusal_blames_the_layout_not_the_mode() {
        let msg = legacy_tiled_layout_unsupported(
            &crate::domain::SessionName::from_recorded("test-session".to_string()),
            "add",
        )
        .to_string();

        // The removed requirement refused a session for being bare and sent
        // the user to supervisor mode. Both are gone: bare grid sessions are
        // hot-attachable, and there is no supervisor mode to switch to.
        assert!(
            !msg.contains("bare") && !msg.contains("supervisor"),
            "the refusal must not blame the session's mode: {msg}"
        );
        for version in ["v0.6.0", "v1.0.0", "v0.18"] {
            assert!(
                !msg.contains(version),
                "error must not cite a release version ({version}): {msg}"
            );
        }
    }

    // Gate review item 6: the broker's own warning lands in the dashboard
    // pane just before it switches to the alternate screen, so the launch
    // command must print it too — before the session is created.

    fn broker(enabled: bool, bind: &str) -> crate::config::BrokerConfig {
        crate::config::BrokerConfig {
            enabled,
            bind: bind.to_string(),
            ..Default::default()
        }
    }

    #[test]
    fn a_launch_warns_when_the_broker_is_bound_off_loopback() {
        for bind in ["0.0.0.0", "192.168.1.5", "::"] {
            let warning = broker_exposure_warning(&broker(true, bind))
                .unwrap_or_else(|| panic!("bind {bind} must warn"));
            assert!(warning.contains(bind), "the warning must name the bind");
            assert!(
                warning.contains("reachable from the network without authentication"),
                "the warning must state the exposure, got: {warning}"
            );
        }
    }

    #[test]
    fn a_launch_is_silent_on_a_loopback_bind_or_a_disabled_broker() {
        for bind in ["127.0.0.1", "localhost", "::1"] {
            assert_eq!(
                broker_exposure_warning(&broker(true, bind)),
                None,
                "bind {bind} must not warn"
            );
        }
        assert_eq!(
            broker_exposure_warning(&broker(false, "0.0.0.0")),
            None,
            "a disabled broker is never started, so it must not warn"
        );
    }

    /// A launch that loses the session name to another `start` (its
    /// `open_session` fails, creating nothing) never closes that other
    /// launch's live session.
    #[test]
    fn a_failed_open_never_closes_a_session_it_did_not_create() {
        use crate::session::SessionMode;
        use crate::surface::SessionLayout;
        use crate::terminal::fake::{FakeBackend, Operation};
        use crate::terminal::{SessionLiveness, SessionPlan, SurfaceSpec, TerminalBackend};

        let repo = tempfile::TempDir::new().unwrap();
        let name = crate::domain::SessionName::from_recorded("paw-proj".to_string());
        let plan = SessionPlan {
            name: name.clone(),
            mode: SessionMode::Bare,
            dashboard: None,
            surfaces: vec![SurfaceSpec {
                label: "feat/a".to_string(),
                owner: repo.path().join("wt-a"),
                launch_command: "claude".to_string(),
                ..Default::default()
            }],
            env: Vec::new(),
            mouse: false,
            show_labels: false,
            grid: crate::surface::GridSettings::default(),
            ..crate::terminal::test_support::session_plan()
        };
        let fake = FakeBackend::new();
        fake.script_session("paw-proj", true, SessionLiveness::Alive);
        fake.fail_open_session("duplicate session: paw-proj");

        let result = launch_session(
            &fake,
            &plan,
            &SessionLayout::planned(SessionMode::Bare, false, false),
            None,
            &mut crate::commands::CaptureOutput::default(),
        );

        assert!(result.is_err(), "the launch fails");
        assert!(
            !fake
                .operations()
                .iter()
                .any(|op| matches!(op, Operation::CloseSession(_))),
            "the other launch's session is not closed: {:?}",
            fake.operations()
        );
        assert!(
            fake.session_alive(&name).unwrap(),
            "the winner keeps running"
        );
    }

    /// Session logging is wired through the port on every launch path: after
    /// the session opens, each coding-agent surface (from the layout's first
    /// agent position) streams to its branch's log, before the grid is evened.
    #[test]
    fn launch_session_streams_each_coding_surface_to_its_log_before_the_layout() {
        use crate::session::SessionMode;
        use crate::surface::SessionLayout;
        use crate::terminal::fake::{FakeBackend, Operation};
        use crate::terminal::{SessionPlan, SurfaceSpec, TerminalBackend};

        let repo = tempfile::TempDir::new().unwrap();
        let spec = |x: &str| SurfaceSpec {
            label: format!("feat/{x}"),
            owner: repo.path().join(format!("wt-{x}")),
            launch_command: "claude".to_string(),
            ..Default::default()
        };
        let plan = SessionPlan {
            name: crate::domain::SessionName::from_recorded("paw-proj".to_string()),
            mode: SessionMode::Bare,
            dashboard: Some(SurfaceSpec {
                label: "dashboard".to_string(),
                owner: repo.path().to_path_buf(),
                launch_command: "git-paw __dashboard".to_string(),
                ..Default::default()
            }),
            surfaces: vec![spec("a"), spec("b")],
            env: Vec::new(),
            mouse: false,
            show_labels: false,
            grid: crate::surface::GridSettings::default(),
            ..crate::terminal::test_support::session_plan()
        };
        let layout = SessionLayout::planned(SessionMode::Bare, true, true);
        let session = crate::domain::SessionName::from_recorded("paw-proj".to_string());
        let record = crate::logging::SessionRecord {
            dir: crate::logging::record_dir(repo.path(), &session, std::time::UNIX_EPOCH),
            capture_terminal: true,
            retain_sessions: None,
        };
        // A symbolic link planted at feat/c's capture path, pointing outside.
        let outside = repo.path().join("outside.txt");
        std::fs::write(&outside, "keep").unwrap();
        std::fs::create_dir_all(&record.dir).unwrap();
        std::os::unix::fs::symlink(&outside, record.capture_path("feat/c")).unwrap();
        let plan = SessionPlan {
            surfaces: vec![spec("a"), spec("b"), spec("c")],
            ..plan
        };

        let fake = FakeBackend::new();
        let mut out = crate::commands::CaptureOutput::default();
        launch_session(&fake, &plan, &layout, Some(&record), &mut out).unwrap();

        let streamed: Vec<_> = fake
            .operations()
            .into_iter()
            .filter_map(|op| match op {
                Operation::StreamTo { surface, log } => Some((surface, log)),
                _ => None,
            })
            .collect();
        assert_eq!(
            streamed,
            vec![
                (fake.surface_at(&session, 1), record.capture_path("feat/a")),
                (fake.surface_at(&session, 2), record.capture_path("feat/b")),
            ]
        );
        assert!(
            matches!(fake.operations().last(), Some(Operation::Layout { .. })),
            "the grid is evened after the streams start"
        );
        // Each capture file exists owner-only before its stream starts; the
        // symlinked one is skipped with a warning and its target unchanged.
        for branch in ["feat/a", "feat/b"] {
            let mode = std::os::unix::fs::PermissionsExt::mode(
                &std::fs::metadata(record.capture_path(branch))
                    .unwrap()
                    .permissions(),
            );
            assert_eq!(mode & 0o777, 0o600, "{branch}");
        }
        assert!(
            out.warnings.iter().any(|w| w.contains("feat--c.log")),
            "{:?}",
            out.warnings
        );
        assert_eq!(std::fs::read_to_string(&outside).unwrap(), "keep");
    }

    /// `capture_terminal = false` still creates the record, but starts no
    /// output stream.
    #[test]
    fn launch_session_without_terminal_capture_streams_nothing() {
        use crate::session::SessionMode;
        use crate::surface::SessionLayout;
        use crate::terminal::fake::{FakeBackend, Operation};
        use crate::terminal::{SessionPlan, SurfaceSpec};

        let repo = tempfile::TempDir::new().unwrap();
        let plan = SessionPlan {
            name: crate::domain::SessionName::from_recorded("paw-proj".to_string()),
            surfaces: vec![SurfaceSpec {
                label: "feat/a".to_string(),
                owner: repo.path().to_path_buf(),
                launch_command: "claude".to_string(),
                ..Default::default()
            }],
            ..crate::terminal::test_support::session_plan()
        };
        let record = crate::logging::SessionRecord {
            dir: repo.path().join(".git-paw/logs/paw-proj-19700101T000000Z"),
            capture_terminal: false,
            retain_sessions: None,
        };
        let fake = FakeBackend::new();
        launch_session(
            &fake,
            &plan,
            &SessionLayout::planned(SessionMode::Bare, false, false),
            Some(&record),
            &mut crate::commands::CaptureOutput::default(),
        )
        .unwrap();

        assert!(
            !fake
                .operations()
                .iter()
                .any(|op| matches!(op, Operation::StreamTo { .. }))
        );
        let mode = std::os::unix::fs::PermissionsExt::mode(
            &std::fs::metadata(&record.dir).unwrap().permissions(),
        );
        assert_eq!(mode & 0o777, 0o700);
    }

    /// A fresh launch prunes the oldest per-run records beyond
    /// `retain_sessions` and reports the count; unset retention and recovery
    /// never prune.
    #[test]
    fn only_a_fresh_launch_prunes_records_beyond_retention() {
        let keep = std::num::NonZeroU32::new;
        // (case, retain, fresh launch?, records left, pruned notice)
        for (case, retain, fresh, left, notice) in [
            (
                "oldest records are pruned",
                keep(2),
                true,
                2,
                Some("Pruned 2 "),
            ),
            ("unset retention keeps everything", None, true, 4, None),
            ("recovery never prunes", keep(1), false, 4, None),
        ] {
            let repo = tempfile::TempDir::new().unwrap();
            let logs = repo.path().join(".git-paw/logs");
            for day in 15..18 {
                std::fs::create_dir_all(logs.join(format!("paw-x-202610{day}T000000Z"))).unwrap();
            }
            let session = Session {
                session_name: SessionName::from_recorded("paw-x".to_string()),
                repo_path: repo.path().to_path_buf(),
                created_at: "2026-10-18T09:15:00Z"
                    .parse::<chrono::DateTime<chrono::Utc>>()
                    .unwrap()
                    .into(),
                ..crate::session::test_support::session()
            };
            let record = crate::logging::SessionRecord::for_session(
                Some(&crate::config::LoggingConfig {
                    enabled: true,
                    capture_terminal: None,
                    retain_sessions: retain,
                }),
                &session,
            )
            .unwrap();
            record.create().unwrap();

            let mut out = crate::commands::CaptureOutput::default();
            if fresh {
                write_launch_record(Some(&record), &session, &mut out);
            } else {
                record
                    .ensure_manifest(&session, &head_commit, std::time::SystemTime::now())
                    .unwrap();
            }

            let records = crate::logging::list_records(repo.path()).unwrap();
            assert_eq!(records.len(), left, "{case}");
            assert_eq!(records[0].name, "paw-x-20261018T091500Z", "{case}");
            let reported = out.warnings.iter().find(|w| w.starts_with("Pruned"));
            assert_eq!(
                reported.map(|w| w.starts_with(notice.unwrap_or("Pruned"))),
                notice.map(|_| true),
                "{case}: {:?}",
                out.warnings
            );
        }
    }

    /// broker-runtime "A failed start persists no credential", the launcher
    /// side: the hand-off is kept out of the host's command line and removed
    /// by the launcher when the host never answers.
    #[test]
    fn a_host_that_fails_to_start_leaves_no_handoff() {
        use crate::terminal::fake::{FakeBackend, Operation};

        let repo = tempfile::TempDir::new().unwrap();
        let handoff = tempfile::TempDir::new().unwrap();
        let fake = FakeBackend::new();

        let result = start_broker_host_in(
            &fake,
            &crate::domain::SessionName::from_recorded("paw-x".to_string()),
            repo.path(),
            &unanswered_broker(),
            std::path::Path::new("/tmp/paw-x.broker.log"),
            Some("launch-cred"),
            handoff.path(),
            std::time::Duration::from_millis(200),
        );

        assert!(result.is_err(), "a host that never answers fails the start");
        assert!(
            !handoff.path().join("paw-x.authority").exists(),
            "the launcher removes the hand-off after a failed start"
        );
        let command = fake
            .operations()
            .into_iter()
            .find_map(|op| match op {
                Operation::SpawnService { command, .. } => Some(command),
                _ => None,
            })
            .expect("the host was spawned");
        assert!(!command.contains("launch-cred"), "{command}");
    }

    /// Starting a host with no credential removes a stale hand-off a killed
    /// launcher left, so the host back-fills instead of enforcing it.
    #[test]
    fn a_host_started_without_a_credential_discards_a_stale_handoff() {
        let repo = tempfile::TempDir::new().unwrap();
        let handoff = tempfile::TempDir::new().unwrap();
        crate::session::write_authority_handoff_in(
            &crate::domain::SessionName::from_recorded("paw-x".to_string()),
            "stale",
            handoff.path(),
        )
        .unwrap();

        let _ = start_broker_host_in(
            &crate::terminal::fake::FakeBackend::new(),
            &crate::domain::SessionName::from_recorded("paw-x".to_string()),
            repo.path(),
            &unanswered_broker(),
            std::path::Path::new("/tmp/paw-x.broker.log"),
            None,
            handoff.path(),
            std::time::Duration::from_millis(200),
        );
        assert!(!handoff.path().join("paw-x.authority").exists());
    }

    /// A broker config on a free loopback port nothing answers.
    fn unanswered_broker() -> crate::config::BrokerConfig {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        crate::config::BrokerConfig {
            enabled: true,
            port: Some(port),
            bind: "127.0.0.1".to_string(),
            ..Default::default()
        }
    }
}
