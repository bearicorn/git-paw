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
pub const CURRENT_CONFIG_VERSION: u32 = 2;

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

/// The production migration chain.
pub const STEPS: &[MigrationStep] = &[MigrationStep {
    from: 1,
    apply: migrate_v1_to_v2,
}];

/// A key or table location in a config document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyPath {
    /// The table the location lies in (empty for the top level).
    pub table: &'static [&'static str],
    /// The key in that table, or `None` when the location is the table itself.
    pub key: Option<&'static str>,
}

impl KeyPath {
    const fn key(table: &'static [&'static str], key: &'static str) -> Self {
        Self {
            table,
            key: Some(key),
        }
    }

    const fn table(table: &'static [&'static str]) -> Self {
        Self { table, key: None }
    }

    /// The dotted path, e.g. `supervisor.test_command`.
    #[must_use]
    pub fn dotted(&self) -> String {
        let mut parts: Vec<&str> = self.table.to_vec();
        parts.extend(self.key);
        parts.join(".")
    }

    fn get<'a>(&self, doc: &'a toml::Value) -> Option<&'a toml::Value> {
        let mut at = doc;
        for segment in self.table.iter().copied().chain(self.key) {
            at = at.as_table()?.get(segment)?;
        }
        Some(at)
    }

    fn take(&self, doc: &mut toml::Value) -> Option<toml::Value> {
        let mut at = doc;
        for segment in self.table {
            at = at.as_table_mut()?.get_mut(*segment)?;
        }
        match self.key {
            Some(key) => at.as_table_mut()?.remove(key),
            None => Some(std::mem::replace(
                at,
                toml::Value::Table(toml::Table::new()),
            )),
        }
    }

    fn put(&self, doc: &mut toml::Value, value: toml::Value) {
        let mut at = doc;
        for segment in self.table {
            let Some(table) = at.as_table_mut() else {
                return;
            };
            at = table
                .entry(*segment)
                .or_insert_with(|| toml::Value::Table(toml::Table::new()));
        }
        let Some(table) = at.as_table_mut() else {
            return;
        };
        match self.key {
            Some(key) => {
                table.insert(key.to_string(), value);
            }
            None => {
                if let toml::Value::Table(moved) = value {
                    table.extend(moved);
                }
            }
        }
    }
}

impl fmt::Display for KeyPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.table.is_empty(), self.key) {
            (true, Some(key)) => f.write_str(key),
            (_, Some(key)) => write!(f, "[{}] {key}", self.table.join(".")),
            (_, None) => write!(f, "[{}]", self.table.join(".")),
        }
    }
}

/// Where a version-1 location goes in version 2.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyTarget {
    /// Moved to this version-2 location.
    Moved(KeyPath),
    /// Dropped: deprecated in 0.17.0 with no effect, so version 2 has no
    /// spelling for it.
    Dropped,
}

/// One row of the version-1 → version-2 mapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyMove {
    /// The version-1 location.
    pub from: KeyPath,
    /// Where it goes.
    pub to: KeyTarget,
}

impl KeyMove {
    /// The warning family of a moved key: the version-2 table it lands in
    /// (`[orchestrator.gates]` apart from the rest of `[orchestrator]`), or
    /// `default_mode`. `None` for a dropped table, which belongs to no family.
    #[must_use]
    pub fn family(&self) -> Option<&'static str> {
        let KeyTarget::Moved(to) = self.to else {
            return None;
        };
        Some(match to.table {
            [] => "default_mode",
            ["orchestrator", "gates", ..] => "[orchestrator.gates]",
            ["orchestrator", ..] => "[orchestrator]",
            ["workers", ..] => "[workers]",
            _ => "[drive]",
        })
    }
}

const SUP: &[&str] = &["supervisor"];
const ORCH: &[&str] = &["orchestrator"];
const GATES: &[&str] = &["orchestrator", "gates"];
const WORKERS: &[&str] = &["workers"];
const DRIVE: &[&str] = &["drive"];
const DRIVE_LEARNINGS: &[&str] = &["drive", "learnings"];

const fn same_key(key: &'static str, to: &'static [&'static str]) -> KeyMove {
    KeyMove {
        from: KeyPath::key(SUP, key),
        to: KeyTarget::Moved(KeyPath::key(to, key)),
    }
}

const fn sub_table(from: &'static [&'static str], to: &'static [&'static str]) -> KeyMove {
    KeyMove {
        from: KeyPath::table(from),
        to: KeyTarget::Moved(KeyPath::table(to)),
    }
}

/// The version-1 `[supervisor]` location of the start-mode switch.
pub const SUPERVISOR_ENABLED: KeyPath = KeyPath::key(SUP, "enabled");

/// Every version-1 location and where version 2 puts it. The single source
/// of the migration step, the registry's configuration entries, `config
/// check`'s findings and the configuration reference's migration table.
pub const V1_TO_V2: &[KeyMove] = &[
    KeyMove {
        from: SUPERVISOR_ENABLED,
        to: KeyTarget::Moved(KeyPath::key(&[], "default_mode")),
    },
    same_key("cli", ORCH),
    same_key("approval", ORCH),
    same_key("verify_on_commit_nudge", ORCH),
    same_key("auto_revert", ORCH),
    sub_table(
        &["supervisor", "escalation"],
        &["orchestrator", "escalation"],
    ),
    same_key("test_command", GATES),
    same_key("lint_command", GATES),
    same_key("build_command", GATES),
    same_key("doc_build_command", GATES),
    same_key("doc_tool_command", GATES),
    same_key("spec_validate_command", GATES),
    same_key("fmt_check_command", GATES),
    same_key("security_audit_command", GATES),
    KeyMove {
        from: KeyPath::key(SUP, "agent_approval"),
        to: KeyTarget::Moved(KeyPath::key(WORKERS, "approval")),
    },
    same_key("strict_branch_guard", WORKERS),
    sub_table(&["supervisor", "tell"], &["workers", "tell"]),
    KeyMove {
        from: KeyPath::table(&["supervisor", "auto_approve"]),
        to: KeyTarget::Dropped,
    },
    KeyMove {
        from: KeyPath::table(&["supervisor", "common_dev_allowlist"]),
        to: KeyTarget::Dropped,
    },
    sub_table(&["supervisor", "correction"], &["drive", "correction"]),
    sub_table(&["supervisor", "conflict"], &["drive", "conflict"]),
    KeyMove {
        from: KeyPath::key(SUP, "learnings"),
        to: KeyTarget::Moved(KeyPath::key(DRIVE_LEARNINGS, "enabled")),
    },
    KeyMove {
        from: KeyPath::key(
            &["supervisor", "learnings_config"],
            "flush_interval_seconds",
        ),
        to: KeyTarget::Moved(KeyPath::key(DRIVE_LEARNINGS, "flush_interval_seconds")),
    },
    KeyMove {
        from: KeyPath::key(&["supervisor", "learnings_config"], "broker_publish"),
        to: KeyTarget::Moved(KeyPath::key(DRIVE_LEARNINGS, "broker_publish")),
    },
    same_key("manual_approvals_log", DRIVE),
    same_key("branch_refresh", DRIVE),
    same_key("no_progress_window_seconds", DRIVE),
    same_key("context_bloat_threshold_k", DRIVE),
    same_key("budget_max_tokens", DRIVE),
    same_key("budget_max_cost", DRIVE),
    same_key("budget_on_exhausted", DRIVE),
    KeyMove {
        from: KeyPath::key(SUP, "blocked_on_supervisor_window_seconds"),
        to: KeyTarget::Moved(KeyPath::key(
            DRIVE,
            "blocked_on_orchestrator_window_seconds",
        )),
    },
];

/// The mapping rows whose version-1 location the document sets.
#[must_use]
pub fn v1_paths_in(doc: &toml::Value) -> Vec<&'static KeyMove> {
    V1_TO_V2
        .iter()
        .filter(|m| m.from.get(doc).is_some())
        .collect()
}

/// The version-1 approval value that version 2 spells `"accept-edits"`.
const V1_AUTO: &str = "auto";
/// What a version-1 `"auto"` approval value (or `approval_args` key) means in
/// version 2.
pub const V1_AUTO_REPLACEMENT: &str = "accept-edits";

/// One version-1 approval location that writes the value `"auto"` or the
/// `approval_args` key `auto`.
#[derive(Debug, Clone, PartialEq, Eq)]
enum V1Auto {
    /// An approval value at this table path and key.
    Value(Vec<String>, &'static str),
    /// The `auto` key of `[clis.<name>].approval_args`.
    ArgsKey(String),
}

impl V1Auto {
    fn dotted(&self) -> String {
        match self {
            Self::Value(table, key) => format!("{}.{key}", table.join(".")),
            Self::ArgsKey(cli) => format!("clis.{cli}.approval_args.{V1_AUTO}"),
        }
    }
}

/// Every version-1 approval location in `doc` that writes `"auto"`, in
/// document order: `[supervisor] agent_approval`, `[supervisor] approval`,
/// each `[profiles.<name>] approval` and each `[clis.<name>].approval_args`
/// key `auto`, sorted by name within a table.
fn v1_auto_locations(doc: &toml::Value) -> Vec<V1Auto> {
    let is_auto = |v: Option<&toml::Value>| v.and_then(toml::Value::as_str) == Some(V1_AUTO);
    let mut out = Vec::new();
    let supervisor = doc.get("supervisor");
    for key in ["agent_approval", "approval"] {
        if is_auto(supervisor.and_then(|s| s.get(key))) {
            out.push(V1Auto::Value(vec!["supervisor".into()], key));
        }
    }
    let sorted_names = |table: Option<&toml::Value>| -> Vec<String> {
        let mut names: Vec<String> = table
            .and_then(toml::Value::as_table)
            .map(|t| t.keys().cloned().collect())
            .unwrap_or_default();
        names.sort();
        names
    };
    let profiles = doc.get("profiles");
    for name in sorted_names(profiles) {
        if is_auto(
            profiles
                .and_then(|p| p.get(&name))
                .and_then(|p| p.get("approval")),
        ) {
            out.push(V1Auto::Value(vec!["profiles".into(), name], "approval"));
        }
    }
    let clis = doc.get("clis");
    for name in sorted_names(clis) {
        let has_key = clis
            .and_then(|c| c.get(&name))
            .and_then(|c| c.get("approval_args"))
            .and_then(toml::Value::as_table)
            .is_some_and(|args| args.contains_key(V1_AUTO));
        if has_key {
            out.push(V1Auto::ArgsKey(name));
        }
    }
    out
}

/// The dotted paths of every version-1 approval location in `doc` that
/// writes `"auto"` (see [`rewrite_v1_auto`]), e.g.
/// `supervisor.agent_approval` or `clis.claude.approval_args.auto`. The
/// caller decides whether `doc` is a version-1 document.
#[must_use]
pub fn v1_auto_paths(doc: &toml::Value) -> Vec<String> {
    v1_auto_locations(doc).iter().map(V1Auto::dotted).collect()
}

/// The detail a version-1 `auto` warning or finding about `paths` appends:
/// what `"auto"` means in version 2 and, when an `approval_args` key `auto`
/// is among them, that the key's override now applies at both levels.
#[must_use]
pub fn v1_auto_detail(paths: &[String]) -> String {
    let mut detail = crate::deprecation::V1_AUTO_APPROVAL_DETAIL.to_string();
    if paths.iter().any(|p| p.ends_with(".approval_args.auto")) {
        detail.push_str(
            "; an approval_args key auto is copied to accept-edits, so its override \
             applies at both accept-edits and auto",
        );
    }
    detail
}

/// Rewrites every version-1 `"auto"` approval value to `"accept-edits"` and
/// copies every `approval_args` key `auto` to `accept-edits`, keeping the
/// `auto` key too: in version 1 the override applied both to workers that
/// wrote `"auto"` (now `accept-edits`) and to workers left at the default
/// (now `auto`), so both keep launching exactly what they launched before.
/// An `accept-edits` key the document already has is left alone. Every other
/// value and key is left as written, and an absent approval stays absent.
/// Pure.
fn rewrite_v1_auto(doc: &mut toml::Value) {
    for location in v1_auto_locations(doc) {
        match location {
            V1Auto::Value(table, key) => {
                let target = table
                    .iter()
                    .try_fold(&mut *doc, |at, segment| at.get_mut(segment.as_str()))
                    .and_then(toml::Value::as_table_mut);
                if let Some(t) = target {
                    t.insert(key.into(), toml::Value::String(V1_AUTO_REPLACEMENT.into()));
                }
            }
            V1Auto::ArgsKey(cli) => {
                let args = doc
                    .get_mut("clis")
                    .and_then(|c| c.get_mut(&cli))
                    .and_then(|c| c.get_mut("approval_args"))
                    .and_then(toml::Value::as_table_mut);
                if let Some(args) = args
                    && let Some(value) = args.get(V1_AUTO).cloned()
                {
                    args.entry(V1_AUTO_REPLACEMENT).or_insert(value);
                }
            }
        }
    }
}

/// Why a document cannot be read as version 1 or version 2.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LayoutError {
    /// A version-1 location and the version-2 location it moves to are both
    /// set.
    Conflict {
        /// The version-1 location.
        old: KeyPath,
        /// Its version-2 location.
        new: KeyPath,
    },
    /// A document declaring version 2 carries a `[supervisor]` table.
    SupervisorInVersion2,
}

impl fmt::Display for LayoutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Conflict { old, new } => write!(
                f,
                "{old} and {new} are both set; {old} is the version-1 spelling of {new} — \
                 keep only {new}"
            ),
            Self::SupervisorInVersion2 => f.write_str(
                "[supervisor] is not part of config version 2; move its keys to their \
                 version-2 tables (see \"Migrating from [supervisor]\" in the configuration \
                 reference, or run `git paw config check`)",
            ),
        }
    }
}

/// Every layout problem in a document of declared version `version`.
#[must_use]
pub fn layout_errors(doc: &toml::Value, version: u32) -> Vec<LayoutError> {
    if version >= 2 {
        return if doc.get("supervisor").is_some() {
            vec![LayoutError::SupervisorInVersion2]
        } else {
            Vec::new()
        };
    }
    v1_paths_in(doc)
        .into_iter()
        .filter_map(|m| match m.to {
            KeyTarget::Moved(new) if new.get(doc).is_some() => {
                Some(LayoutError::Conflict { old: m.from, new })
            }
            _ => None,
        })
        .collect()
}

/// The version-1 → version-2 step: rewrites every version-1 `"auto"`
/// approval value to `accept-edits` and copies every `approval_args` key
/// `auto` to `accept-edits` (in version 1, `"auto"` meant what version 2
/// calls `accept-edits`), moves every mapped
/// `[supervisor]` location to its version-2 location, drops the deprecated
/// auto-approval tables, and removes `[supervisor]`. It also sets
/// `[dashboard] enabled = true` where [`v1_implies_dashboard`] holds. Pure.
///
/// `enabled = true` / `false` becomes `default_mode = "coordinated"` /
/// `"bare"`; a `[supervisor]` table without `enabled` becomes
/// `default_mode = "bare"` (a present section meant "do not prompt"). A
/// `[supervisor]` table always yields an `[orchestrator]` table, so the
/// coordination tables keep `[supervisor]`'s merge precedence.
///
/// Returns no notes: version-1 keys warn per family through
/// [`crate::deprecation`], at load time.
pub fn migrate_v1_to_v2(doc: &mut toml::Value) -> Vec<MigrationNote> {
    rewrite_v1_auto(doc);
    imply_dashboard(doc);
    if doc.get("supervisor").is_none() {
        return Vec::new();
    }
    let had_default_mode = doc.get("default_mode").is_some();
    for m in V1_TO_V2 {
        let Some(value) = m.from.take(doc) else {
            continue;
        };
        let KeyTarget::Moved(to) = m.to else {
            continue;
        };
        let value = if m.from == SUPERVISOR_ENABLED {
            let coordinated = value.as_bool().unwrap_or(false);
            toml::Value::String(if coordinated { "coordinated" } else { "bare" }.into())
        } else {
            value
        };
        to.put(doc, value);
    }
    if let Some(table) = doc.as_table_mut() {
        table.remove("supervisor");
        if !had_default_mode && !table.contains_key("default_mode") {
            table.insert("default_mode".into(), toml::Value::String("bare".into()));
        }
        table
            .entry("orchestrator")
            .or_insert_with(|| toml::Value::Table(toml::Table::new()));
    }
    Vec::new()
}

/// Whether a version-1 document implies `[dashboard] enabled = true`: it
/// sets `[broker] enabled = true` or has a `[dashboard]` table, and does not
/// set `[dashboard] enabled` itself. Version 1 gave every broker session a
/// dashboard, so the rule keeps that meaning.
#[must_use]
pub fn v1_implies_dashboard(doc: &toml::Value) -> bool {
    let dashboard = doc.get("dashboard");
    if dashboard.and_then(|d| d.get("enabled")).is_some() {
        return false;
    }
    let broker_on = doc
        .get("broker")
        .and_then(|b| b.get("enabled"))
        .and_then(toml::Value::as_bool)
        == Some(true);
    broker_on || dashboard.is_some_and(toml::Value::is_table)
}

fn imply_dashboard(doc: &mut toml::Value) {
    if !v1_implies_dashboard(doc) {
        return;
    }
    let Some(table) = doc.as_table_mut() else {
        return;
    };
    if let toml::Value::Table(dashboard) = table
        .entry("dashboard")
        .or_insert_with(|| toml::Value::Table(toml::Table::new()))
    {
        dashboard.insert("enabled".into(), toml::Value::Boolean(true));
    }
}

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
            // Production chain at the current version: nothing to run.
            ("version = 2\n[broker]\nport = 9200\n", 2, STEPS),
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
            ("version = 2", Ok(2)),
            ("version = 3", Err(VersionError::Unsupported(3))),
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
