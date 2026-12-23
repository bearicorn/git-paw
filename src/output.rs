//! Where a command's output goes: text on stdout, or with `--json` one
//! versioned document on stdout and everything else on stderr.

use std::cell::RefCell;
use std::io::Write;
use std::rc::Rc;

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
    stdout: Box<dyn Write>,
    stderr: Box<dyn Write>,
}

/// What a captured [`Output`] wrote, for tests.
#[derive(Clone, Default)]
pub struct Captured {
    stdout: Rc<RefCell<Vec<u8>>>,
    stderr: Rc<RefCell<Vec<u8>>>,
}

impl Captured {
    /// Everything written to stdout so far.
    pub fn stdout(&self) -> String {
        String::from_utf8_lossy(&self.stdout.borrow()).into_owned()
    }

    /// Everything written to stderr so far.
    pub fn stderr(&self) -> String {
        String::from_utf8_lossy(&self.stderr.borrow()).into_owned()
    }

    /// Stdout as the command's JSON document, or `Null` when it isn't JSON.
    pub fn json(&self) -> serde_json::Value {
        serde_json::from_str(&self.stdout()).unwrap_or(serde_json::Value::Null)
    }
}

struct Shared(Rc<RefCell<Vec<u8>>>);

impl Write for Shared {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.borrow_mut().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Output {
    /// Text output on this process's stdout and stderr, or JSON when `json`
    /// is set.
    pub fn new(json: bool) -> Self {
        Output {
            json,
            printed_doc: false,
            stdout: Box::new(std::io::stdout()),
            stderr: Box::new(std::io::stderr()),
        }
    }

    /// Output kept in memory, for tests to read back.
    pub fn capture(json: bool) -> (Self, Captured) {
        let c = Captured::default();
        let out = Output {
            json,
            printed_doc: false,
            stdout: Box::new(Shared(Rc::clone(&c.stdout))),
            stderr: Box::new(Shared(Rc::clone(&c.stderr))),
        };
        (out, c)
    }

    fn put(&mut self, to_stdout: bool, text: &str) {
        let w = if to_stdout {
            &mut self.stdout
        } else {
            &mut self.stderr
        };
        // A closed pipe (`git paw status | head`) is not worth an error.
        let _ = writeln!(w, "{text}");
    }

    /// Whether the command prints JSON.
    pub fn json(&self) -> bool {
        self.json
    }

    /// A line of the command's text output (stderr in JSON mode). Text from
    /// git, checks and hosts goes through here too, so escape sequences and
    /// control characters are removed from every line.
    pub fn line(&mut self, text: &str) {
        let clean = strip_controls(text);
        self.put(!self.json, &clean);
    }

    /// A warning or progress line, always on stderr.
    pub fn note(&mut self, text: &str) {
        let clean = strip_controls(text);
        self.put(false, &clean);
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
        let text = serde_json::to_string_pretty(&value).unwrap_or_default();
        self.put(true, &text);
        self.printed_doc = true;
    }

    /// Reports an error: on stderr, and in JSON mode also as the document when
    /// none was printed.
    pub fn error(&mut self, err: &PawError) {
        let text = format!("git-paw: {}", strip_controls(&err.to_string()));
        self.put(false, &text);
        if self.json && !self.printed_doc {
            self.doc(&serde_json::json!({ "error": err.to_string(), "exit_code": err.code() }));
        }
    }
}
