//! The [`Procs`] port on Linux and macOS: process groups, timeouts in awake
//! time, signals, and the lookup of processes working inside a folder.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::adapters::REPO_VARS;
use crate::adapters::clock_sys::awake_now;
use crate::error::{PawError, Result};
use crate::ports::{Activity, ProcInfo, Procs, RunOpts, RunOutput};

const SIGNALS: [i32; 3] = [libc::SIGINT, libc::SIGTERM, libc::SIGHUP];

/// The signals caught so far, shared by everything that has to stop on one.
#[derive(Clone, Default)]
pub struct Signals(Vec<(i32, Arc<AtomicBool>)>);

impl Signals {
    /// The signal that arrived, if one did.
    pub fn arrived(&self) -> Option<i32> {
        self.0
            .iter()
            .find(|(_, f)| f.load(Ordering::SeqCst))
            .map(|(s, _)| *s)
    }

    /// Signals where one arrives after a while.
    #[cfg(test)]
    pub fn arriving(signal: i32, after: Duration) -> Self {
        let flag = Arc::new(AtomicBool::new(false));
        let raise = Arc::clone(&flag);
        thread::spawn(move || {
            thread::sleep(after);
            raise.store(true, Ordering::SeqCst);
        });
        Signals(vec![(signal, flag)])
    }
}

/// Runs programs as child processes, each in its own process group.
#[derive(Default)]
pub struct UnixProcs {
    signals: Signals,
}

impl UnixProcs {
    /// A runner that lets Ctrl-C, `SIGTERM` and `SIGHUP` stop git-paw at once.
    pub fn new() -> Self {
        UnixProcs::default()
    }

    /// The signals it catches, for the terminal to stop asking on one.
    pub fn signals(&self) -> Signals {
        self.signals.clone()
    }

    /// A runner that catches Ctrl-C, `SIGTERM` and `SIGHUP` instead, so the
    /// command can put back what it changed before it exits.
    pub fn catching_signals() -> Result<Self> {
        let mut flags = Vec::new();
        for sig in SIGNALS {
            let flag = Arc::new(AtomicBool::new(false));
            signal_hook::flag::register(sig, Arc::clone(&flag))
                .map_err(|e| PawError::failed(format!("could not catch signal {sig}: {e}")))?;
            flags.push((sig, flag));
        }
        Ok(UnixProcs {
            signals: Signals(flags),
        })
    }
}

fn kill_group(pid: u32, sig: i32) {
    if let Ok(pgid) = i32::try_from(pid) {
        // SAFETY: kill(2) with a negative pid signals that process group; it
        // touches no memory of ours.
        unsafe {
            libc::kill(-pgid, sig);
        }
    }
}

/// One output pipe being read: what came in so far, and the reader.
pub(super) struct Pump {
    text: Arc<Mutex<Vec<u8>>>,
    reader: thread::JoinHandle<()>,
}

impl Pump {
    pub(super) fn start(mut from: impl Read + Send + 'static, log: Option<PathBuf>) -> Self {
        let text = Arc::new(Mutex::new(Vec::new()));
        let into = Arc::clone(&text);
        let reader = thread::spawn(move || {
            let mut file = log.and_then(|p| {
                std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(p)
                    .ok()
            });
            let mut buf = [0u8; 8192];
            while let Ok(n) = from.read(&mut buf) {
                if n == 0 {
                    break;
                }
                if let Some(f) = file.as_mut() {
                    let _ = f.write_all(&buf[..n]);
                }
                if let Ok(mut all) = into.lock() {
                    all.extend_from_slice(&buf[..n]);
                }
            }
        });
        Pump { text, reader }
    }

    pub(super) fn text(&self) -> String {
        self.text
            .lock()
            .map(|t| String::from_utf8_lossy(&t).into_owned())
            .unwrap_or_default()
    }
}

/// How long a command that undoes something still gets after a signal.
const UNDO_LIMIT: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 60 });

/// How long a finished program's output is still read while something it
/// started keeps the pipe open.
const DRAIN: Duration = Duration::from_secs(2);

/// Waits for the pipes of a program that ended. A background process it left
/// (`server &`) holds them open for as long as it runs, so after [`DRAIN`]
/// the program's group is stopped, when it has one of its own, and one that
/// left the group is not waited for.
pub(super) fn drain(pumps: &[&Pump], group: Option<u32>) {
    let open = || pumps.iter().any(|p| !p.reader.is_finished());
    for stop_first in [None, Some(libc::SIGTERM), Some(libc::SIGKILL)] {
        if !open() {
            return;
        }
        match (stop_first, group) {
            (Some(_), None) => return,
            (Some(sig), Some(pid)) => kill_group(pid, sig),
            (None, _) => {}
        }
        let since = Instant::now();
        while open() && since.elapsed() < DRAIN {
            thread::sleep(Duration::from_millis(10));
        }
    }
}

impl Procs for UnixProcs {
    fn run(&self, argv: &[String], opts: &RunOpts) -> Result<RunOutput> {
        use std::os::unix::process::CommandExt;
        if let Some(sig) = self.interrupted().filter(|_| !opts.cleanup) {
            return Err(PawError::Interrupted(sig));
        }
        let (program, rest) = argv
            .split_first()
            .ok_or_else(|| PawError::failed("an empty command was given"))?;
        let mut cmd = Command::new(program);
        for v in REPO_VARS {
            cmd.env_remove(v);
        }
        cmd.args(rest).envs(&opts.env).process_group(0);
        if let Some(cwd) = &opts.cwd {
            cmd.current_dir(cwd);
        }
        if opts.inherit {
            cmd.stdin(Stdio::inherit())
                .stdout(Stdio::inherit())
                .stderr(Stdio::inherit());
        } else {
            let piped = opts.stdin.as_ref().map(|_| Stdio::piped());
            let stdin = piped.unwrap_or_else(Stdio::null);
            cmd.stdin(stdin)
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
        }
        let started = awake_now();
        let mut child = cmd
            .spawn()
            .map_err(|e| PawError::failed(format!("could not run `{program}`: {e}")))?;
        if let (Some(text), Some(mut pipe)) = (&opts.stdin, child.stdin.take()) {
            let text = text.clone();
            thread::spawn(move || {
                let _ = pipe.write_all(text.as_bytes());
            });
        }
        let out = child
            .stdout
            .take()
            .map(|s| Pump::start(s, opts.log.clone()));
        let err = child
            .stderr
            .take()
            .map(|s| Pump::start(s, opts.log.clone()));
        let mut timed_out = false;
        let mut stopped_by_us = false;
        let mut signalled = None;
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if signalled.is_none() && self.interrupted().is_some() {
                signalled = Some(awake_now());
            }
            let longer = |since: Duration, t: Duration| awake_now().saturating_sub(since) > t;
            let over = opts.timeout.is_some_and(|t| longer(started, t))
                || signalled.is_some_and(|s| opts.cleanup && longer(s, UNDO_LIMIT));
            let stop = over || (!opts.cleanup && signalled.is_some());
            if stop && !stopped_by_us {
                timed_out = over;
                stopped_by_us = true;
                kill_group(child.id(), libc::SIGTERM);
                thread::sleep(Duration::from_secs(2));
                kill_group(child.id(), libc::SIGKILL);
            }
            thread::sleep(Duration::from_millis(25));
        };
        let pumps: Vec<&Pump> = out.iter().chain(&err).collect();
        drain(&pumps, Some(child.id()));
        Ok(RunOutput {
            code: status.code(),
            stdout: out.map(|p| p.text()).unwrap_or_default(),
            stderr: err.map(|p| p.text()).unwrap_or_default(),
            timed_out,
            elapsed: awake_now().saturating_sub(started),
        })
    }

    fn which(&self, program: &str) -> Option<PathBuf> {
        if program.contains('/') {
            let p = PathBuf::from(program);
            return p.is_file().then_some(p);
        }
        let path = std::env::var_os("PATH")?;
        std::env::split_paths(&path)
            .map(|d| d.join(program))
            .find(|p| is_executable(p))
    }

    fn working_under(&self, dir: &Path) -> Activity {
        let Ok(dir) = dir.canonicalize() else {
            return Activity::NoneFound;
        };
        let found = if cfg!(target_os = "linux") {
            from_proc(&dir)
        } else {
            from_lsof(&dir)
        };
        match found {
            Ok(list) if list.is_empty() => Activity::NoneFound,
            Ok(list) => Activity::Found(list),
            Err(why) => Activity::Unknown(why),
        }
    }

    fn interrupted(&self) -> Option<i32> {
        self.signals.arrived()
    }

    fn own_pid(&self) -> u32 {
        std::process::id()
    }

    fn pid_alive(&self, pid: u32) -> bool {
        i32::try_from(pid).is_ok_and(|p| {
            // SAFETY: kill(2) with signal 0 only checks that the process exists.
            unsafe { libc::kill(p, 0) == 0 }
        })
    }
}

fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    p.metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

fn me() -> (u32, u32) {
    // SAFETY: getuid(2) has no failure mode and reads no memory of ours.
    (std::process::id(), unsafe { libc::getuid() })
}

fn from_proc(dir: &Path) -> std::result::Result<Vec<ProcInfo>, String> {
    use std::os::unix::fs::MetadataExt;
    let (pid_self, uid) = me();
    let entries = std::fs::read_dir("/proc").map_err(|e| format!("/proc: {e}"))?;
    let mut list = Vec::new();
    for e in entries.flatten() {
        let Some(pid) = e.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else {
            continue;
        };
        if pid == pid_self || e.metadata().map(|m| m.uid()).ok() != Some(uid) {
            continue;
        }
        let Ok(cwd) = std::fs::read_link(e.path().join("cwd")) else {
            continue;
        };
        if cwd.starts_with(dir) {
            let name = std::fs::read_to_string(e.path().join("comm")).unwrap_or_default();
            list.push(ProcInfo {
                pid,
                name: name.trim().to_string(),
            });
        }
    }
    Ok(list)
}

fn from_lsof(dir: &Path) -> std::result::Result<Vec<ProcInfo>, String> {
    let (pid_self, uid) = me();
    let out = Command::new("lsof")
        .args(["-a", "-u", &uid.to_string(), "-d", "cwd", "-F", "pcn"])
        // It lists itself too: git-paw's own child is nobody at work.
        .current_dir("/")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|e| format!("lsof: {e}"))?;
    if !out.status.success() && out.stdout.is_empty() {
        return Err("lsof found nothing it could read".to_string());
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let (mut list, mut pid, mut name) = (Vec::new(), 0u32, String::new());
    for line in text.lines() {
        let (tag, rest) = line.split_at(1.min(line.len()));
        match tag {
            "p" => pid = rest.parse().unwrap_or(0),
            "c" => name = rest.to_string(),
            "n" if pid != pid_self && Path::new(rest).starts_with(dir) => {
                list.push(ProcInfo {
                    pid,
                    name: name.clone(),
                });
            }
            _ => {}
        }
    }
    Ok(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn captures_output_and_exit_code() {
        let p = UnixProcs::new();
        let out = p
            .run(
                &argv(&["sh", "-c", "echo hi; echo err >&2; exit 3"]),
                &RunOpts::default(),
            )
            .unwrap();
        assert_eq!(out.code, Some(3));
        assert_eq!(out.stdout, "hi\n");
        assert_eq!(out.stderr, "err\n");
        assert!(!out.ok());
    }

    #[test]
    fn kills_the_whole_group_after_its_timeout() {
        let p = UnixProcs::new();
        let opts = RunOpts {
            timeout: Some(Duration::from_millis(200)),
            ..RunOpts::default()
        };
        let out = p
            .run(&argv(&["sh", "-c", "sleep 30 & sleep 30; wait"]), &opts)
            .unwrap();
        assert!(out.timed_out);
        assert!(out.elapsed < Duration::from_secs(10));
    }

    #[test]
    fn a_background_child_that_keeps_the_output_open_does_not_hang_the_run() {
        let p = UnixProcs::new();
        let started = Instant::now();
        let out = p
            .run(
                &argv(&["sh", "-c", "sleep 60 & echo done"]),
                &RunOpts::default(),
            )
            .unwrap();
        assert!(out.ok());
        assert_eq!(out.stdout, "done\n");
        assert!(started.elapsed() < Duration::from_secs(20));
    }

    #[test]
    fn a_signal_stops_what_runs_but_not_the_cleanup_that_follows() {
        let p = UnixProcs {
            signals: Signals::arriving(libc::SIGTERM, Duration::from_millis(300)),
        };
        assert_eq!(p.interrupted(), None);
        let out = p.run(&argv(&["sleep", "30"]), &RunOpts::default()).unwrap();
        assert!(!out.ok() && out.elapsed < Duration::from_secs(10));
        assert_eq!(p.interrupted(), Some(libc::SIGTERM));
        let next = argv(&["sh", "-c", "sleep 0.2; echo undone"]);
        let err = p.run(&next, &RunOpts::default()).unwrap_err();
        assert_eq!(err, PawError::Interrupted(libc::SIGTERM), "no next check");
        let undo = RunOpts {
            cleanup: true,
            ..RunOpts::default()
        };
        let out = p.run(&next, &undo).unwrap();
        assert_eq!(out.stdout, "undone\n", "a hook run after it gets to finish");
        let out = p.run(&argv(&["sleep", "8"]), &undo).unwrap();
        assert!(!out.ok(), "but not for ever");
    }

    #[test]
    fn passes_stdin_and_env() {
        let p = UnixProcs::new();
        let mut opts = RunOpts {
            stdin: Some("abc".into()),
            ..RunOpts::default()
        };
        opts.env.insert("PAW_X".into(), "1".into());
        let out = p
            .run(&argv(&["sh", "-c", "cat; echo $PAW_X"]), &opts)
            .unwrap();
        assert_eq!(out.stdout, "abc1\n");
    }

    #[test]
    fn finds_a_process_working_inside_a_folder() {
        let dir = tempfile::tempdir().unwrap();
        let mut child = Command::new("sleep")
            .arg("20")
            .current_dir(dir.path())
            .spawn()
            .unwrap();
        thread::sleep(Duration::from_millis(200));
        let found = UnixProcs::new().working_under(dir.path());
        child.kill().unwrap();
        let _ = child.wait();
        match found {
            Activity::Found(list) => assert!(list.iter().any(|p| p.pid == child.id())),
            Activity::Unknown(_) => {} // no lsof or /proc here: nothing to check
            Activity::NoneFound => panic!("the sleeping child was not found"),
        }
    }

    #[test]
    fn which_finds_sh() {
        assert!(UnixProcs::new().which("sh").is_some());
        assert!(UnixProcs::new().which("no-such-program-paw").is_none());
    }
}
