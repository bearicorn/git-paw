//! Convention checks for the test suite and CI workflow (`core-ci-hygiene`).

use std::fs;
use std::path::Path;

/// Marks a file whose `sleep <n>` pane never feeds a liveness read, so it
/// needs no [`WAIT_HELPER`] call. The comment must say why.
const EXEMPTION_MARKER: &str = "git-paw-test: stand-in-without-liveness-read";

/// The shared poll every stand-in fixture must use (`tests/helpers/mod.rs`).
const WAIT_HELPER: &str = "wait_for_pane_command(";

/// Whether `body` starts a `sleep <n>` stand-in without the shared wait or a
/// documented exception.
fn misses_the_shared_pane_wait(body: &str) -> bool {
    let starts_stand_in = body.match_indices("\"sleep ").any(|(i, m)| {
        let rest = &body[i + m.len()..];
        let digits = rest.chars().take_while(char::is_ascii_digit).count();
        digits > 0 && rest[digits..].starts_with('"')
    });
    starts_stand_in && !body.contains(WAIT_HELPER) && !body.contains(EXEMPTION_MARKER)
}

/// Every top-level `tests/*.rs` file except this one, as `(name, body)`.
fn test_files() -> Vec<(String, String)> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let mut files: Vec<_> = fs::read_dir(&dir)
        .expect("read tests/")
        .map(|e| e.expect("dir entry").path())
        .filter(|p| p.extension().is_some_and(|e| e == "rs"))
        .filter(|p| !p.ends_with("ci_workflow_conventions.rs"))
        .map(|p| {
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            (name, fs::read_to_string(&p).expect("read test file"))
        })
        .collect();
    files.sort();
    files
}

#[test]
fn stand_in_fixtures_use_the_shared_pane_wait() {
    for (body, flagged) in [
        ("tmux(&[\"new-session\", \"sleep 3600\"]);", true),
        (
            "tmux(&[\"new-session\", \"sleep 3600\"]);\nwait_for_pane_command(&env, t, \"sleep\", d);",
            false,
        ),
        (
            "// git-paw-test: stand-in-without-liveness-read — never read\n\"sleep 300\"",
            false,
        ),
        ("\"while true; do sleep 5; done\"", false),
        ("\"sleep\"", false),
    ] {
        assert_eq!(misses_the_shared_pane_wait(body), flagged, "body: {body}");
    }

    let offenders: Vec<String> = test_files()
        .into_iter()
        .filter(|(_, body)| misses_the_shared_pane_wait(body))
        .map(|(name, _)| name)
        .collect();
    assert!(
        offenders.is_empty(),
        "these tests/ files start a `sleep <n>` pane stand-in but never call \
         helpers::wait_for_pane_command (add the wait before the first liveness read, \
         or a `{EXEMPTION_MARKER}` comment saying why none is needed): {offenders:?}"
    );
}

/// The `msrv` job's toolchain (`dtolnay/rust-toolchain@<v>`) and the
/// `cargo +<v>` override in its command, read as text from `ci.yml`.
/// Also returns whether the command checks `--all-targets`.
fn msrv_job(ci: &str) -> (Option<String>, Option<String>, bool) {
    let job: Vec<&str> = ci
        .lines()
        .skip_while(|l| l.trim_end() != "  msrv:")
        .skip(1)
        .take_while(|l| l.is_empty() || l.starts_with("   ") || l.trim_start().starts_with('#'))
        .collect();
    let after = |marker: &str| {
        job.iter().find_map(|l| {
            let rest = &l[l.find(marker)? + marker.len()..];
            let version: String = rest
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.')
                .collect();
            (!version.is_empty()).then_some(version)
        })
    };
    let all_targets = job
        .iter()
        .any(|l| l.contains("cargo +") && l.contains(" check ") && l.contains("--all-targets"));
    (
        after("dtolnay/rust-toolchain@"),
        after("cargo +"),
        all_targets,
    )
}

/// Every mismatch between `rust-version` and the `msrv` job, naming both.
fn msrv_drift(rust_version: &str, ci: &str) -> Vec<String> {
    let (toolchain, cargo, all_targets) = msrv_job(ci);
    let mut problems = Vec::new();
    for (what, found) in [("toolchain", toolchain), ("cargo +<v> override", cargo)] {
        match found {
            Some(v) if v == rust_version => {}
            Some(v) => problems.push(format!(
                "msrv job {what} is {v} but Cargo.toml rust-version is {rust_version}"
            )),
            None => problems.push(format!("msrv job has no {what}")),
        }
    }
    if !all_targets {
        problems.push("msrv job does not run `cargo +<v> check --all-targets`".to_string());
    }
    problems
}

#[test]
fn the_msrv_job_checks_all_targets_on_the_declared_rust_version() {
    let job = |toolchain: &str, run: &str| {
        format!(
            "jobs:\n  msrv:\n    steps:\n      - uses: dtolnay/rust-toolchain@{toolchain}\n      \
             - run: {run}\n\n  test:\n    steps:\n      - uses: dtolnay/rust-toolchain@stable\n"
        )
    };
    let raised = msrv_drift(
        "1.97",
        &job("1.96", "cargo +1.96 check --all-targets --locked"),
    );
    assert!(
        raised
            .iter()
            .any(|p| p.contains("1.97") && p.contains("1.96")),
        "raising rust-version alone must fail naming both: {raised:?}"
    );
    assert!(
        msrv_drift(
            "1.96",
            &job("1.96", "cargo +1.96 check --all-targets --locked")
        )
        .is_empty()
    );
    assert_eq!(
        msrv_drift("1.96", &job("1.96", "cargo +1.96 check --locked")).len(),
        1,
        "a check without --all-targets must fail"
    );
    assert_eq!(msrv_drift("1.96", "jobs:\n  test:\n").len(), 3);

    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let manifest: toml::Table =
        toml::from_str(&fs::read_to_string(root.join("Cargo.toml")).expect("read Cargo.toml"))
            .expect("Cargo.toml is TOML");
    let rust_version = manifest
        .get("package")
        .and_then(|p| p.get("rust-version"))
        .and_then(toml::Value::as_str)
        .expect("Cargo.toml declares package.rust-version");
    let ci = fs::read_to_string(root.join(".github/workflows/ci.yml")).expect("read ci.yml");
    let problems = msrv_drift(rust_version, &ci);
    assert!(problems.is_empty(), "{problems:#?}");
}

/// The retired live-session opt-out, spelled so this file does not match it.
const OPT_OUT_VAR: &str = concat!("GIT_PAW_", "ALLOW_LIVE_SESSION");

/// The body lines of `recipe` in `justfile`, without their indentation.
fn recipe_lines<'a>(justfile: &'a str, recipe: &str) -> Vec<&'a str> {
    let header = format!("{recipe}:");
    justfile
        .lines()
        .skip_while(|l| !l.starts_with(&header))
        .skip(1)
        .take_while(|l| l.starts_with([' ', '\t']) || l.is_empty())
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect()
}

/// Problems with a `verify` recipe: it must run the whole suite with no
/// opt-out variable.
fn verify_recipe_problems(justfile: &str) -> Vec<String> {
    let lines = recipe_lines(justfile, "verify");
    let mut problems = Vec::new();
    for want in [
        "cargo nextest run --workspace --all-targets --no-fail-fast",
        "cargo test --workspace --doc",
    ] {
        if !lines.iter().any(|l| l.contains(want)) {
            problems.push(format!("verify must run `{want}`: {lines:?}"));
        }
    }
    problems.extend(
        lines
            .iter()
            .filter(|l| l.contains(OPT_OUT_VAR))
            .map(|l| format!("verify names {OPT_OUT_VAR}: {l}")),
    );
    problems
}

/// Spec: "just verify runs the full guard-neutralised suite".
#[test]
fn verify_recipe_runs_the_suite_without_an_opt_out() {
    let good = "verify: lint deny\n    cargo nextest run --workspace --all-targets --no-fail-fast\n    \
                cargo test --workspace --doc\n    cargo audit\n\nnext:\n    x\n";
    assert!(verify_recipe_problems(good).is_empty());
    let opted_out = format!(
        "verify: lint\n    {OPT_OUT_VAR}=1 cargo nextest run --workspace --all-targets \
         --no-fail-fast\n    cargo test --workspace --doc\n"
    );
    assert!(
        verify_recipe_problems(&opted_out)
            .iter()
            .any(|p| p.contains(OPT_OUT_VAR)),
        "an opt-out fails"
    );
    assert_eq!(
        verify_recipe_problems(
            "verify: lint\n    cargo nextest run --workspace --all-targets\n    \
             cargo test --workspace --doc\n"
        )
        .len(),
        1,
        "a fail-fast run fails"
    );

    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let justfile = fs::read_to_string(root.join("justfile")).expect("read justfile");
    let problems = verify_recipe_problems(&justfile);
    assert!(problems.is_empty(), "{problems:#?}");
}

/// Every `.rs` file under `dir`, recursively.
fn rust_files(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut files = Vec::new();
    for entry in fs::read_dir(dir).expect("read dir").flatten() {
        let path = entry.path();
        if path.is_dir() {
            files.extend(rust_files(&path));
        } else if path.extension().is_some_and(|e| e == "rs") {
            files.push(path);
        }
    }
    files
}

/// Spec: no test refuses to run because a `paw-*` session is live, so no
/// test or crate source reads the retired opt-out.
#[test]
fn no_test_or_source_reads_the_live_session_opt_out() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let offenders: Vec<String> = ["tests", "src"]
        .iter()
        .flat_map(|d| rust_files(&root.join(d)))
        .filter(|p| {
            fs::read_to_string(p)
                .expect("read source file")
                .contains(OPT_OUT_VAR)
        })
        .map(|p| p.strip_prefix(root).unwrap_or(&p).display().to_string())
        .collect();
    assert!(
        offenders.is_empty(),
        "{OPT_OUT_VAR} is still named in {offenders:?}"
    );
}

/// One job of `ci.yml`, read as text: its id and its body lines.
struct Job<'a> {
    id: &'a str,
    lines: Vec<&'a str>,
}

/// The jobs under `jobs:` in a workflow, in file order.
fn jobs(ci: &str) -> Vec<Job<'_>> {
    let mut jobs: Vec<Job> = Vec::new();
    for line in ci.lines().skip_while(|l| l.trim_end() != "jobs:").skip(1) {
        let is_header = line.starts_with("  ")
            && !line.starts_with("   ")
            && !line.trim_start().starts_with('#')
            && line.trim_end().ends_with(':');
        if is_header {
            jobs.push(Job {
                id: line.trim().trim_end_matches(':'),
                lines: Vec::new(),
            });
        } else if let Some(job) = jobs.last_mut() {
            job.lines.push(line);
        }
    }
    jobs
}

impl Job<'_> {
    /// The runner images this job runs on, expanding a `matrix.os` list.
    fn runners(&self) -> Vec<String> {
        let value = |key: &str| {
            self.lines
                .iter()
                .find_map(|l| l.trim().strip_prefix(key).map(str::trim))
        };
        match value("runs-on:") {
            Some(r) if r.contains("matrix.os") => value("os:")
                .unwrap_or_default()
                .trim_matches(['[', ']'])
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect(),
            Some(r) => vec![r.to_string()],
            None => Vec::new(),
        }
    }

    /// Whether a job-level `if:` limits this job to the main branch, so it
    /// never runs against a pushed feature branch.
    fn main_only(&self) -> bool {
        self.lines
            .iter()
            .skip_while(|l| !l.starts_with("    if:"))
            .take_while(|l| l.starts_with("    if:") || l.starts_with("      "))
            .any(|l| l.contains("refs/heads/main"))
    }

    /// The index of the first line that runs the test suite (`cargo test` or
    /// a `cargo llvm-cov` run, not its `report`), if any.
    fn suite_line(&self) -> Option<usize> {
        self.lines.iter().position(|l| {
            let cmd = l.trim().trim_start_matches("run:").trim();
            cmd.starts_with("cargo test")
                || cmd.starts_with("cargo nextest run")
                || (cmd.starts_with("cargo llvm-cov") && !cmd.contains(" report"))
        })
    }

    /// Whether the job sets `TERM=dumb` and unsets `TMUX` before its suite run.
    fn headless(&self) -> bool {
        let Some(suite) = self.suite_line() else {
            return false;
        };
        let before = &self.lines[..suite];
        self.lines.iter().any(|l| l.trim() == "TERM: dumb")
            && before.iter().any(|l| l.trim() == "unset TMUX")
    }
}

/// Every way `ci` breaks the one-run-per-platform rule (`core-ci-hygiene`,
/// "CI matrix expansion").
fn ci_matrix_problems(ci: &str) -> Vec<String> {
    let suite_jobs: Vec<Job> = jobs(ci)
        .into_iter()
        .filter(|j| !j.main_only() && j.suite_line().is_some())
        .collect();
    let on = |os: &str| -> Vec<&Job> {
        suite_jobs
            .iter()
            .filter(|j| j.runners().iter().any(|r| r.starts_with(os)))
            .collect()
    };
    let mut problems = Vec::new();

    let linux = on("ubuntu");
    let linux_ids: Vec<&str> = linux.iter().map(|j| j.id).collect();
    if linux_ids != ["coverage"] {
        problems.push(format!(
            "exactly one Linux job, `coverage`, must run the suite; found {linux_ids:?}"
        ));
    }
    for job in &linux {
        if !job.headless() {
            problems.push(format!(
                "Linux job `{}` must run the suite with TERM=dumb and TMUX unset",
                job.id
            ));
        }
    }

    // nextest skips doctests, so the macOS job runs them with `cargo test`.
    let macos_runs = |want: &str| {
        on("macos").iter().any(|j| {
            j.lines
                .iter()
                .any(|l| l.trim().trim_start_matches("run:").trim().starts_with(want))
        })
    };
    for want in [
        "cargo nextest run --workspace --all-targets",
        "cargo test --workspace --doc",
    ] {
        if !macos_runs(want) {
            problems.push(format!("no macOS job runs `{want}`"));
        }
    }
    problems
}

/// Spec: "Headless Linux job runs the test suite with TERM=dumb", "macOS job
/// runs cargo test" and "Linux runs the suite once".
#[test]
fn ci_runs_the_suite_once_on_headless_linux_and_once_on_macos() {
    let coverage = "  coverage:\n    runs-on: ubuntu-latest\n    env:\n      TERM: dumb\n    \
                    steps:\n      - run: |\n          unset TMUX\n          cargo llvm-cov --no-report\n";
    let macos = "  test:\n    runs-on: ${{ matrix.os }}\n    strategy:\n      matrix:\n        \
                 os: [macos-15]\n    steps:\n      - name: Run tests\n        run: |\n          \
                 cargo nextest run --workspace --all-targets --no-fail-fast\n          \
                 cargo test --workspace --doc\n";
    let docs = "  build-docs:\n    if: >-\n      github.ref == 'refs/heads/main'\n    \
                runs-on: ubuntu-latest\n    steps:\n      - run: cargo llvm-cov --no-report\n";
    let good = format!("jobs:\n{coverage}\n{macos}\n{docs}");
    assert!(
        ci_matrix_problems(&good).is_empty(),
        "{:?}",
        ci_matrix_problems(&good)
    );

    let second_linux = good.replace("[macos-15]", "[macos-15, ubuntu-latest]");
    assert!(
        ci_matrix_problems(&second_linux)
            .iter()
            .any(|p| p.contains("exactly one Linux job")),
        "a second Linux suite run fails"
    );
    let not_headless = good.replace("      TERM: dumb\n", "");
    assert!(
        ci_matrix_problems(&not_headless)
            .iter()
            .any(|p| p.contains("TERM=dumb")),
        "a coverage job without TERM=dumb fails"
    );
    let tmux_kept = good.replace("          unset TMUX\n", "");
    assert!(
        ci_matrix_problems(&tmux_kept)
            .iter()
            .any(|p| p.contains("TMUX unset")),
        "a coverage job that keeps TMUX fails"
    );
    let no_macos = format!("jobs:\n{coverage}\n{docs}");
    assert!(
        ci_matrix_problems(&no_macos)
            .iter()
            .any(|p| p.contains("macOS")),
        "a workflow without a macOS run fails"
    );
    let no_doctests = good.replace("          cargo test --workspace --doc\n", "");
    assert!(
        ci_matrix_problems(&no_doctests)
            .iter()
            .any(|p| p.contains("--doc")),
        "a macOS job that skips the doctests fails"
    );

    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let ci = fs::read_to_string(root.join(".github/workflows/ci.yml")).expect("read ci.yml");
    let problems = ci_matrix_problems(&ci);
    assert!(problems.is_empty(), "{problems:#?}");
}

/// Every command in `ci` that runs the suite without nextest. A `cargo test`
/// must be the doctest run (`--doc`); a `cargo llvm-cov` must run under
/// `nextest` or only build a `report`, which runs no tests.
fn non_nextest_suite_runs(ci: &str) -> Vec<String> {
    ci.lines()
        .map(|l| {
            l.trim()
                .trim_start_matches("- ")
                .trim_start_matches("run:")
                .trim()
        })
        .filter(|cmd| !cmd.starts_with('#'))
        .filter(|cmd| {
            let words: Vec<&str> = cmd.split_whitespace().collect();
            match words.as_slice() {
                ["cargo", "test", ..] => !words.contains(&"--doc"),
                ["cargo", "llvm-cov", sub, ..] => !matches!(*sub, "nextest" | "report"),
                ["cargo", "llvm-cov"] => true,
                _ => false,
            }
        })
        .map(str::to_string)
        .collect()
}

/// Spec: "The docs job's coverage step runs under nextest". The suite is
/// written for one process per test; plain `cargo test` runs a binary's tests
/// as threads of one process.
#[test]
fn every_ci_suite_run_uses_nextest_or_runs_doctests() {
    for (cmd, flagged) in [
        ("run: cargo nextest run --workspace --all-targets", false),
        ("          cargo test --workspace --doc", false),
        (
            "          cargo llvm-cov nextest --no-report --workspace",
            false,
        ),
        (
            "          cargo llvm-cov report --html --output-dir x",
            false,
        ),
        ("        run: cargo test --workspace", true),
        ("          cargo test", true),
        (
            "          cargo llvm-cov --no-report --workspace --all-targets",
            true,
        ),
        ("          # cargo test --workspace", false),
    ] {
        assert_eq!(
            non_nextest_suite_runs(cmd).len(),
            usize::from(flagged),
            "command: {cmd}"
        );
    }

    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let ci = fs::read_to_string(root.join(".github/workflows/ci.yml")).expect("read ci.yml");
    let offenders = non_nextest_suite_runs(&ci);
    assert!(
        offenders.is_empty(),
        "these ci.yml commands run the suite without nextest (use `cargo nextest run`, \
         `cargo llvm-cov nextest`, or `cargo test --doc` for doctests): {offenders:#?}"
    );
}
