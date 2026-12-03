//! `session-logging` "Session recorder subcommand" and "Recording continues
//! across recovery": the hidden `git paw __record` run as the terminal
//! backend runs it, with the surface's output on stdin.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use assert_cmd::Command;
use serde_json::Value;
use tempfile::TempDir;

fn record(path: &Path, cols: &str, rows: &str, input: &[u8]) -> assert_cmd::assert::Assert {
    Command::cargo_bin("git-paw")
        .expect("binary exists")
        .arg("__record")
        .arg(path)
        .args(["--cols", cols, "--rows", rows])
        .write_stdin(input)
        .assert()
}

/// The recording's lines, each parsed as JSON.
fn lines(path: &Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .expect("read recording")
        .lines()
        .map(|l| serde_json::from_str(l).expect(l))
        .collect()
}

/// The `[elapsed, code, data]` events after the header.
fn events(path: &Path) -> Vec<(f64, String, String)> {
    lines(path)
        .into_iter()
        .skip(1)
        .map(|e| {
            (
                e[0].as_f64().unwrap(),
                e[1].as_str().unwrap().to_owned(),
                e[2].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn output_data(path: &Path) -> String {
    events(path)
        .into_iter()
        .filter(|(_, code, _)| code == "o")
        .map(|(_, _, data)| data)
        .collect()
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

#[test]
fn recorder_produces_a_playable_recording() {
    let tmp = TempDir::new().unwrap();
    let out = tmp.path().join("out.cast");
    record(&out, "80", "24", b"hello\x1b[1mworld\x1b[0m").success();

    let header = &lines(&out)[0];
    assert_eq!(header["version"], 2);
    assert_eq!(header["width"], 80);
    assert_eq!(header["height"], 24);
    assert!(header["timestamp"].as_u64().is_some(), "{header}");
    assert_eq!(output_data(&out), "hello\x1b[1mworld\x1b[0m");
    let mode = std::fs::metadata(&out).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
}

#[test]
fn recorder_is_hidden() {
    let out = Command::cargo_bin("git-paw")
        .unwrap()
        .arg("--help")
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(!String::from_utf8_lossy(&out.stdout).contains("__record"));
}

#[test]
fn recorder_refuses_a_symlink() {
    let tmp = TempDir::new().unwrap();
    let target = tmp.path().join("target.txt");
    std::fs::write(&target, "keep").unwrap();
    let link = tmp.path().join("out.cast");
    std::os::unix::fs::symlink(&target, &link).unwrap();

    record(&link, "80", "24", b"data").failure();
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep");
}

#[test]
fn append_after_recovery() {
    let tmp = TempDir::new().unwrap();
    let out = tmp.path().join("out.cast");
    let started = now_secs() - 600;
    std::fs::write(
        &out,
        format!(
            "{{\"version\":2,\"width\":80,\"height\":24,\"timestamp\":{started}}}\n\
             [0.5,\"o\",\"one\"]\n[1.0,\"o\",\"two\"]\n"
        ),
    )
    .unwrap();

    record(&out, "80", "24", b"three").success();

    let headers = lines(&out).iter().filter(|l| l.is_object()).count();
    assert_eq!(headers, 1);
    let events = events(&out);
    assert_eq!(events.len(), 3, "{events:?}");
    assert_eq!(events[2].1, "o");
    assert_eq!(events[2].2, "three");
    assert!(events[2].0 >= 600.0, "{events:?}");
}

#[test]
fn size_change_recorded_on_reopen() {
    let tmp = TempDir::new().unwrap();
    let out = tmp.path().join("out.cast");
    record(&out, "80", "24", b"first").success();
    record(&out, "120", "40", b"second").success();

    let events = events(&out);
    assert_eq!(events[1].1, "r", "{events:?}");
    assert_eq!(events[1].2, "120x40");
    assert_eq!(output_data(&out), "firstsecond");
}

#[test]
fn corrupt_existing_file_left_alone() {
    let tmp = TempDir::new().unwrap();
    let out = tmp.path().join("out.cast");
    std::fs::write(&out, "legacy terminal bytes\n").unwrap();

    record(&out, "80", "24", b"data").failure();
    assert_eq!(
        std::fs::read_to_string(&out).unwrap(),
        "legacy terminal bytes\n"
    );
}
