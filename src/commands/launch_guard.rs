//! Takes down a coordinated launch's session before its receipt exists.
//!
//! A broker-first launch opens its session and broker host, then provisions
//! every worktree, then saves the receipt `git paw stop` reads. Until that
//! save nothing else can find the session, so an error, a panic or an
//! interrupt in between would leave a session and broker host that nothing
//! can stop — and the next `start` would fail on its name and port. A
//! [`HalfLaunched`] guard closes it on every one of those paths unless the
//! launch disarms it once the receipt is saved.

use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::{Mutex, MutexGuard, Once};
use std::time::{Duration, Instant};

use crate::domain::SessionName;
use crate::terminal::TerminalBackend;

use super::Output;

/// The signal the interrupt handler received, or `0` before one arrives.
static INTERRUPTED: AtomicI32 = AtomicI32::new(0);

/// Set once an unattended drive loop owns this process's interrupts: from
/// then on a signal with no half-launched session is the loop's to handle
/// (it winds down through its summary), so this handler leaves it alone.
static HANDED_OFF: AtomicBool = AtomicBool::new(false);

/// Hands this process's `SIGINT`, `SIGTERM` and `SIGHUP` to the unattended
/// drive loop's own handler. Call it once that handler is installed and the
/// launch's receipt is saved.
pub fn hand_off_interrupts() {
    HANDED_OFF.store(true, Ordering::SeqCst);
}

/// Whether the interrupt handler received a signal within `within`.
///
/// A terminal Ctrl-C reaches the running `on_create` hook too (it shares the
/// launch's process group), so the launch can fail on the killed hook before
/// the handler thread runs. A caller that got an error asks this first: when
/// it answers `true` the handler owns the exit — one teardown, one
/// `interrupted` message, exit `128 +` the signal — and the caller must not
/// report its own error.
pub fn launch_interrupted(within: Duration) -> bool {
    let deadline = Instant::now() + within;
    loop {
        if INTERRUPTED.load(Ordering::SeqCst) != 0 {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The one half-launched session in this process, if any.
static HALF_LAUNCHED: Mutex<Option<SessionName>> = Mutex::new(None);

fn half_launched() -> MutexGuard<'static, Option<SessionName>> {
    HALF_LAUNCHED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Closes the recorded session — and with it the broker host in its service
/// surface — when dropped while still armed: the path an error (`?`) or a
/// panic takes.
pub(crate) struct HalfLaunched<'a> {
    backend: &'a dyn TerminalBackend,
}

impl<'a> HalfLaunched<'a> {
    /// Records `session` as this launch's half-built session.
    pub(crate) fn arm(backend: &'a dyn TerminalBackend, session: &SessionName) -> Self {
        *half_launched() = Some(session.clone());
        Self { backend }
    }

    /// The receipt is saved: the session is now `git paw stop`'s to end.
    pub(crate) fn disarm(self) {
        half_launched().take();
        // With nothing recorded, dropping the guard closes nothing.
        drop(self);
    }
}

impl Drop for HalfLaunched<'_> {
    fn drop(&mut self) {
        if let Some(session) = half_launched().take() {
            let _ = self.backend.close_session(&session);
        }
    }
}

/// Installs, once per process, a handler that on SIGINT, SIGTERM or SIGHUP
/// closes a half-launched session, if one is recorded, reports it through
/// `out` and exits `128 +` the signal number (130, 143, 129). Once installed
/// it also stands in for the default action, so it always exits. The entry
/// layer installs it before a coordinated launch.
pub fn guard_launch_interrupts(mut out: Box<dyn Output + Send>) {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(move || {
        std::thread::spawn(move || {
            let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            else {
                return;
            };
            let received = runtime.block_on(async {
                use tokio::signal::unix::{SignalKind, signal};
                let (Ok(mut int), Ok(mut term), Ok(mut hup)) = (
                    signal(SignalKind::interrupt()),
                    signal(SignalKind::terminate()),
                    signal(SignalKind::hangup()),
                ) else {
                    return None;
                };
                loop {
                    let signo = tokio::select! {
                        _ = int.recv() => 2,
                        _ = term.recv() => 15,
                        _ = hup.recv() => 1,
                    };
                    // A drive loop that owns interrupts handles this one.
                    if !HANDED_OFF.load(Ordering::SeqCst) || half_launched().is_some() {
                        return Some(signo);
                    }
                }
            });
            if let Some(signo) = received {
                INTERRUPTED.store(signo, Ordering::SeqCst);
                // Whichever of this handler and the launch's own guard takes
                // the session first closes it; the other finds nothing.
                let closed = half_launched().take().map(|session| {
                    crate::terminal::tmux::TmuxBackend::new().close_session(&session)
                });
                // An `error:` line, like every other failed start.
                match closed {
                    Some(Err(e)) => out.warn(&format!("error: interrupted: {e}")),
                    Some(Ok(())) => out
                        .warn("error: interrupted: the launch stopped and its session was closed"),
                    None => out.warn("error: interrupted: the launch stopped"),
                }
                std::process::exit(128 + signo);
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::fake::{FakeBackend, Operation};
    use serial_test::serial;

    fn session() -> SessionName {
        SessionName::from_recorded("paw-half".to_string())
    }

    fn closed(backend: &FakeBackend) -> bool {
        backend
            .operations()
            .iter()
            .any(|op| matches!(op, Operation::CloseSession(name) if name == "paw-half"))
    }

    #[test]
    #[serial]
    fn an_error_before_the_receipt_closes_the_session() {
        let backend = FakeBackend::new();
        let failing = || -> Result<(), ()> {
            let _guard = HalfLaunched::arm(&backend, &session());
            Err(())
        };
        assert!(failing().is_err());
        assert!(closed(&backend));
    }

    #[test]
    #[serial]
    fn a_panic_before_the_receipt_closes_the_session() {
        let backend = FakeBackend::new();
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = HalfLaunched::arm(&backend, &session());
            panic!("provisioning blew up");
        }));
        assert!(panicked.is_err());
        assert!(closed(&backend));
    }

    #[test]
    #[serial]
    fn a_disarmed_guard_leaves_the_session_running() {
        let backend = FakeBackend::new();
        HalfLaunched::arm(&backend, &session()).disarm();
        assert!(!closed(&backend));
        assert!(half_launched().is_none());
    }
}
