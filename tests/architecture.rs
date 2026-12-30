//! The dependency rules, which keep every layer testable without the real
//! world:
//!
//! - `core/` decides and never reaches the outside: no processes, files,
//!   network, environment or clock, no parsed arguments, no printing, and
//!   nothing in `adapters/`, `app/` or `cli/`, so every rule in it is tested as
//!   a plain function.
//! - `app/` reaches the outside only through the ports in an `Env` it is
//!   handed: no processes, files, environment, terminal, adapters or command
//!   line, so every use case runs in a test with fakes. Asking whether a path
//!   exists, or for its real name, is allowed: tests give it real folders.

use std::path::Path;

const BANNED: &[&str] = &[
    "std::process",
    "std::fs",
    "std::net",
    "std::env",
    "crate::adapters",
    "crate::app",
    "crate::cli",
    "crate::output",
    "crate::args",
    "Command::new",
    "SystemTime::now",
    "Instant::now",
    "println!",
    "eprintln!",
    "print!(",
    "eprint!(",
    ".exists()",
    ".is_dir()",
    ".is_file()",
    ".canonicalize()",
];

fn rust_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// What `app/` may not use outside its test modules.
const APP_BANNED: &[&str] = &[
    "std::process",
    "std::fs",
    "std::net",
    "std::env",
    "std::io::stdin",
    "std::io::stdout",
    "std::io::stderr",
    "IsTerminal",
    "crate::adapters",
    "crate::cli",
    "Command::new",
    "SystemTime::now",
    "Instant::now",
    "println!",
    "eprintln!",
    "print!(",
    "eprint!(",
];

fn breaks(text: &str) -> Vec<String> {
    breaks_of(text, BANNED)
}

/// The banned names `text` uses before its `#[cfg(test)]` module.
fn breaks_of(text: &str, banned: &[&str]) -> Vec<String> {
    let mut found = Vec::new();
    for (i, line) in text.lines().enumerate() {
        if line.trim_start().starts_with("#[cfg(test)]") {
            break;
        }
        let code = line.split("//").next().unwrap_or("");
        for b in banned {
            if code.contains(b) {
                found.push(format!("line {}: {b}", i + 1));
            }
        }
    }
    found
}

#[test]
fn core_reaches_nothing_outside() {
    let mut files = Vec::new();
    rust_files(
        Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/src/core")),
        &mut files,
    );
    assert!(!files.is_empty(), "src/core has no Rust files");
    let mut all = Vec::new();
    for f in files {
        for b in breaks(&std::fs::read_to_string(&f).unwrap()) {
            all.push(format!("{}: {b}", f.display()));
        }
    }
    assert!(all.is_empty(), "core/ must stay pure:\n{}", all.join("\n"));
}

#[test]
fn app_reaches_the_outside_only_through_its_ports() {
    let mut files = Vec::new();
    rust_files(
        Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/src/app")),
        &mut files,
    );
    assert!(!files.is_empty(), "src/app has no Rust files");
    let mut all = Vec::new();
    // A `tests.rs` beside a module is that module's test module, and `tests/`
    // holds the rest of it.
    let test = |f: &std::path::Path| {
        f.ends_with("tests.rs") || f.parent().is_some_and(|d| d.ends_with("tests"))
    };
    for f in files.into_iter().filter(|f| !test(f)) {
        for b in breaks_of(&std::fs::read_to_string(&f).unwrap(), APP_BANNED) {
            all.push(format!("{}: {b}", f.display()));
        }
    }
    assert!(
        all.is_empty(),
        "app/ must use its ports:\n{}",
        all.join("\n")
    );
}

#[test]
fn the_check_catches_a_break() {
    assert_eq!(
        breaks("use std::fs::read;\n// std::process in a comment\n").len(),
        1
    );
    assert_eq!(
        breaks("let x = crate::adapters::git_cli::SystemGit;").len(),
        1
    );
    for own in [
        "use crate::output::Output;",
        "fn f(a: &crate::args::LandArgs)",
        "p.exists()",
    ] {
        assert_eq!(breaks(own).len(), 1, "{own}");
    }
    assert_eq!(
        breaks_of(
            "let cwd = std::env::current_dir();\n#[cfg(test)]\nmod tests { use std::fs; }\n",
            APP_BANNED
        )
        .len(),
        1,
        "a break before the test module counts; one inside it doesn't"
    );
    assert_eq!(
        breaks_of("    eprintln!(\"x\");", APP_BANNED).len(),
        2,
        "println! and eprintln! both match"
    );
}
