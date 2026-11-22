//! The broker's HTTP bodies are shared `broker::wire` types carrying a
//! protocol `schema_version` (`broker-protocol`), driven against a real
//! in-process broker.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::time::Duration;

use git_paw::broker::client::BrokerClient;
use git_paw::broker::messages::{BrokerMessage, StatusPayload};
use git_paw::broker::wire::{LogResponse, SCHEMA_VERSION};
use git_paw::broker::{BrokerHandle, BrokerState, ProbeResult, probe_broker, start_broker};
use git_paw::config::BrokerConfig;

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// A broker on a free port holding one `agent.status` from `feat-x` with a
/// `phase`.
fn broker_with_a_phased_agent() -> (BrokerHandle, String) {
    let port = free_port();
    let config = BrokerConfig {
        enabled: true,
        port: Some(port),
        bind: "127.0.0.1".to_string(),
        ..Default::default()
    };
    let handle = start_broker(&config, BrokerState::new(None), Vec::new()).expect("broker starts");
    let url = format!("http://127.0.0.1:{port}");
    BrokerClient::new(&url)
        .publish(&BrokerMessage::Status {
            agent_id: "feat-x".into(),
            payload: StatusPayload {
                status: "working".into(),
                phase: Some("audit".into()),
                ..StatusPayload::default()
            },
        })
        .expect("publish");
    (handle, url)
}

/// `GET path` on the broker, returning the decoded JSON body.
fn get_json(url: &str, path: &str) -> serde_json::Value {
    let addr = url.strip_prefix("http://").unwrap();
    let mut stream = std::net::TcpStream::connect(addr).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    write!(
        stream,
        "GET {path} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    let body = response.split_once("\r\n\r\n").unwrap().1;
    serde_json::from_str(body).unwrap_or_else(|e| panic!("{path} body is JSON ({e}): {body}"))
}

#[test]
fn status_log_and_messages_declare_the_protocol_schema_version() {
    let (_broker, url) = broker_with_a_phased_agent();

    let status = get_json(&url, "/status");
    assert_eq!(status["schema_version"], SCHEMA_VERSION);
    assert_eq!(status["git_paw"], true);
    assert_eq!(status["version"], env!("CARGO_PKG_VERSION"));

    assert_eq!(get_json(&url, "/log")["schema_version"], SCHEMA_VERSION);
    assert_eq!(
        get_json(&url, "/messages/feat-x")["schema_version"],
        SCHEMA_VERSION
    );
}

#[test]
fn every_status_reader_decodes_the_agent_phase() {
    let (_broker, url) = broker_with_a_phased_agent();

    let drive = git_paw::supervisor::drive::fetch_status_over_http(&url).unwrap();
    let inventory = git_paw::coordination::inventory::fetch_status_agents_over_http(&url).unwrap();
    let client = BrokerClient::new(&url).status().unwrap().agents;

    for (reader, rows) in [
        ("drive", drive),
        ("inventory", inventory),
        ("client", client),
    ] {
        let row = rows
            .iter()
            .find(|r| r.agent_id == "feat-x")
            .unwrap_or_else(|| panic!("{reader} sees feat-x"));
        assert_eq!(row.phase.as_deref(), Some("audit"), "{reader}");
    }
}

#[test]
fn an_undecodable_log_entry_is_skipped() {
    let body = serde_json::json!({
        "schema_version": 1,
        "entries": [
            {"seq": 1, "timestamp_unix_secs": 10, "message": {"type": "supervisor.verify-now", "branch_id": "feat-x"}},
            {"seq": 2, "timestamp_unix_secs": 11, "message": {"type": "agent.unknown"}},
            {"seq": 3, "timestamp_unix_secs": 12, "message": {"type": "supervisor.verify-now", "branch_id": "feat-y"}},
        ],
        "last_seq": 3,
        "epoch": 7,
    })
    .to_string();

    let page = LogResponse::decode_lenient(&body).unwrap();

    let seqs: Vec<u64> = page.entries.iter().map(|e| e.seq).collect();
    assert_eq!(seqs, [1, 3]);
    assert_eq!(page.epoch, 7);
}

/// A listener answering every request with `body` as JSON.
fn stub_listener(body: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for mut socket in listener.incoming().flatten() {
            let mut buf = [0u8; 1024];
            let _ = socket.read(&mut buf);
            let _ = write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    url
}

#[test]
fn the_probe_recognises_a_broker_by_its_decoded_status() {
    let (_broker, url) = broker_with_a_phased_agent();
    assert_eq!(probe_broker(&url), ProbeResult::LiveBroker);

    // The text `"git_paw":true` appears, but nested in an unrelated
    // document rather than as the status marker.
    let decoy = stub_listener(r#"{"service":"other","echo":{"git_paw":true}}"#);
    assert_eq!(probe_broker(&decoy), ProbeResult::ForeignServer);
}
