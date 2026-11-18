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
    if !lines.contains(&"cargo test --no-fail-fast") {
        problems.push(format!(
            "verify must run `cargo test --no-fail-fast`: {lines:?}"
        ));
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
    let good =
        "verify: lint deny\n    cargo test --no-fail-fast\n    cargo audit\n\nnext:\n    x\n";
    assert!(verify_recipe_problems(good).is_empty());
    let opted_out = format!("verify: lint\n    {OPT_OUT_VAR}=1 cargo test --no-fail-fast\n");
    assert!(
        verify_recipe_problems(&opted_out)
            .iter()
            .any(|p| p.contains(OPT_OUT_VAR)),
        "an opt-out fails"
    );
    assert_eq!(
        verify_recipe_problems("verify: lint\n    cargo test\n").len(),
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
