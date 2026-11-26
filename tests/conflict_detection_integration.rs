//! Broker-round-trip integration tests for the conflict detector.
//!
//! Spins up a real broker (`start_broker_with`) with the detector wired
//! in, publishes messages over HTTP just like agents would, and verifies
//! the auto-emitted feedback / question messages reach the right inboxes.
//!
//! Covers `openspec/changes/conflict-detection/tasks.md` items 5.1-5.3.

use std::fmt::Write as _;
use std::time::{Duration, Instant};

use git_paw::broker::{self, BrokerState};
use git_paw::config::{BrokerConfig, ConflictConfig};
use serial_test::serial;

/// Allocates an OS-assigned ephemeral broker port (`bind 127.0.0.1:0`, read
/// back, release), matching `tests/e2e_supervisor_stop.rs::pick_broker_port`.
/// Replaces the former `BASE + (process::id() % N)` scheme (F8 root cause),
/// which keyed the port on the PID modulo a small constant and collided
/// across concurrent test runs.
fn pick_broker_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .expect("bind ephemeral port")
        .local_addr()
        .expect("read local addr")
        .port()
}

/// The test broker's authority credential. Every request below carries it,
/// as a root-side publisher would: the `[conflict-ack]` acknowledgement is
/// `agent.feedback` from `supervisor`, a verdict.
const TEST_AUTHORITY: &str = "test-authority";

fn spawn_test_broker(conflict: Option<&ConflictConfig>) -> (broker::BrokerHandle, String) {
    let mut port = pick_broker_port();
    let mut attempts = 0;
    loop {
        let config = BrokerConfig {
            enabled: true,
            port: Some(port),
            bind: "127.0.0.1".to_string(),
            ..Default::default()
        };
        match broker::start_broker_with(
            &config,
            BrokerState::new(None).with_authority(Some(TEST_AUTHORITY.to_string())),
            Vec::new(),
            conflict.cloned(),
            60,
        ) {
            Ok(handle) => {
                let url = config.url();
                return (handle, url);
            }
            Err(_) if attempts < 10 => {
                port = pick_broker_port();
                attempts += 1;
            }
            Err(e) => panic!("failed to start test broker after retries: {e}"),
        }
    }
}

fn http_request(url: &str, method: &str, path: &str, body: &str) -> (u16, String) {
    use std::io::{Read, Write};
    use std::net::TcpStream;

    let addr = url.strip_prefix("http://").unwrap_or(url);
    let mut stream = TcpStream::connect(addr).expect("connect to broker");
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok();
    stream.set_write_timeout(Some(Duration::from_secs(5))).ok();

    let mut request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\nX-Paw-Authority: {TEST_AUTHORITY}\r\n"
    );
    if !body.is_empty() {
        let _ = write!(
            request,
            "Content-Type: application/json\r\nContent-Length: {}\r\n",
            body.len()
        );
    }
    request.push_str("\r\n");
    request.push_str(body);

    stream.write_all(request.as_bytes()).expect("write request");
    let mut raw = String::new();
    stream.read_to_string(&mut raw).ok();

    let mut parts = raw.splitn(2, "\r\n\r\n");
    let header = parts.next().unwrap_or("");
    let raw_body = parts.next().unwrap_or("").to_string();
    let status_line = header.lines().next().unwrap_or("");
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0);
    // Decode chunked transfer encoding if present.
    let body_text = if header.to_lowercase().contains("transfer-encoding: chunked") {
        decode_chunked(&raw_body)
    } else {
        raw_body
    };
    (status, body_text)
}

fn decode_chunked(body: &str) -> String {
    let mut result = String::new();
    let mut remaining = body;
    loop {
        let line_end = remaining.find("\r\n").unwrap_or(remaining.len());
        let size_str = &remaining[..line_end];
        let size = usize::from_str_radix(size_str.trim(), 16).unwrap_or(0);
        if size == 0 {
            break;
        }
        remaining = &remaining[line_end + 2..];
        if remaining.len() >= size {
            result.push_str(&remaining[..size]);
            remaining = &remaining[size..];
            if remaining.starts_with("\r\n") {
                remaining = &remaining[2..];
            }
        } else {
            break;
        }
    }
    result
}

fn publish(url: &str, payload: &str) {
    let (status, _) = http_request(url, "POST", "/publish", payload);
    assert_eq!(status, 202, "publish should return 202");
}

/// Publishes without asserting success; returns the HTTP status so a test can
/// assert a rejection (used by the unknown-region-kind scenario).
fn try_publish(url: &str, payload: &str) -> u16 {
    let (status, _) = http_request(url, "POST", "/publish", payload);
    status
}

/// Forward-conflict feedback predicate: finds the first `[conflict-detector]`
/// forward-conflict feedback in an inbox poll response.
fn forward_feedback(resp: &serde_json::Value) -> Option<serde_json::Value> {
    let msgs = resp["messages"].as_array()?;
    msgs.iter()
        .find(|m| {
            m["type"] == "agent.feedback"
                && m["payload"]["errors"]
                    .as_array()
                    .and_then(|errs| errs.first()?.as_str())
                    .is_some_and(|s| {
                        s.starts_with("[conflict-detector]") && s.contains("forward conflict")
                    })
        })
        .cloned()
}

/// Asserts that no forward-conflict feedback reaches `agent` within a short
/// settle window (used by the no-conflict scenarios).
fn assert_no_forward_feedback(url: &str, agent: &str) {
    std::thread::sleep(Duration::from_millis(1200));
    let resp = poll(url, agent);
    assert!(
        forward_feedback(&resp).is_none(),
        "{agent} should not receive forward-conflict feedback; got: {resp}"
    );
}

fn poll(url: &str, agent: &str) -> serde_json::Value {
    let (status, body) = http_request(url, "GET", &format!("/messages/{agent}"), "");
    assert_eq!(status, 200, "poll should return 200, body: {body}");
    serde_json::from_str(&body).expect("messages JSON")
}

/// Polls `agent` for up to ~2 seconds waiting for `predicate` to return
/// `Some(value)`. The detector loop runs on its own tick interval; this
/// gives it time to observe and react.
fn poll_until<F, T>(url: &str, agent: &str, mut predicate: F) -> Option<T>
where
    F: FnMut(&serde_json::Value) -> Option<T>,
{
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        let response = poll(url, agent);
        if let Some(v) = predicate(&response) {
            return Some(v);
        }
        std::thread::sleep(Duration::from_millis(80));
    }
    None
}

/// Ensure an inbox exists at the broker for the given agent so subsequent
/// detector-emitted Feedback messages don't get silently dropped.
fn register_agent(url: &str, agent_id: &str) {
    let body = format!(
        r#"{{"type":"agent.status","agent_id":"{agent_id}","payload":{{"status":"idle","modified_files":[]}}}}"#
    );
    publish(url, &body);
}

fn drain_inbox(url: &str, agent: &str) {
    let _ = poll(url, agent);
}

// =========================================================================
// 5.1: Forward conflict over HTTP — both publishers receive
//      [conflict-detector] feedback from supervisor.
// =========================================================================

#[test]
#[serial]
fn forward_conflict_round_trips_over_http() {
    let cfg = ConflictConfig::default();
    let (_handle, url) = spawn_test_broker(Some(&cfg));
    register_agent(&url, "feat-xx");
    register_agent(&url, "feat-yy");
    // Drain the initial agent.status echoes so the predicate below sees
    // only what comes after the intents.
    drain_inbox(&url, "feat-xx");
    drain_inbox(&url, "feat-yy");

    publish(
        &url,
        r#"{"type":"agent.intent","agent_id":"feat-xx","payload":{"files":["src/a.rs","src/b.rs"],"summary":"x","valid_for_seconds":600}}"#,
    );
    publish(
        &url,
        r#"{"type":"agent.intent","agent_id":"feat-yy","payload":{"files":["src/b.rs","src/c.rs"],"summary":"y","valid_for_seconds":600}}"#,
    );

    let predicate = |resp: &serde_json::Value| {
        let msgs = resp["messages"].as_array()?;
        let fb = msgs.iter().find(|m| {
            m["type"] == "agent.feedback"
                && m["payload"]["from"] == "conflict-detector"
                && m["payload"]["errors"]
                    .as_array()
                    .and_then(|errs| errs.first()?.as_str())
                    .is_some_and(|s| {
                        s.starts_with("[conflict-detector]") && s.contains("forward conflict")
                    })
        })?;
        Some(fb.clone())
    };

    let x_fb = poll_until(&url, "feat-xx", predicate)
        .expect("feat-xx should receive forward-conflict feedback over HTTP");
    let y_fb = poll_until(&url, "feat-yy", predicate)
        .expect("feat-yy should receive forward-conflict feedback over HTTP");

    let x_err = x_fb["payload"]["errors"][0].as_str().unwrap();
    assert!(x_err.contains("feat-yy"));
    assert!(x_err.contains("src/b.rs"));
    let y_err = y_fb["payload"]["errors"][0].as_str().unwrap();
    assert!(y_err.contains("feat-xx"));
    assert!(y_err.contains("src/b.rs"));
}

// =========================================================================
// 5.2: In-flight conflict — both branches warned. Escalation hits the
//      supervisor inbox once the window elapses.
//
// We use a 1-second window to keep the test fast (the detector polls
// every 500ms, so two ticks comfortably cover the elapsed window).
// =========================================================================

#[test]
#[serial]
fn in_flight_conflict_round_trips_and_escalates() {
    let cfg = ConflictConfig {
        window_seconds: 1,
        ..ConflictConfig::default()
    };
    let (_handle, url) = spawn_test_broker(Some(&cfg));
    register_agent(&url, "feat-xx");
    register_agent(&url, "feat-yy");
    drain_inbox(&url, "feat-xx");
    drain_inbox(&url, "feat-yy");
    drain_inbox(&url, "orchestrator");

    publish(
        &url,
        r#"{"type":"agent.status","agent_id":"feat-xx","payload":{"status":"working","modified_files":["src/a.rs"]}}"#,
    );
    publish(
        &url,
        r#"{"type":"agent.status","agent_id":"feat-yy","payload":{"status":"working","modified_files":["src/a.rs"]}}"#,
    );

    let fb_pred = |resp: &serde_json::Value| {
        let msgs = resp["messages"].as_array()?;
        msgs.iter()
            .find(|m| {
                m["type"] == "agent.feedback"
                    && m["payload"]["errors"]
                        .as_array()
                        .and_then(|errs| errs.first()?.as_str())
                        .is_some_and(|s| {
                            s.starts_with("[conflict-detector]") && s.contains("in-flight conflict")
                        })
            })
            .cloned()
    };
    assert!(
        poll_until(&url, "feat-xx", fb_pred).is_some(),
        "feat-xx in-flight feedback"
    );
    assert!(
        poll_until(&url, "feat-yy", fb_pred).is_some(),
        "feat-yy in-flight feedback"
    );

    // Wait long enough for the window to elapse and a detector tick to fire.
    std::thread::sleep(Duration::from_secs(2));

    let question_pred = |resp: &serde_json::Value| {
        let msgs = resp["messages"].as_array()?;
        msgs.iter()
            .find(|m| {
                m["type"] == "agent.question"
                    && m["agent_id"] == "conflict-detector"
                    && m["payload"]["question"]
                        .as_str()
                        .is_some_and(|s| s.contains("[conflict-detector]"))
            })
            .cloned()
    };
    let q = poll_until(&url, "orchestrator", question_pred)
        .expect("supervisor inbox should receive an escalation question");
    let text = q["payload"]["question"].as_str().unwrap();
    assert!(text.contains("src/a.rs"));
    assert!(text.contains("feat-xx"));
    assert!(text.contains("feat-yy"));
}

// =========================================================================
// Additive-vs-true in-flight escalation: when BOTH agents declare disjoint
// regions on a shared file, the window-elapsed overlap is downgraded to an
// informational agent.feedback and NOT escalated to the supervisor inbox.
// The full cross-module flow: region intents + status over HTTP → detector
// classifies additive → feedback delivered to both agents, no question.
// =========================================================================

#[test]
#[serial]
fn additive_in_flight_overlap_downgrades_without_escalation() {
    let cfg = ConflictConfig {
        window_seconds: 1,
        ..ConflictConfig::default()
    };
    let (_handle, url) = spawn_test_broker(Some(&cfg));
    register_agent(&url, "feat-xx");
    register_agent(&url, "feat-yy");
    drain_inbox(&url, "feat-xx");
    drain_inbox(&url, "feat-yy");
    drain_inbox(&url, "orchestrator");

    // Both agents declare disjoint ranges on the same file → additive.
    publish(
        &url,
        r#"{"type":"agent.intent","agent_id":"feat-xx","payload":{"files":[{"path":"src/config.rs","regions":[{"kind":"range","start_line":10,"end_line":30}]}],"summary":"x","valid_for_seconds":600}}"#,
    );
    publish(
        &url,
        r#"{"type":"agent.intent","agent_id":"feat-yy","payload":{"files":[{"path":"src/config.rs","regions":[{"kind":"range","start_line":80,"end_line":120}]}],"summary":"y","valid_for_seconds":600}}"#,
    );
    // Both now touch the file → in-flight triple recorded.
    publish(
        &url,
        r#"{"type":"agent.status","agent_id":"feat-xx","payload":{"status":"working","modified_files":["src/config.rs"]}}"#,
    );
    publish(
        &url,
        r#"{"type":"agent.status","agent_id":"feat-yy","payload":{"status":"working","modified_files":["src/config.rs"]}}"#,
    );

    // Wait for the window to elapse and a detector tick to fire the downgrade.
    std::thread::sleep(Duration::from_secs(2));

    // Both agents receive the informational additive-downgrade feedback.
    let downgrade_pred = |resp: &serde_json::Value| {
        let msgs = resp["messages"].as_array()?;
        msgs.iter()
            .find(|m| {
                m["type"] == "agent.feedback"
                    && m["payload"]["errors"]
                        .as_array()
                        .and_then(|errs| errs.first()?.as_str())
                        .is_some_and(|s| {
                            s.starts_with("[conflict-detector]")
                                && s.contains("shared file, additive — resolve at merge")
                                && s.contains("src/config.rs")
                        })
            })
            .cloned()
    };
    assert!(
        poll_until(&url, "feat-xx", downgrade_pred).is_some(),
        "feat-xx should receive the additive-downgrade feedback"
    );
    assert!(
        poll_until(&url, "feat-yy", downgrade_pred).is_some(),
        "feat-yy should receive the additive-downgrade feedback"
    );

    // No escalation question reaches the supervisor inbox for this overlap.
    let supervisor = poll(&url, "orchestrator");
    let question_count = supervisor["messages"].as_array().map_or(0, |msgs| {
        msgs.iter()
            .filter(|m| {
                m["type"] == "agent.question"
                    && m["payload"]["question"]
                        .as_str()
                        .is_some_and(|s| s.contains("[conflict-detector]"))
            })
            .count()
    });
    assert_eq!(
        question_count, 0,
        "additive overlap must not escalate to the supervisor; got: {supervisor}"
    );
}

// =========================================================================
// 5.3: Ownership-violation round trip + escalate_on_violation = false
//      suppresses the supervisor question.
// =========================================================================

#[test]
#[serial]
fn ownership_violation_round_trips_with_optional_escalation() {
    let cfg = ConflictConfig {
        // Disable forward warnings so we only observe ownership signals.
        warn_on_intent_overlap: false,
        escalate_on_violation: false,
        ..ConflictConfig::default()
    };
    let (_handle, url) = spawn_test_broker(Some(&cfg));
    register_agent(&url, "feat-xx");
    register_agent(&url, "feat-yy");
    drain_inbox(&url, "feat-xx");
    drain_inbox(&url, "feat-yy");
    drain_inbox(&url, "orchestrator");

    publish(
        &url,
        r#"{"type":"agent.intent","agent_id":"feat-xx","payload":{"files":["src/a.rs"],"summary":"x","valid_for_seconds":600}}"#,
    );
    publish(
        &url,
        r#"{"type":"agent.intent","agent_id":"feat-yy","payload":{"files":["src/b.rs"],"summary":"y","valid_for_seconds":600}}"#,
    );
    publish(
        &url,
        r#"{"type":"agent.status","agent_id":"feat-yy","payload":{"status":"working","modified_files":["src/a.rs"]}}"#,
    );

    let fb_pred = |resp: &serde_json::Value| {
        let msgs = resp["messages"].as_array()?;
        msgs.iter()
            .find(|m| {
                m["type"] == "agent.feedback"
                    && m["payload"]["errors"]
                        .as_array()
                        .and_then(|errs| errs.first()?.as_str())
                        .is_some_and(|s| {
                            s.starts_with("[conflict-detector]")
                                && s.contains("ownership violation")
                        })
            })
            .cloned()
    };
    let fb = poll_until(&url, "feat-yy", fb_pred).expect("feat-yy should get ownership feedback");
    let err = fb["payload"]["errors"][0].as_str().unwrap();
    assert!(err.contains("src/a.rs"));
    assert!(err.contains("feat-xx"));

    // With escalate_on_violation = false, no question should appear in
    // the supervisor inbox. Give the detector a couple of ticks first so
    // the absence is meaningful.
    std::thread::sleep(Duration::from_millis(1500));
    let supervisor_inbox = poll(&url, "orchestrator");
    let questions: Vec<&serde_json::Value> = supervisor_inbox["messages"]
        .as_array()
        .map(|m| m.iter().filter(|m| m["type"] == "agent.question").collect())
        .unwrap_or_default();
    assert!(
        questions.is_empty(),
        "no question expected when escalate_on_violation = false, got: {questions:?}"
    );
}

// =========================================================================
// Detector inactive when supervisor mode is off (task 4.16 + lifecycle
// requirement). Conflict-detection module is simply not started, so
// overlapping intents produce no auto-emitted messages.
// =========================================================================

#[test]
#[serial]
fn detector_not_started_when_supervisor_disabled() {
    // `None` here means "do not pass a ConflictConfig", i.e. supervisor
    // disabled. Intents still broadcast normally per forward-coordination,
    // but no [conflict-detector] feedback fires.
    let (_handle, url) = spawn_test_broker(None);
    register_agent(&url, "feat-xx");
    register_agent(&url, "feat-yy");
    drain_inbox(&url, "feat-xx");
    drain_inbox(&url, "feat-yy");

    publish(
        &url,
        r#"{"type":"agent.intent","agent_id":"feat-xx","payload":{"files":["src/a.rs"],"summary":"x","valid_for_seconds":600}}"#,
    );
    publish(
        &url,
        r#"{"type":"agent.intent","agent_id":"feat-yy","payload":{"files":["src/a.rs"],"summary":"y","valid_for_seconds":600}}"#,
    );

    std::thread::sleep(Duration::from_millis(1200));

    for who in &["feat-xx", "feat-yy"] {
        let resp = poll(&url, who);
        let detector_feedback_count = resp["messages"].as_array().map_or(0, |msgs| {
            msgs.iter()
                .filter(|m| {
                    m["type"] == "agent.feedback"
                        && m["payload"]["errors"]
                            .as_array()
                            .and_then(|errs| errs.first()?.as_str())
                            .is_some_and(|s| s.starts_with("[conflict-detector]"))
                })
                .count()
        });
        assert_eq!(
            detector_feedback_count, 0,
            "{who} should not receive detector-emitted feedback when supervisor is off"
        );
    }
}

// =========================================================================
// conflict-detector-fn-granularity E2E (tasks 8.1-8.6)
// =========================================================================

/// 8.1: Two intents declaring different functions in the same file produce
/// no forward-conflict warning.
#[test]
#[serial]
fn region_distinct_functions_same_file_no_warning() {
    let cfg = ConflictConfig::default();
    let (_handle, url) = spawn_test_broker(Some(&cfg));
    register_agent(&url, "feat-xx");
    register_agent(&url, "feat-yy");
    drain_inbox(&url, "feat-xx");
    drain_inbox(&url, "feat-yy");

    publish(
        &url,
        r#"{"type":"agent.intent","agent_id":"feat-xx","payload":{"files":[{"path":"src/auth.rs","regions":[{"kind":"function","name":"validate_token"}]}],"summary":"x","valid_for_seconds":600}}"#,
    );
    publish(
        &url,
        r#"{"type":"agent.intent","agent_id":"feat-yy","payload":{"files":[{"path":"src/auth.rs","regions":[{"kind":"function","name":"refresh_session"}]}],"summary":"y","valid_for_seconds":600}}"#,
    );

    assert_no_forward_feedback(&url, "feat-xx");
    assert_no_forward_feedback(&url, "feat-yy");
}

/// 8.2: Two intents declaring the same function produce a warning that names
/// the function.
#[test]
#[serial]
fn region_same_function_warns_with_function_name() {
    let cfg = ConflictConfig::default();
    let (_handle, url) = spawn_test_broker(Some(&cfg));
    register_agent(&url, "feat-xx");
    register_agent(&url, "feat-yy");
    drain_inbox(&url, "feat-xx");
    drain_inbox(&url, "feat-yy");

    publish(
        &url,
        r#"{"type":"agent.intent","agent_id":"feat-xx","payload":{"files":[{"path":"src/auth.rs","regions":[{"kind":"function","name":"validate_token"}]}],"summary":"x","valid_for_seconds":600}}"#,
    );
    publish(
        &url,
        r#"{"type":"agent.intent","agent_id":"feat-yy","payload":{"files":[{"path":"src/auth.rs","regions":[{"kind":"function","name":"validate_token"}]}],"summary":"y","valid_for_seconds":600}}"#,
    );

    let fb = poll_until(&url, "feat-xx", forward_feedback)
        .expect("feat-xx should get a region-level forward conflict");
    let err = fb["payload"]["errors"][0].as_str().unwrap();
    assert!(err.contains("feat-yy"));
    assert!(err.contains("function validate_token"), "got: {err}");
    assert!(err.contains("src/auth.rs"));
}

/// 8.3: One intent with regions + one v0.5.0-shape (no regions) on the same
/// file falls back to a file-level warning (back-compat).
#[test]
#[serial]
fn region_plus_v050_shape_falls_back_to_file_level() {
    let cfg = ConflictConfig::default();
    let (_handle, url) = spawn_test_broker(Some(&cfg));
    register_agent(&url, "feat-xx");
    register_agent(&url, "feat-yy");
    drain_inbox(&url, "feat-xx");
    drain_inbox(&url, "feat-yy");

    publish(
        &url,
        r#"{"type":"agent.intent","agent_id":"feat-xx","payload":{"files":[{"path":"src/auth.rs","regions":[{"kind":"function","name":"validate_token"}]}],"summary":"x","valid_for_seconds":600}}"#,
    );
    publish(
        &url,
        r#"{"type":"agent.intent","agent_id":"feat-yy","payload":{"files":["src/auth.rs"],"summary":"y","valid_for_seconds":600}}"#,
    );

    let fb = poll_until(&url, "feat-yy", forward_feedback)
        .expect("file-level fallback should warn feat-yy");
    let err = fb["payload"]["errors"][0].as_str().unwrap();
    assert!(err.contains("src/auth.rs"));
    // A file-level conflict names no region detail.
    assert!(
        !err.contains("(regions:"),
        "expected file-level warning, got: {err}"
    );
}

/// 8.4: Cross-kind intersection (function vs range) produces a conservative
/// warning carrying the cross-kind hint.
#[test]
#[serial]
fn region_cross_kind_warns_with_hint() {
    let cfg = ConflictConfig::default();
    let (_handle, url) = spawn_test_broker(Some(&cfg));
    register_agent(&url, "feat-xx");
    register_agent(&url, "feat-yy");
    drain_inbox(&url, "feat-xx");
    drain_inbox(&url, "feat-yy");

    publish(
        &url,
        r#"{"type":"agent.intent","agent_id":"feat-xx","payload":{"files":[{"path":"src/auth.rs","regions":[{"kind":"function","name":"validate_token"}]}],"summary":"x","valid_for_seconds":600}}"#,
    );
    publish(
        &url,
        r#"{"type":"agent.intent","agent_id":"feat-yy","payload":{"files":[{"path":"src/auth.rs","regions":[{"kind":"range","start_line":10,"end_line":50}]}],"summary":"y","valid_for_seconds":600}}"#,
    );

    let fb = poll_until(&url, "feat-xx", forward_feedback)
        .expect("cross-kind conflict should warn feat-xx");
    let err = fb["payload"]["errors"][0].as_str().unwrap();
    assert!(
        err.contains("conservatively"),
        "cross-kind warning must carry the hint; got: {err}"
    );
}

/// 8.5: v0.5.0-shape-only intents (plain strings) overlapping on a file
/// produce v0.5.0-equivalent file-level detector behaviour.
#[test]
#[serial]
fn v050_shape_only_intents_warn_file_level() {
    let cfg = ConflictConfig::default();
    let (_handle, url) = spawn_test_broker(Some(&cfg));
    register_agent(&url, "feat-xx");
    register_agent(&url, "feat-yy");
    drain_inbox(&url, "feat-xx");
    drain_inbox(&url, "feat-yy");

    publish(
        &url,
        r#"{"type":"agent.intent","agent_id":"feat-xx","payload":{"files":["src/auth.rs"],"summary":"x","valid_for_seconds":600}}"#,
    );
    publish(
        &url,
        r#"{"type":"agent.intent","agent_id":"feat-yy","payload":{"files":["src/auth.rs"],"summary":"y","valid_for_seconds":600}}"#,
    );

    let fb = poll_until(&url, "feat-xx", forward_feedback)
        .expect("v0.5.0-shape overlap should warn at file level");
    let err = fb["payload"]["errors"][0].as_str().unwrap();
    assert!(err.contains("src/auth.rs"));
    assert!(!err.contains("(regions:"), "got: {err}");
}

/// 8.6: An unknown region kind value causes the publish to be rejected with a
/// 400-class error.
#[test]
#[serial]
fn unknown_region_kind_rejected_at_publish() {
    let cfg = ConflictConfig::default();
    let (_handle, url) = spawn_test_broker(Some(&cfg));
    register_agent(&url, "feat-xx");

    let status = try_publish(
        &url,
        r#"{"type":"agent.intent","agent_id":"feat-xx","payload":{"files":[{"path":"src/auth.rs","regions":[{"kind":"macro","name":"vec"}]}],"summary":"x","valid_for_seconds":600}}"#,
    );
    assert_eq!(status, 400, "unknown region kind must be rejected with 400");
}

// =========================================================================
// Acknowledgement round-trip: an orchestrator publishes the [conflict-ack]
// agent.feedback over HTTP, the detector loop reads it off the broker log,
// and the escalation question is suppressed — while both agents still get
// their initial in-flight warning and the overlap keeps being tracked.
// =========================================================================

/// Finds the initial `[conflict-detector] in-flight conflict` warning in a
/// poll response.
fn in_flight_warning(resp: &serde_json::Value) -> Option<serde_json::Value> {
    let msgs = resp["messages"].as_array()?;
    msgs.iter()
        .find(|m| {
            m["type"] == "agent.feedback"
                && m["payload"]["errors"]
                    .as_array()
                    .and_then(|errs| errs.first()?.as_str())
                    .is_some_and(|s| {
                        s.starts_with("[conflict-detector]") && s.contains("in-flight conflict")
                    })
        })
        .cloned()
}

fn is_detector_question(m: &serde_json::Value) -> bool {
    m["type"] == "agent.question"
        && m["agent_id"] == "conflict-detector"
        && m["payload"]["question"]
            .as_str()
            .is_some_and(|s| s.contains("[conflict-detector]"))
}

/// Finds a `[conflict-detector]` escalation question in a poll response.
fn detector_question(resp: &serde_json::Value) -> Option<serde_json::Value> {
    let msgs = resp["messages"].as_array()?;
    msgs.iter().find(|m| is_detector_question(m)).cloned()
}

/// Counts the `[conflict-detector]` escalation questions sitting in the
/// supervisor inbox. Polling is non-destructive (the helper always asks from
/// seq 0), so this is a running total for the session, not a delta — which
/// is exactly what "escalated at most once" needs to be measured against.
fn detector_question_count(url: &str) -> usize {
    let resp = poll(url, "orchestrator");
    resp["messages"].as_array().map_or(0, |msgs| {
        msgs.iter().filter(|m| is_detector_question(m)).count()
    })
}

#[test]
#[serial]
fn acknowledged_in_flight_conflict_is_not_escalated_over_http() {
    // The window has to outlast the gap between the initial warning landing
    // and the acknowledgement being published, or a slow run escalates
    // before the acknowledgement is in — which would pass for the wrong
    // reason on a fast machine and fail under full-suite load. 5s leaves
    // room for the poll_until deadline above it.
    let cfg = ConflictConfig {
        window_seconds: 5,
        ..ConflictConfig::default()
    };
    let (_handle, url) = spawn_test_broker(Some(&cfg));
    register_agent(&url, "feat-xx");
    register_agent(&url, "feat-yy");
    drain_inbox(&url, "feat-xx");
    drain_inbox(&url, "feat-yy");
    drain_inbox(&url, "orchestrator");

    publish(
        &url,
        r#"{"type":"agent.status","agent_id":"feat-xx","payload":{"status":"working","modified_files":["src/a.rs"]}}"#,
    );
    publish(
        &url,
        r#"{"type":"agent.status","agent_id":"feat-yy","payload":{"status":"working","modified_files":["src/a.rs"]}}"#,
    );

    // Both agents are told they share the file.
    assert!(
        poll_until(&url, "feat-xx", in_flight_warning).is_some(),
        "feat-xx in-flight warning"
    );
    assert!(
        poll_until(&url, "feat-yy", in_flight_warning).is_some(),
        "feat-yy in-flight warning"
    );

    // The orchestrator adjudicates before the window elapses — exactly the
    // payload `sweep.sh conflict-ack` shapes.
    publish(
        &url,
        r#"{"type":"agent.feedback","agent_id":"feat-xx","payload":{"from":"orchestrator","errors":["[conflict-ack] feat-xx feat-yy src/a.rs","reviewed and ruled acceptable"]}}"#,
    );
    publish(
        &url,
        r#"{"type":"agent.feedback","agent_id":"feat-yy","payload":{"from":"orchestrator","errors":["[conflict-ack] feat-xx feat-yy src/a.rs","reviewed and ruled acceptable"]}}"#,
    );

    // Well past the window, with both agents still reporting the file. The
    // total wait here must exceed window_seconds measured from the first
    // sighting, or the assertion below would hold vacuously.
    std::thread::sleep(Duration::from_secs(6));
    publish(
        &url,
        r#"{"type":"agent.status","agent_id":"feat-xx","payload":{"status":"working","modified_files":["src/a.rs"]}}"#,
    );
    std::thread::sleep(Duration::from_secs(2));

    assert_eq!(
        detector_question_count(&url),
        0,
        "an acknowledged conflict must not escalate to the supervisor inbox"
    );
}

#[test]
#[serial]
fn unacknowledged_conflict_survives_a_commit_without_reescalating_over_http() {
    let cfg = ConflictConfig {
        window_seconds: 1,
        ..ConflictConfig::default()
    };
    let (_handle, url) = spawn_test_broker(Some(&cfg));
    register_agent(&url, "feat-xx");
    register_agent(&url, "feat-yy");
    drain_inbox(&url, "feat-xx");
    drain_inbox(&url, "feat-yy");
    drain_inbox(&url, "orchestrator");

    publish(
        &url,
        r#"{"type":"agent.status","agent_id":"feat-xx","payload":{"status":"working","modified_files":["src/a.rs"]}}"#,
    );
    publish(
        &url,
        r#"{"type":"agent.status","agent_id":"feat-yy","payload":{"status":"working","modified_files":["src/a.rs"]}}"#,
    );

    // One escalation after the window.
    std::thread::sleep(Duration::from_secs(2));
    assert!(
        poll_until(&url, "orchestrator", detector_question).is_some(),
        "the first escalation should reach the supervisor inbox"
    );
    assert_eq!(detector_question_count(&url), 1);

    // feat-xx commits: empty set, then the file is back.
    publish(
        &url,
        r#"{"type":"agent.status","agent_id":"feat-xx","payload":{"status":"working","modified_files":[]}}"#,
    );
    std::thread::sleep(Duration::from_millis(600));
    publish(
        &url,
        r#"{"type":"agent.status","agent_id":"feat-xx","payload":{"status":"working","modified_files":["src/a.rs"]}}"#,
    );
    std::thread::sleep(Duration::from_secs(3));

    assert_eq!(
        detector_question_count(&url),
        1,
        "a commit must not re-escalate an already-escalated conflict"
    );
}

// =========================================================================
// The shared task-tracking file (`tasks.md`) every worker ticks its own
// checkbox in is exempt from forward and in-flight overlap; a source
// overlap beside it still conflicts.
// =========================================================================

/// Publishes an intent for `files` as `agent`.
fn publish_intent(url: &str, agent: &str, files: &[&str]) {
    let files = serde_json::to_string(files).unwrap();
    publish(
        url,
        &format!(
            r#"{{"type":"agent.intent","agent_id":"{agent}","payload":{{"files":{files},"summary":"s","valid_for_seconds":600}}}}"#
        ),
    );
}

#[test]
#[serial]
fn two_intents_naming_tasks_md_raise_no_forward_conflict() {
    let (_handle, url) = spawn_test_broker(Some(&ConflictConfig::default()));
    for agent in ["task-t009", "task-t010"] {
        register_agent(&url, agent);
        drain_inbox(&url, agent);
    }
    publish_intent(&url, "task-t009", &["specs/003/tasks.md", "src/store.ts"]);
    publish_intent(&url, "task-t010", &["specs/003/tasks.md", "src/form.ts"]);

    assert_no_forward_feedback(&url, "task-t009");
    assert_no_forward_feedback(&url, "task-t010");
}

#[test]
#[serial]
fn two_tasks_md_writebacks_raise_no_in_flight_conflict() {
    let (_handle, url) = spawn_test_broker(Some(&ConflictConfig::default()));
    for agent in ["task-t009", "task-t010"] {
        register_agent(&url, agent);
        drain_inbox(&url, agent);
    }
    for agent in ["task-t009", "task-t010"] {
        publish(
            &url,
            &format!(
                r#"{{"type":"agent.status","agent_id":"{agent}","payload":{{"status":"working","modified_files":["specs/003/tasks.md"]}}}}"#
            ),
        );
    }

    std::thread::sleep(Duration::from_millis(1200));
    for agent in ["task-t009", "task-t010"] {
        let resp = poll(&url, agent);
        let errors: Vec<&str> = resp["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["type"] == "agent.feedback")
            .filter_map(|m| m["payload"]["errors"][0].as_str())
            .collect();
        assert!(
            !errors.iter().any(|e| e.contains("in-flight conflict")),
            "{agent} got in-flight feedback: {errors:?}"
        );
    }
}

#[test]
#[serial]
fn a_source_overlap_beside_tasks_md_still_conflicts_without_naming_it() {
    let (_handle, url) = spawn_test_broker(Some(&ConflictConfig::default()));
    for agent in ["task-t009", "task-t010"] {
        register_agent(&url, agent);
        drain_inbox(&url, agent);
    }
    publish_intent(&url, "task-t009", &["specs/003/tasks.md", "src/store.ts"]);
    publish_intent(&url, "task-t010", &["specs/003/tasks.md", "src/store.ts"]);

    let fb = poll_until(&url, "task-t010", forward_feedback)
        .expect("a shared source file must still raise a forward conflict");
    let err = fb["payload"]["errors"][0].as_str().unwrap();
    assert!(err.contains("src/store.ts"), "{err}");
    assert!(!err.contains("tasks.md"), "{err}");
}
