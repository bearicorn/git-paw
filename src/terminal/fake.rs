//! The fake terminal backend for orchestration-logic tests.
//!
//! [`FakeBackend`] records every operation it receives and answers reads from
//! a script — surfaces and their owners, screens in sequence, foreground
//! processes — so the drive loop, the launch flows, `add` / `remove` and the
//! inventory are tested against the port without spawning a terminal. Logic
//! tests are written once against this fake; each real backend gets smoke
//! tests only.
//!
//! Compiled into the library (not `#[cfg(test)]`) because the binary crate's
//! own unit tests drive it too. Production never constructs one.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::domain::SessionName;
use crate::error::PawError;

use super::{
    GridGeometry, Key, ServiceHandle, SessionLiveness, SessionPlan, SurfaceId, SurfaceInfo,
    SurfacePlacement, SurfaceSpec, TerminalBackend,
};

/// One operation the fake received, in the order it arrived.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Operation {
    /// [`TerminalBackend::open_session`].
    OpenSession(SessionPlan),
    /// [`TerminalBackend::fill_grid`].
    FillGrid(SessionPlan),
    /// [`TerminalBackend::close_session`].
    CloseSession(String),
    /// [`TerminalBackend::set_session_env`].
    SetSessionEnv {
        /// Session.
        session: String,
        /// Variable name.
        key: String,
        /// Value.
        value: String,
    },
    /// [`TerminalBackend::list_surfaces`].
    ListSurfaces(String),
    /// [`TerminalBackend::spawn_surface`].
    SpawnSurface {
        /// Session.
        session: String,
        /// What was spawned.
        spec: SurfaceSpec,
        /// Where.
        placement: SurfacePlacement,
    },
    /// [`TerminalBackend::kill`].
    Kill(SurfaceId),
    /// [`TerminalBackend::label_surface`].
    Label {
        /// Surface.
        surface: SurfaceId,
        /// New label.
        label: String,
    },
    /// [`TerminalBackend::send_text`].
    SendText {
        /// Surface.
        surface: SurfaceId,
        /// Text typed.
        text: String,
    },
    /// [`TerminalBackend::prefill_text`].
    PrefillText {
        /// Surface.
        surface: SurfaceId,
        /// Text left in the composer.
        text: String,
    },
    /// [`TerminalBackend::relaunch_surface`].
    RelaunchSurface {
        /// Surface.
        surface: SurfaceId,
        /// Command re-run.
        command: String,
    },
    /// [`TerminalBackend::answer_dialog`].
    AnswerDialog {
        /// Surface.
        surface: SurfaceId,
        /// Option chosen.
        option: u8,
    },
    /// [`TerminalBackend::send_key`].
    SendKey {
        /// Surface.
        surface: SurfaceId,
        /// Key sent.
        key: Key,
    },
    /// [`TerminalBackend::capture_tail`].
    CaptureTail(SurfaceId),
    /// [`TerminalBackend::capture_styled`].
    CaptureStyled(SurfaceId),
    /// [`TerminalBackend::foreground_process`].
    ForegroundProcess(SurfaceId),
    /// [`TerminalBackend::stream_to`].
    StreamTo {
        /// Surface.
        surface: SurfaceId,
        /// Log file.
        log: PathBuf,
    },
    /// [`TerminalBackend::layout`].
    Layout {
        /// Session.
        session: String,
        /// Grid.
        grid: GridGeometry,
    },
    /// [`TerminalBackend::reflow_rows`].
    ReflowRows {
        /// Session.
        session: String,
        /// Grid.
        grid: GridGeometry,
    },
    /// [`TerminalBackend::attach`].
    Attach(String),
    /// [`TerminalBackend::detach_clients`].
    DetachClients(String),
    /// [`TerminalBackend::spawn_service`].
    SpawnService {
        /// Session.
        session: String,
        /// Service name.
        name: String,
        /// Command the service runs.
        command: String,
        /// Working tree it starts in.
        owner: PathBuf,
    },
    /// [`TerminalBackend::stop_service`].
    StopService(ServiceHandle),
}

impl Operation {
    /// The surface this operation acted on, when it acted on one.
    #[must_use]
    pub fn surface(&self) -> Option<&SurfaceId> {
        match self {
            Operation::Kill(s)
            | Operation::CaptureTail(s)
            | Operation::CaptureStyled(s)
            | Operation::ForegroundProcess(s)
            | Operation::Label { surface: s, .. }
            | Operation::SendText { surface: s, .. }
            | Operation::PrefillText { surface: s, .. }
            | Operation::SendKey { surface: s, .. }
            | Operation::RelaunchSurface { surface: s, .. }
            | Operation::AnswerDialog { surface: s, .. }
            | Operation::StreamTo { surface: s, .. } => Some(s),
            _ => None,
        }
    }

    /// Whether this operation typed into a surface (text, pre-fill, key,
    /// relaunch or dialog answer).
    #[must_use]
    pub fn is_keystroke(&self) -> bool {
        matches!(
            self,
            Operation::SendText { .. }
                | Operation::PrefillText { .. }
                | Operation::SendKey { .. }
                | Operation::RelaunchSurface { .. }
                | Operation::AnswerDialog { .. }
        )
    }
}

/// Scripted answers and the operation log.
#[derive(Debug, Default)]
struct State {
    ops: Vec<Operation>,
    surfaces: HashMap<String, Vec<(usize, Option<PathBuf>)>>,
    screens: HashMap<SurfaceId, VecDeque<Option<String>>>,
    processes: HashMap<SurfaceId, Option<String>>,
    /// Scripted foreground-process readings, consumed one per read (the last
    /// repeats); they take precedence over `processes`.
    process_readings: HashMap<SurfaceId, VecDeque<Option<String>>>,
    alive: HashMap<String, bool>,
    liveness: HashMap<String, SessionLiveness>,
    /// Scripted liveness readings, consumed one per read (the last repeats);
    /// they take precedence over `liveness`.
    liveness_readings: HashMap<String, VecDeque<SessionLiveness>>,
    /// Running services, as `(session, name)`.
    services: HashSet<(String, String)>,
    /// A scripted [`TerminalBackend::open_session`] failure: nothing is
    /// created and the error is returned, as the port's contract requires of
    /// any failure.
    open_session_error: Option<String>,
    /// A scripted [`TerminalBackend::spawn_surface`] failure.
    spawn_surface_error: Option<String>,
}

/// The default foreground process of a surface with none scripted: an agent
/// CLI, not a command interpreter.
pub const DEFAULT_FOREGROUND_PROCESS: &str = "claude";

/// A recording, scripted [`TerminalBackend`].
#[derive(Debug, Default)]
pub struct FakeBackend {
    state: RefCell<State>,
}

impl FakeBackend {
    /// The handle a surface at `position` of `session` gets.
    fn surface_id(session: &str, position: usize) -> SurfaceId {
        SurfaceId::new(format!("{session}#{position}"))
    }

    /// The surface's next scripted screen: each read consumes one, and the
    /// last repeats.
    fn next_screen(&self, surface: &SurfaceId) -> Option<String> {
        let mut state = self.state.borrow_mut();
        let queue = state.screens.get_mut(surface)?;
        if queue.len() > 1 {
            queue.pop_front().flatten()
        } else {
            queue.front().cloned().flatten()
        }
    }

    /// An empty fake: no sessions, no surfaces.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Builder form of [`Self::add_surface`].
    #[must_use]
    pub fn with_surface(self, session: &str, position: usize, owner: Option<&Path>) -> Self {
        self.add_surface(session, position, owner);
        self
    }

    /// Adds a surface at `position` of `session`, owned by `owner`, and
    /// returns its handle.
    pub fn add_surface(&self, session: &str, position: usize, owner: Option<&Path>) -> SurfaceId {
        self.state
            .borrow_mut()
            .surfaces
            .entry(session.to_string())
            .or_default()
            .push((position, owner.map(Path::to_path_buf)));
        Self::surface_id(session, position)
    }

    /// Scripts the screens successive [`TerminalBackend::capture_tail`] reads
    /// of `surface` return, in order; the last one repeats. `None` is a
    /// failed read.
    pub fn script_screens(&self, surface: &SurfaceId, screens: &[Option<&str>]) {
        self.state.borrow_mut().screens.insert(
            surface.clone(),
            screens.iter().map(|s| s.map(str::to_string)).collect(),
        );
    }

    /// Scripts the next [`TerminalBackend::open_session`] to fail with
    /// `message`, creating nothing — for example because another launch
    /// already holds the session name.
    pub fn fail_open_session(&self, message: &str) {
        self.state.borrow_mut().open_session_error = Some(message.to_string());
    }

    /// Scripts the next [`TerminalBackend::spawn_surface`] to fail with
    /// `message`, spawning nothing.
    pub fn fail_spawn_surface(&self, message: &str) {
        self.state.borrow_mut().spawn_surface_error = Some(message.to_string());
    }

    /// Scripts `surface`'s foreground process (`None` is a failed read).
    /// Unscripted surfaces report [`DEFAULT_FOREGROUND_PROCESS`].
    pub fn script_foreground_process(&self, surface: &SurfaceId, process: Option<&str>) {
        self.state
            .borrow_mut()
            .processes
            .insert(surface.clone(), process.map(str::to_string));
    }

    /// Scripts `surface`'s foreground process on successive reads: each read
    /// consumes one reading, and the last repeats.
    pub fn script_foreground_readings(&self, surface: &SurfaceId, readings: &[Option<&str>]) {
        self.state.borrow_mut().process_readings.insert(
            surface.clone(),
            readings.iter().map(|r| r.map(str::to_string)).collect(),
        );
    }

    /// Scripts whether `session` is alive and what liveness it reports.
    pub fn script_session(&self, session: &str, alive: bool, liveness: SessionLiveness) {
        let mut state = self.state.borrow_mut();
        state.alive.insert(session.to_string(), alive);
        state.liveness.insert(session.to_string(), liveness);
    }

    /// Scripts the liveness `session` reports on successive reads: each read
    /// consumes one reading, and the last repeats.
    pub fn script_liveness_readings(&self, session: &str, readings: &[SessionLiveness]) {
        self.state
            .borrow_mut()
            .liveness_readings
            .insert(session.to_string(), readings.iter().copied().collect());
    }

    /// Scripts whether the service `name` of `session` is running, as if
    /// another process had started (or lost) it.
    pub fn script_service(&self, session: &str, name: &str, alive: bool) {
        let key = (session.to_string(), name.to_string());
        let mut state = self.state.borrow_mut();
        if alive {
            state.services.insert(key);
        } else {
            state.services.remove(&key);
        }
    }

    /// Every operation received so far, in order.
    #[must_use]
    pub fn operations(&self) -> Vec<Operation> {
        self.state.borrow().ops.clone()
    }

    /// The operations that acted on `surface`, in order.
    #[must_use]
    pub fn operations_on(&self, surface: &SurfaceId) -> Vec<Operation> {
        self.state
            .borrow()
            .ops
            .iter()
            .filter(|op| op.surface() == Some(surface))
            .cloned()
            .collect()
    }

    fn record(&self, op: Operation) {
        self.state.borrow_mut().ops.push(op);
    }
}

impl TerminalBackend for FakeBackend {
    fn open_session(&self, plan: &SessionPlan) -> Result<(), PawError> {
        self.record(Operation::OpenSession(plan.clone()));
        let mut state = self.state.borrow_mut();
        if let Some(message) = state.open_session_error.take() {
            return Err(PawError::TmuxError(message));
        }
        state.alive.insert(plan.name.to_string(), true);
        let listed = state.surfaces.entry(plan.name.to_string()).or_default();
        for (position, spec) in plan.dashboard.iter().chain(&plan.surfaces).enumerate() {
            listed.push((position, Some(spec.owner.clone())));
        }
        Ok(())
    }

    fn fill_grid(&self, plan: &SessionPlan) -> Result<(), PawError> {
        self.record(Operation::FillGrid(plan.clone()));
        let mut state = self.state.borrow_mut();
        let listed = state.surfaces.entry(plan.name.to_string()).or_default();
        let first = listed.len();
        for (i, spec) in plan.surfaces.iter().enumerate() {
            listed.push((first + i, Some(spec.owner.clone())));
        }
        Ok(())
    }

    fn session_alive(&self, session: &SessionName) -> Result<bool, PawError> {
        let session = session.as_str();
        Ok(self
            .state
            .borrow()
            .alive
            .get(session)
            .copied()
            .unwrap_or(false))
    }

    fn close_session(&self, session: &SessionName) -> Result<(), PawError> {
        let session = session.as_str();
        self.record(Operation::CloseSession(session.to_string()));
        let mut state = self.state.borrow_mut();
        state.alive.insert(session.to_string(), false);
        state.surfaces.remove(session);
        state.services.retain(|(s, _)| s != session);
        Ok(())
    }

    fn set_session_env(
        &self,
        session: &SessionName,
        key: &str,
        value: &str,
    ) -> Result<(), PawError> {
        let session = session.as_str();
        self.record(Operation::SetSessionEnv {
            session: session.to_string(),
            key: key.to_string(),
            value: value.to_string(),
        });
        Ok(())
    }

    fn liveness(
        &self,
        session: &SessionName,
        _created_at: SystemTime,
        _first_agent: usize,
    ) -> SessionLiveness {
        let session = session.as_str();
        let mut state = self.state.borrow_mut();
        if let Some(readings) = state.liveness_readings.get_mut(session) {
            let reading = if readings.len() > 1 {
                readings.pop_front()
            } else {
                readings.front().copied()
            };
            if let Some(reading) = reading {
                return reading;
            }
        }
        state
            .liveness
            .get(session)
            .copied()
            .unwrap_or(SessionLiveness::Stale)
    }

    fn surface_at(&self, session: &SessionName, position: usize) -> SurfaceId {
        Self::surface_id(session.as_str(), position)
    }

    fn list_surfaces(&self, session: &SessionName) -> Result<Vec<SurfaceInfo>, PawError> {
        let session = session.as_str();
        self.record(Operation::ListSurfaces(session.to_string()));
        let listed = self
            .state
            .borrow()
            .surfaces
            .get(session)
            .cloned()
            .unwrap_or_default();
        Ok(listed
            .into_iter()
            .map(|(position, owner)| SurfaceInfo {
                id: Self::surface_id(session, position),
                position,
                owner,
            })
            .collect())
    }

    fn surface_owned_by(
        &self,
        session: &SessionName,
        owner: &Path,
    ) -> Result<Option<SurfaceId>, PawError> {
        Ok(self
            .list_surfaces(session)?
            .into_iter()
            .find(|s| s.owner.as_deref() == Some(owner))
            .map(|s| s.id))
    }

    fn spawn_surface(
        &self,
        session: &SessionName,
        spec: &SurfaceSpec,
        placement: &SurfacePlacement,
    ) -> Result<SurfaceId, PawError> {
        let session = session.as_str();
        self.record(Operation::SpawnSurface {
            session: session.to_string(),
            spec: spec.clone(),
            placement: placement.clone(),
        });
        if let Some(message) = self.state.borrow_mut().spawn_surface_error.take() {
            return Err(PawError::TmuxError(message));
        }
        match placement {
            SurfacePlacement::AppendToGrid { grid, .. } => Ok(self.add_surface(
                session,
                grid.first_agent + grid.agent_count,
                Some(&spec.owner),
            )),
            SurfacePlacement::Before(anchor) => Ok(anchor.clone()),
        }
    }

    fn kill(&self, surface: &SurfaceId) -> Result<(), PawError> {
        self.record(Operation::Kill(surface.clone()));
        Ok(())
    }

    fn label_surface(&self, surface: &SurfaceId, label: &str) -> Result<(), PawError> {
        self.record(Operation::Label {
            surface: surface.clone(),
            label: label.to_string(),
        });
        Ok(())
    }

    fn label_of(&self, surface: &SurfaceId) -> Option<String> {
        self.state
            .borrow()
            .ops
            .iter()
            .rev()
            .find_map(|op| match op {
                Operation::Label { surface: s, label } if s == surface => Some(label.clone()),
                _ => None,
            })
    }

    fn send_text(&self, surface: &SurfaceId, text: &str) -> Result<(), PawError> {
        self.record(Operation::SendText {
            surface: surface.clone(),
            text: text.to_string(),
        });
        Ok(())
    }

    fn prefill_text(&self, surface: &SurfaceId, text: &str) -> Result<(), PawError> {
        self.record(Operation::PrefillText {
            surface: surface.clone(),
            text: text.to_string(),
        });
        Ok(())
    }

    fn relaunch_surface(&self, surface: &SurfaceId, launch_command: &str) -> Result<(), PawError> {
        self.record(Operation::RelaunchSurface {
            surface: surface.clone(),
            command: launch_command.to_string(),
        });
        Ok(())
    }

    fn answer_dialog(&self, surface: &SurfaceId, option: u8) -> Result<(), PawError> {
        self.record(Operation::AnswerDialog {
            surface: surface.clone(),
            option,
        });
        Ok(())
    }

    fn send_key(&self, surface: &SurfaceId, key: Key) -> Result<(), PawError> {
        self.record(Operation::SendKey {
            surface: surface.clone(),
            key,
        });
        Ok(())
    }

    fn capture_tail(&self, surface: &SurfaceId) -> Option<String> {
        self.record(Operation::CaptureTail(surface.clone()));
        self.next_screen(surface)
    }

    fn capture_styled(&self, surface: &SurfaceId) -> Option<String> {
        self.record(Operation::CaptureStyled(surface.clone()));
        self.next_screen(surface)
    }

    fn foreground_process(&self, surface: &SurfaceId) -> Option<String> {
        self.record(Operation::ForegroundProcess(surface.clone()));
        if let Some(queue) = self.state.borrow_mut().process_readings.get_mut(surface) {
            return if queue.len() > 1 {
                queue.pop_front().flatten()
            } else {
                queue.front().cloned().flatten()
            };
        }
        self.state
            .borrow()
            .processes
            .get(surface)
            .cloned()
            .unwrap_or_else(|| Some(DEFAULT_FOREGROUND_PROCESS.to_string()))
    }

    fn stream_to(&self, surface: &SurfaceId, log: &Path) -> Result<(), PawError> {
        self.record(Operation::StreamTo {
            surface: surface.clone(),
            log: log.to_path_buf(),
        });
        Ok(())
    }

    fn layout(&self, session: &SessionName, grid: &GridGeometry) -> Result<(), PawError> {
        let session = session.as_str();
        self.record(Operation::Layout {
            session: session.to_string(),
            grid: *grid,
        });
        Ok(())
    }

    fn reflow_rows(&self, session: &SessionName, grid: &GridGeometry) -> Result<(), PawError> {
        let session = session.as_str();
        self.record(Operation::ReflowRows {
            session: session.to_string(),
            grid: *grid,
        });
        Ok(())
    }

    fn attach(&self, session: &SessionName) -> Result<(), PawError> {
        let session = session.as_str();
        self.record(Operation::Attach(session.to_string()));
        Ok(())
    }

    fn detach_clients(&self, session: &SessionName) -> Result<(), PawError> {
        let session = session.as_str();
        self.record(Operation::DetachClients(session.to_string()));
        Ok(())
    }

    fn spawn_service(
        &self,
        session: &SessionName,
        name: &str,
        command: &str,
        owner: &Path,
    ) -> Result<ServiceHandle, PawError> {
        let session = session.as_str();
        self.record(Operation::SpawnService {
            session: session.to_string(),
            name: name.to_string(),
            command: command.to_string(),
            owner: owner.to_path_buf(),
        });
        self.script_service(session, name, true);
        Ok(ServiceHandle::new(session, name))
    }

    fn service(&self, session: &SessionName, name: &str) -> ServiceHandle {
        let session = session.as_str();
        ServiceHandle::new(session, name)
    }

    fn stop_service(&self, handle: &ServiceHandle) -> Result<(), PawError> {
        self.record(Operation::StopService(handle.clone()));
        self.script_service(handle.session(), handle.name(), false);
        Ok(())
    }

    fn service_alive(&self, handle: &ServiceHandle) -> Result<bool, PawError> {
        Ok(self
            .state
            .borrow()
            .services
            .contains(&(handle.session().to_string(), handle.name().to_string())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screens_play_in_order_and_the_last_repeats() {
        let fake = FakeBackend::new();
        let s = fake.add_surface("paw-x", 1, Some(Path::new("/wt/a")));
        fake.script_screens(&s, &[Some("busy"), None, Some("idle")]);
        assert_eq!(fake.capture_tail(&s).as_deref(), Some("busy"));
        assert_eq!(fake.capture_tail(&s), None, "a scripted failed read");
        assert_eq!(fake.capture_tail(&s).as_deref(), Some("idle"));
        assert_eq!(fake.capture_tail(&s).as_deref(), Some("idle"));
    }

    /// Spec scenario "The fake records a styled read".
    #[test]
    fn a_styled_read_is_recorded_as_its_own_operation() {
        let fake = FakeBackend::new();
        let s = fake.add_surface("paw-x", 1, Some(Path::new("/wt/a")));
        fake.script_screens(&s, &[Some("\x1b[2mhint\x1b[0m")]);
        assert_eq!(
            fake.capture_styled(&s).as_deref(),
            Some("\x1b[2mhint\x1b[0m")
        );
        assert_eq!(
            fake.operations_on(&s),
            vec![Operation::CaptureStyled(s.clone())]
        );
    }

    #[test]
    fn an_unscripted_surface_has_no_screen() {
        let fake = FakeBackend::new();
        let s = fake.add_surface("paw-x", 0, None);
        assert_eq!(fake.capture_tail(&s), None);
    }

    #[test]
    fn listing_reports_scripted_owners_by_position() {
        let fake = FakeBackend::new()
            .with_surface("paw-x", 2, Some(Path::new("/wt/b")))
            .with_surface("paw-x", 1, Some(Path::new("/wt/a")));
        let listed = fake
            .list_surfaces(&crate::domain::SessionName::from_recorded(
                "paw-x".to_string(),
            ))
            .unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0].position, 2);
        assert_eq!(listed[0].owner.as_deref(), Some(Path::new("/wt/b")));
        assert_eq!(
            listed[0].id,
            fake.surface_at(
                &crate::domain::SessionName::from_recorded("paw-x".to_string()),
                2
            )
        );
        assert_eq!(
            fake.surface_owned_by(
                &crate::domain::SessionName::from_recorded("paw-x".to_string()),
                Path::new("/wt/a")
            )
            .unwrap(),
            Some(fake.surface_at(
                &crate::domain::SessionName::from_recorded("paw-x".to_string()),
                1
            ))
        );
    }

    /// `code-architecture`, "Fake backend records services".
    #[test]
    fn fake_backend_records_services() {
        let fake = FakeBackend::new();
        let handle = fake
            .spawn_service(
                &crate::domain::SessionName::from_recorded("paw-x".to_string()),
                "broker",
                "'git-paw' __broker",
                Path::new("/repo"),
            )
            .unwrap();
        let spawned: Vec<Operation> = fake
            .operations()
            .into_iter()
            .filter(|op| matches!(op, Operation::SpawnService { .. }))
            .collect();
        assert_eq!(
            spawned,
            vec![Operation::SpawnService {
                session: "paw-x".into(),
                name: "broker".into(),
                command: "'git-paw' __broker".into(),
                owner: PathBuf::from("/repo"),
            }]
        );
        assert!(fake.service_alive(&handle).unwrap());
        assert_eq!(
            fake.service(
                &crate::domain::SessionName::from_recorded("paw-x".to_string()),
                "broker"
            ),
            handle
        );

        fake.stop_service(&handle).unwrap();
        assert!(
            fake.operations()
                .contains(&Operation::StopService(handle.clone()))
        );
        assert!(!fake.service_alive(&handle).unwrap());
        // A service already gone stops without error.
        fake.stop_service(&handle).unwrap();
    }

    #[test]
    fn a_closed_session_has_no_running_service() {
        let fake = FakeBackend::new();
        let handle = fake
            .spawn_service(
                &crate::domain::SessionName::from_recorded("paw-x".to_string()),
                "broker",
                "cmd",
                Path::new("/repo"),
            )
            .unwrap();
        fake.close_session(&crate::domain::SessionName::from_recorded(
            "paw-x".to_string(),
        ))
        .unwrap();
        assert!(!fake.service_alive(&handle).unwrap());
    }

    #[test]
    fn operations_on_filters_to_one_surface() {
        let fake = FakeBackend::new();
        let a = fake.surface_at(
            &crate::domain::SessionName::from_recorded("paw-x".to_string()),
            1,
        );
        let b = fake.surface_at(
            &crate::domain::SessionName::from_recorded("paw-x".to_string()),
            2,
        );
        fake.send_text(&a, "hi").unwrap();
        fake.send_key(&b, Key::Enter).unwrap();
        fake.send_key(&a, Key::Enter).unwrap();
        assert_eq!(
            fake.operations_on(&a),
            vec![
                Operation::SendText {
                    surface: a.clone(),
                    text: "hi".into()
                },
                Operation::SendKey {
                    surface: a.clone(),
                    key: Key::Enter
                },
            ]
        );
    }
}
