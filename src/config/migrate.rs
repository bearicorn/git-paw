//! Config schema versions and the in-memory migration chain.
//!
//! A `config.toml` may declare a top-level integer `version`; a file without
//! one is version 1, the layout git-paw accepted before the key existed.
//! Loading parses the file into a generic [`toml::Value`], reads that version,
//! and runs each registered step from it up to [`CURRENT_CONFIG_VERSION`]
//! before the typed deserialize. Steps are pure document-to-document
//! functions: migration never touches the file on disk.

use std::fmt;

/// The schema version this binary reads and writes.
///
/// Bumped only for an incompatible layout change (a renamed, moved, or
/// re-interpreted key). Adding an optional key with a default keeps it.
pub const CURRENT_CONFIG_VERSION: u32 = 1;

/// A human-readable note a migration step reports, printed to stderr on load.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationNote(pub String);

impl fmt::Display for MigrationNote {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// One migration step: rewrites a document of version `from` into the layout
/// of version `from + 1` and returns notes for the user.
#[derive(Clone, Copy)]
pub struct MigrationStep {
    /// The version this step reads.
    pub from: u32,
    /// The rewrite. Pure: no I/O.
    pub apply: fn(&mut toml::Value) -> Vec<MigrationNote>,
}

/// The production migration chain. Empty at version 1.
pub const STEPS: &[MigrationStep] = &[];

/// Why a document's declared `version` cannot be loaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VersionError {
    /// The version is newer than [`CURRENT_CONFIG_VERSION`].
    Unsupported(u32),
    /// The value is zero, negative, or not an integer. Carries the value as
    /// written in TOML.
    Invalid(String),
}

impl fmt::Display for VersionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported(v) => write!(
                f,
                "config version {v} is newer than this git-paw supports \
                 ({CURRENT_CONFIG_VERSION}) — upgrade git-paw"
            ),
            Self::Invalid(raw) => write!(
                f,
                "config version {raw} is invalid; expected a positive integer \
                 (this git-paw supports version {CURRENT_CONFIG_VERSION})"
            ),
        }
    }
}

/// Reads the document's declared schema version: `1` when `version` is
/// absent, the value when it is a supported positive integer.
///
/// # Errors
///
/// [`VersionError::Invalid`] for zero, a negative number, or a non-integer;
/// [`VersionError::Unsupported`] for a version above
/// [`CURRENT_CONFIG_VERSION`].
pub fn declared_version(doc: &toml::Value) -> Result<u32, VersionError> {
    let Some(raw) = doc.get("version") else {
        return Ok(1);
    };
    let version = raw
        .as_integer()
        .and_then(|v| u32::try_from(v).ok())
        .filter(|v| *v > 0)
        .ok_or_else(|| VersionError::Invalid(raw.to_string()))?;
    if version > CURRENT_CONFIG_VERSION {
        return Err(VersionError::Unsupported(version));
    }
    Ok(version)
}

/// Runs every step in `steps` whose `from` lies in `[from, target)`, in
/// version order, where `target` is one past the last step that applies. Each
/// step that runs sets the document's `version` to the version it produces.
///
/// A document already at the newest version any step reaches passes through
/// unchanged with no notes.
#[must_use]
pub fn to_current(
    mut doc: toml::Value,
    from: u32,
    steps: &[MigrationStep],
) -> (toml::Value, Vec<MigrationNote>) {
    let mut ordered: Vec<&MigrationStep> = steps.iter().filter(|s| s.from >= from).collect();
    ordered.sort_by_key(|s| s.from);
    let mut notes = Vec::new();
    let mut at = from;
    for step in ordered {
        if step.from != at {
            break;
        }
        notes.extend((step.apply)(&mut doc));
        at += 1;
        if let Some(table) = doc.as_table_mut() {
            table.insert("version".into(), toml::Value::Integer(i64::from(at)));
        }
    }
    (doc, notes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(src: &str) -> toml::Value {
        toml::from_str(src).expect("test document parses")
    }

    /// Test-only v1 → v2 step: renames `[broker] port` to `[broker] listen_port`.
    fn rename_port(doc: &mut toml::Value) -> Vec<MigrationNote> {
        let broker = doc.get_mut("broker").and_then(toml::Value::as_table_mut);
        let Some(port) = broker.as_ref().and_then(|b| b.get("port")).cloned() else {
            return Vec::new();
        };
        let broker = broker.expect("checked above");
        broker.remove("port");
        broker.insert("listen_port".into(), port);
        vec![MigrationNote(
            "[broker] port is now [broker] listen_port".into(),
        )]
    }

    static RUNS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    fn counting_rename_port(doc: &mut toml::Value) -> Vec<MigrationNote> {
        RUNS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        rename_port(doc)
    }

    #[test]
    fn a_registered_step_runs_once_and_declares_the_new_version() {
        let steps = [MigrationStep {
            from: 1,
            apply: counting_rename_port,
        }];
        let (out, notes) = to_current(doc("[broker]\nport = 9200\n"), 1, &steps);

        assert_eq!(RUNS.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(out, doc("version = 2\n[broker]\nlisten_port = 9200\n"));
        assert_eq!(
            notes,
            vec![MigrationNote(
                "[broker] port is now [broker] listen_port".into()
            )]
        );
    }

    #[test]
    fn a_current_document_passes_through_unchanged() {
        let steps = [MigrationStep {
            from: 1,
            apply: rename_port,
        }];
        for (input, from, step_list) in [
            // Production chain at version 1: nothing to run.
            ("[broker]\nport = 9200\n", 1, STEPS),
            // A document already at the version the test chain produces.
            ("version = 2\n[broker]\nport = 9200\n", 2, &steps[..]),
        ] {
            let (out, notes) = to_current(doc(input), from, step_list);
            assert_eq!(out, doc(input), "input: {input}");
            assert!(notes.is_empty(), "input: {input}");
        }
    }

    #[test]
    fn declared_version_classifies_each_value() {
        for (src, expected) in [
            ("", Ok(1)),
            ("version = 1", Ok(1)),
            ("version = 2", Err(VersionError::Unsupported(2))),
            ("version = 0", Err(VersionError::Invalid("0".into()))),
            ("version = -3", Err(VersionError::Invalid("-3".into()))),
            (
                "version = \"one\"",
                Err(VersionError::Invalid("\"one\"".into())),
            ),
            ("version = 1.0", Err(VersionError::Invalid("1.0".into()))),
        ] {
            assert_eq!(declared_version(&doc(src)), expected, "src: {src}");
        }
    }

    /// Appends `"<version>"` to the document's `trail` array, so a test sees
    /// which steps ran, in what order, and what `version` each one saw.
    fn record_version(doc: &mut toml::Value) -> Vec<MigrationNote> {
        let table = doc.as_table_mut().expect("document is a table");
        let seen = table
            .get("version")
            .map_or_else(|| "none".to_string(), ToString::to_string);
        let trail = table
            .entry("trail")
            .or_insert_with(|| toml::Value::Array(Vec::new()));
        trail
            .as_array_mut()
            .expect("trail is an array")
            .push(toml::Value::String(seen.clone()));
        vec![MigrationNote(seen)]
    }

    fn step(from: u32) -> MigrationStep {
        MigrationStep {
            from,
            apply: record_version,
        }
    }

    #[test]
    fn steps_run_in_version_order_and_stop_at_a_gap() {
        for (case, steps, expected_trail, expected_version) in [
            (
                "registered out of order",
                vec![step(3), step(1), step(2)],
                vec!["none", "2", "3"],
                Some(4),
            ),
            (
                "gap after the first step",
                vec![step(1), step(3)],
                vec!["none"],
                Some(2),
            ),
            ("gap before any step", vec![step(2)], vec![], None),
        ] {
            let (out, notes) = to_current(doc(""), 1, &steps);
            let trail: Vec<&str> = out
                .get("trail")
                .and_then(toml::Value::as_array)
                .map(|a| a.iter().filter_map(toml::Value::as_str).collect())
                .unwrap_or_default();
            assert_eq!(trail, expected_trail, "{case}");
            assert_eq!(notes.len(), expected_trail.len(), "{case}");
            assert_eq!(
                out.get("version").and_then(toml::Value::as_integer),
                expected_version,
                "{case}"
            );
        }
    }

    #[test]
    fn version_errors_name_the_value_and_the_supported_version() {
        let current = CURRENT_CONFIG_VERSION.to_string();
        for (error, value) in [
            (VersionError::Unsupported(7), "7"),
            (VersionError::Invalid("\"seven\"".into()), "\"seven\""),
        ] {
            let message = error.to_string();
            assert!(message.contains(value), "{message}");
            assert!(message.contains(&current), "{message}");
        }
    }
}
