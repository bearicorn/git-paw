//! The [`Procs`] port on Linux and macOS: process groups, timeouts in awake
//! time, signals, and the lookup of processes working inside a folder.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use crate::adapters::clock_sys::awake_now;
use crate::error::{PawError, Result};
use crate::ports::{Activity, ProcInfo, Procs, RunOpts, RunOutput};

const SIGNALS: [i32; 3] = [libc::SIGINT, libc::SIGTERM, libc::SIGHUP];

/// Runs programs as child processes, each in its own process group.
#[derive(Default)]
pub struct UnixProcs {
    flags: Vec<(i32, Arc<AtomicBool>)>,
}

impl UnixProcs {
    /// A runner that lets Ctrl-C, `SIGTERM` and `SIGHUP` stop git-paw at once.
    pub fn new() -> Self {
        UnixProcs { flags: Vec::new() }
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
        Ok(UnixProcs { flags })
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

fn pump(mut from: impl Read + Send + 'static, log: Option<PathBuf>) -> thread::JoinHandle<String> {
    thread::spawn(move || {
        let mut file = log.and_then(|p| {
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(p)
                .ok()
        });
        let mut all = Vec::new();
        let mut buf = [0u8; 8192];
        while let Ok(n) = from.read(&mut buf) {
            if n == 0 {
                break;
            }
            if let Some(f) = file.as_mut() {
                let _ = f.write_all(&buf[..n]);
            }
            all.extend_from_slice(&buf[..n]);
        }
        String::from_utf8_lossy(&all).into_owned()
    })
}

impl Procs for UnixProcs {
    fn run(&self, argv: &[String], opts: &RunOpts) -> Result<RunOutput> {
        use std::os::unix::process::CommandExt;
        let (program, rest) = argv
            .split_first()
            .ok_or_else(|| PawError::failed("an empty command was given"))?;
        let mut cmd = Command::new(program);
        cmd.args(rest).envs(&opts.env).process_group(0);
        if let Some(cwd) = &opts.cwd {
            cmd.current_dir(cwd);
        }
        if opts.inherit {
            cmd.stdin(Stdio::inherit())
                .stdout(Stdio::inherit())
                .stderr(Stdio::inherit());
        } else {
            let stdin = if opts.stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            };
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
        let out = child.stdout.take().map(|s| pump(s, opts.log.clone()));
        let err = child.stderr.take().map(|s| pump(s, opts.log.clone()));
        let mut timed_out = false;
        let mut stopped_by_us = false;
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            let over = opts
                .timeout
                .is_some_and(|t| awake_now().saturating_sub(started) > t);
            if (over || self.interrupted().is_some()) && !stopped_by_us {
                timed_out = over;
                stopped_by_us = true;
                kill_group(child.id(), libc::SIGTERM);
                thread::sleep(Duration::from_secs(2));
                kill_group(child.id(), libc::SIGKILL);
            }
            thread::sleep(Duration::from_millis(25));
        };
        Ok(RunOutput {
            code: status.code(),
            stdout: out
                .map(|h| h.join().unwrap_or_default())
                .unwrap_or_default(),
            stderr: err
                .map(|h| h.join().unwrap_or_default())
                .unwrap_or_default(),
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
        self.flags
            .iter()
            .find(|(_, f)| f.load(Ordering::SeqCst))
            .map(|(s, _)| *s)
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
