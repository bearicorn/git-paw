//! The composition root: the one place that builds the system adapters and
//! hands them to a use case as an [`Env`].

use crate::adapters::clock_sys::SystemClock;
use crate::adapters::files_fs::FsFiles;
use crate::adapters::git_cli::SystemGit;
use crate::adapters::procs_unix::UnixProcs;
use crate::adapters::store_fs::FsStore;
use crate::adapters::term::Terminal;
use crate::app::{Env, Ports, check_git_version};
use crate::config::load::Places;
use crate::error::Result;
use crate::ports::Git;

/// The environment for the repository the command runs in. With
/// `catch_signals`, Ctrl-C, `SIGTERM` and `SIGHUP` are caught so a use case
/// can put back what it changed.
pub fn open(catch_signals: bool) -> Result<Env> {
    let cwd = std::env::current_dir()?;
    let places = Places::from_env();
    let probe = SystemGit::new(&cwd);
    check_git_version(probe.version()?)?;
    let (main, home) = probe.main_checkout(&cwd)?;
    let procs = if catch_signals {
        UnixProcs::catching_signals()?
    } else {
        UnixProcs::new()
    };
    let ask = Terminal {
        signals: procs.signals(),
    };
    let store = Box::new(FsStore::new(places.state_dir(&home)));
    Env::new(
        Ports {
            git: Box::new(SystemGit {
                signals: procs.signals(),
                ..SystemGit::new(&main)
            }),
            files: Box::new(FsFiles),
            procs: Box::new(procs),
            clock: Box::new(SystemClock),
            ask: Box::new(ask),
        },
        store,
        places,
        (main, home),
        cwd,
    )
}
