//! The per-pane claim TTL has one canonical definition mirrored by the helper
//! (`supervisor-unattended-operation`).
//!
//! [`CLAIM_TTL`] is the definition; `sweep.sh`'s `CLAIM_TTL_SECONDS` is a
//! declared mirror. This pins the mirror behaviorally: a claim aged just under
//! the TTL is held for both the binary's acquirer and the helper's
//! `claim_is_abandoned`, one aged just over it is abandoned for both, and both
//! sides compute the same claim path.
//!
//! The helper's functions are called directly: the installed `sweep.sh` is
//! sourced with its trailing `main "$@"` dispatch removed, so the real
//! function bodies run rather than a re-implementation of them.

#[path = "helpers/packages.rs"]
mod packages;

#[path = "helpers/script_cmd.rs"]
mod script_cmd;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command as StdCommand;
use std::time::{Duration, SystemTime};

use tempfile::TempDir;

use git_paw::supervisor::claim::{CLAIM_TTL, PaneClaim, claim_path};

const PANE: usize = 3;

/// Calls one `sweep.sh` function: `path <pane>` prints `claim_path`,
/// `abandoned <file> <age-secs>` prints `abandoned` or `held`.
///
/// Sourcing `sweep.sh` still runs its session discovery (Python and tmux;
/// the profile and broker URL resolve on first use), which can take a
/// moment under load, so `abandoned` backdates the claim only once that is
/// done: the age the helper judges is the age the test meant.
const DRIVER: &str = r#"
. "${SWEEP_LIB}"
case "$1" in
  path) claim_path "$2" ;;
  abandoned)
    "${PY}" -c 'import os, sys, time; t = time.time() - float(sys.argv[2]); os.utime(sys.argv[1], (t, t))' "$2" "$3"
    if claim_is_abandoned "$2"; then echo abandoned; else echo held; fi ;;
esac
"#;

struct Repo {
    _dir: TempDir,
    root: PathBuf,
    sweep_lib: PathBuf,
}

impl Repo {
    fn new() -> Self {
        let dir = TempDir::new().expect("tempdir");
        // The helper's root comes from `git rev-parse`, which resolves
        // symlinks (macOS `/var` → `/private/var`); compare in that form.
        let root = dir.path().canonicalize().expect("canonicalize tempdir");
        let git = |args: &[&str]| {
            let out = StdCommand::new("git")
                .current_dir(&root)
                .args(args)
                .output()
                .expect("run git");
            assert!(out.status.success(), "git {args:?} failed");
        };
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.email", "t@e.st"]);
        git(&["config", "user.name", "Test"]);
        fs::write(root.join("README.md"), "x").expect("readme");
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "init"]);

        let sweep = packages::install_helper("sweep.sh", &root.join(".git-paw/scripts"));
        let source = fs::read_to_string(&sweep).expect("read sweep.sh");
        let lib = source
            .trim_end()
            .strip_suffix("main \"$@\"")
            .expect("sweep.sh ends with its `main \"$@\"` dispatch");
        let sweep_lib = sweep.with_file_name("sweep-lib.sh");
        fs::write(&sweep_lib, lib).expect("write sweep-lib.sh");

        Self {
            _dir: dir,
            root,
            sweep_lib,
        }
    }

    fn sweep(&self, args: &[&str]) -> String {
        let out = script_cmd::bash()
            .arg("-c")
            .arg(DRIVER)
            .arg("driver")
            .args(args)
            .env("SWEEP_LIB", &self.sweep_lib)
            .current_dir(&self.root)
            .output()
            .expect("run sweep.sh driver");
        assert!(
            out.status.success(),
            "driver failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    /// Leaves a claim for [`PANE`] whose last touch was `age` ago.
    fn plant_claim(&self, age: Duration) -> PathBuf {
        let path = claim_path(&self.root, PANE);
        fs::create_dir_all(path.parent().expect("claim dir")).expect("mk claim dir");
        let file = fs::File::create(&path).expect("create claim");
        let then = SystemTime::now() - age;
        file.set_times(fs::FileTimes::new().set_accessed(then).set_modified(then))
            .expect("backdate claim");
        path
    }
}

fn rust_treats_as_held(root: &Path) -> bool {
    PaneClaim::try_acquire(root, PANE).is_none()
}

#[test]
fn a_claim_just_under_or_over_the_ttl_is_judged_alike_by_both_senders() {
    for (age, expect_held) in [
        (CLAIM_TTL.saturating_sub(Duration::from_secs(2)), true),
        (CLAIM_TTL + Duration::from_secs(2), false),
    ] {
        let repo = Repo::new();
        let claim = repo.plant_claim(age);

        // The shell check only reads the mtime; the Rust acquirer steals an
        // abandoned claim, so it runs second.
        let shell = repo.sweep(&[
            "abandoned",
            claim.to_str().expect("utf-8 path"),
            &age.as_secs_f64().to_string(),
        ]);
        let rust_held = rust_treats_as_held(&repo.root);

        let expected = if expect_held { "held" } else { "abandoned" };
        assert_eq!(shell, expected, "sweep.sh on a claim aged {age:?}");
        assert_eq!(rust_held, expect_held, "PaneClaim on a claim aged {age:?}");
    }
}

#[test]
fn both_senders_compute_the_same_claim_path() {
    let repo = Repo::new();

    let shell = repo.sweep(&["path", &PANE.to_string()]);

    assert_eq!(PathBuf::from(shell), claim_path(&repo.root, PANE));
}
