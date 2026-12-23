//! Where a command's output goes: text on stdout, or with `--json` one
//! versioned document on stdout and everything else on stderr.

use serde::Serialize;

use crate::error::PawError;
use crate::util::strip_controls;

/// The `schema_version` every JSON document carries; bumped only for an
/// incompatible change, never for an added key.
pub const SCHEMA_VERSION: u32 = 1;

/// A command's output.
pub struct Output {
    json: bool,
    printed_doc: bool,
}

impl Output {
    /// Text output, or JSON when `json` is set.
    pub fn new(json: bool) -> Self {
        Output {
            json,
            printed_doc: false,
        }
    }

    /// Whether the command prints JSON.
    pub fn json(&self) -> bool {
        self.json
    }

    /// A line of the command's text output (stderr in JSON mode).
    pub fn line(&mut self, text: &str) {
        if self.json {
            eprintln!("{text}");
        } else {
            println!("{text}");
        }
    }

    /// A line of text another program wrote, with escapes and control
    /// characters removed.
    pub fn foreign(&mut self, text: &str) {
        let clean = strip_controls(text);
        self.line(clean.trim_end_matches('\n'));
    }

    /// A warning or progress line, always on stderr.
    pub fn note(&mut self, text: &str) {
        eprintln!("{text}");
    }

    /// The command's JSON document, in JSON mode only.
    pub fn doc<T: Serialize>(&mut self, doc: &T) {
        if !self.json {
            return;
        }
        let mut value = serde_json::to_value(doc).unwrap_or(serde_json::Value::Null);
        if let serde_json::Value::Object(map) = &mut value {
            let mut with_version = serde_json::Map::new();
            with_version.insert("schema_version".into(), SCHEMA_VERSION.into());
            with_version.extend(std::mem::take(map));
            value = serde_json::Value::Object(with_version);
        }
        println!(
            "{}",
            serde_json::to_string_pretty(&value).unwrap_or_default()
        );
        self.printed_doc = true;
    }

    /// Reports an error: on stderr, and in JSON mode also as the document when
    /// none was printed.
    pub fn error(&mut self, err: &PawError) {
        eprintln!("git-paw: {err}");
        if self.json && !self.printed_doc {
            self.doc(&serde_json::json!({ "error": err.to_string(), "exit_code": err.code() }));
        }
    }
}
