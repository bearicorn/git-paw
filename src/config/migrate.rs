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

// ---------------------------------------------------------------------------
// Rewriting a version-1 file on disk (`git paw config migrate`)
// ---------------------------------------------------------------------------

/// What [`rewrite_to_current`] changed in a version-1 file, for the
/// command's summary line.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RewriteReport {
    /// Each moved location as (version-1 dotted path, version-2 dotted path),
    /// in mapping order.
    pub moved: Vec<(String, String)>,
    /// The dotted paths of the dropped deprecated tables.
    pub dropped: Vec<String>,
    /// The dotted version-1 approval locations whose `"auto"` was rewritten
    /// to `"accept-edits"` (or, for an `approval_args` key, copied).
    pub rewritten: Vec<String>,
    /// Whether `[dashboard] enabled = true` was written because version 1
    /// implied it.
    pub dashboard: bool,
}

/// The outcome of [`rewrite_to_current`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rewrite {
    /// The file already declares [`CURRENT_CONFIG_VERSION`]; nothing to do.
    AlreadyCurrent,
    /// The text of the file in the version-2 layout, and what changed.
    Migrated {
        /// The rewritten file.
        text: String,
        /// What moved, was dropped or was rewritten.
        report: RewriteReport,
    },
}

/// Why [`rewrite_to_current`] refused a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RewriteError {
    /// The text is not valid TOML.
    Parse(String),
    /// The declared `version` cannot be read.
    Version(VersionError),
    /// The layout is contradictory: each problem found.
    Layout(Vec<LayoutError>),
}

impl fmt::Display for RewriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(e) => f.write_str(e.trim_end()),
            Self::Version(e) => e.fmt(f),
            Self::Layout(errors) => {
                let lines: Vec<String> = errors
                    .iter()
                    .map(|e| match e {
                        LayoutError::Conflict { old, new } => format!(
                            "{} and {} are both set; {} is the version-1 spelling of {} — \
                             keep only {}, then run `git paw config migrate` again",
                            old.dotted(),
                            new.dotted(),
                            old.dotted(),
                            new.dotted(),
                            new.dotted()
                        ),
                        LayoutError::SupervisorInVersion2 => e.to_string(),
                    })
                    .collect();
                f.write_str(&lines.join("\n"))
            }
        }
    }
}

/// Rewrites the text of a version-1 config file in the version-2 layout,
/// keeping its comments, blank lines and the order of every key it does not
/// move. Driven by [`V1_TO_V2`] and the same `"auto"` and dashboard rules as
/// [`migrate_v1_to_v2`], so loading the result gives the configuration the
/// original loads to. Pure: the caller writes the file.
///
/// # Errors
///
/// [`RewriteError`] when the text does not parse, declares a version this
/// git-paw cannot read, sets a version-1 location together with its
/// version-2 location, or declares version 2 with a `[supervisor]` table.
pub fn rewrite_to_current(text: &str) -> Result<Rewrite, RewriteError> {
    let doc = toml::from_str::<toml::Table>(text)
        .map(toml::Value::Table)
        .map_err(|e| RewriteError::Parse(e.to_string()))?;
    let mut edit = text
        .parse::<toml_edit::DocumentMut>()
        .map_err(|e| RewriteError::Parse(e.to_string()))?;
    let version = declared_version(&doc).map_err(RewriteError::Version)?;
    let errors = layout_errors(&doc, version);
    if !errors.is_empty() {
        return Err(RewriteError::Layout(errors));
    }
    if version >= CURRENT_CONFIG_VERSION {
        return Ok(Rewrite::AlreadyCurrent);
    }
    let report = rewrite_v1_to_v2(&mut edit, &doc);
    Ok(Rewrite::Migrated {
        text: edit.to_string(),
        report,
    })
}

/// Table positions are scaled by this before the rewrite, so a table created
/// where `[supervisor]` stood can sit between its neighbours.
const POSITION_GAP: isize = 1000;

/// The rewrite behind [`rewrite_to_current`] on a parsed version-1 file;
/// `doc` is the same file read as a [`toml::Value`].
fn rewrite_v1_to_v2(edit: &mut toml_edit::DocumentMut, doc: &toml::Value) -> RewriteReport {
    use toml_edit::{Item, Table};

    let mut report = RewriteReport::default();
    let root = edit.as_table_mut();
    scale_positions(root);
    let supervisor_position = root
        .get("supervisor")
        .and_then(Item::as_table)
        .and_then(Table::position)
        .unwrap_or(0);
    let mut slot = Slot {
        next: supervisor_position + 1,
    };
    stamp_version(root);

    for location in v1_auto_locations(doc) {
        report.rewritten.push(location.dotted());
        match &location {
            V1Auto::Value(table, key) => {
                let path: Vec<&str> = table.iter().map(String::as_str).collect();
                if let Some(value) = item_at(root, &path)
                    .and_then(Item::as_table_like_mut)
                    .and_then(|t| t.get_mut(key))
                    .and_then(Item::as_value_mut)
                {
                    replace_value(value, toml_edit::Value::from(V1_AUTO_REPLACEMENT));
                }
            }
            V1Auto::ArgsKey(cli) => {
                let Some(item) = item_at(root, &["clis", cli, "approval_args"]) else {
                    continue;
                };
                let inline = item.is_inline_table();
                if let Some(args) = item.as_table_like_mut()
                    && !args.contains_key(V1_AUTO_REPLACEMENT)
                    && let Some(mut auto) = args.get(V1_AUTO).cloned()
                {
                    if let Some(value) = auto.as_value_mut() {
                        value.decor_mut().clear();
                    }
                    args.insert(V1_AUTO_REPLACEMENT, auto);
                    if inline {
                        // Re-space the inline table: the old last entry's
                        // trailing space would otherwise sit before the comma.
                        args.fmt();
                    }
                }
            }
        }
    }

    if let Some((_, supervisor)) = root.remove_entry("supervisor") {
        let mut supervisor = supervisor.into_table().unwrap_or_default();
        let header = supervisor.decor().prefix().cloned();
        let mut created = Vec::new();
        for table in key_destinations(doc) {
            table_at(root, table, &mut slot, &mut created);
        }
        for m in V1_TO_V2 {
            move_entry(
                root,
                &mut supervisor,
                m,
                &mut slot,
                &mut created,
                &mut report,
            );
        }
        if doc.get("default_mode").is_none() && !root.contains_key("default_mode") {
            root.insert("default_mode", toml_edit::value("bare"));
        }
        if let (Some(header), Some(first)) = (header, created.first())
            && let Some(table) = item_at(root, first).and_then(Item::as_table_mut)
        {
            table.decor_mut().set_prefix(header);
        }
    }

    if v1_implies_dashboard(doc) {
        report.dashboard = true;
        let last = max_position(root);
        let dashboard = root.entry("dashboard").or_insert_with(|| {
            let mut table = Table::new();
            table.set_position(Some(last + 1));
            Item::Table(table)
        });
        if let Some(dashboard) = dashboard.as_table_like_mut() {
            dashboard.insert("enabled", toml_edit::value(true));
        }
    }

    root.sort_values_by(|a, _, b, _| (a.get() != "version").cmp(&(b.get() != "version")));
    report
}

/// The tables the version-1 keys in `doc` move into, `[orchestrator]`
/// always first (a `[supervisor]` table always yields one), then in the
/// order `[orchestrator]`, `[workers]`, `[drive]`, each parent before its
/// children.
fn key_destinations(doc: &toml::Value) -> Vec<&'static [&'static str]> {
    let mut tables: Vec<&'static [&'static str]> = vec![ORCH];
    for m in V1_TO_V2 {
        if let (Some(_), KeyTarget::Moved(to)) = (m.from.key, m.to)
            && !to.table.is_empty()
            && m.from.get(doc).is_some()
            && !tables.contains(&to.table)
        {
            tables.push(to.table);
        }
    }
    let family = |t: &[&str]| {
        ["orchestrator", "workers", "drive"]
            .iter()
            .position(|f| t.first() == Some(f))
            .unwrap_or(usize::MAX)
    };
    tables.sort_by_key(|t| (family(t), t.len()));
    tables
}

/// The next position for a table created where `[supervisor]` stood.
struct Slot {
    next: isize,
}

impl Slot {
    fn take(&mut self) -> isize {
        let at = self.next;
        self.next += 1;
        at
    }
}

/// Moves one mapping row's location out of `supervisor` into `root`, keeping
/// its comments, or drops it; records what it did in `report`.
fn move_entry(
    root: &mut toml_edit::Table,
    supervisor: &mut toml_edit::Table,
    m: &KeyMove,
    slot: &mut Slot,
    created: &mut Vec<Vec<&'static str>>,
    report: &mut RewriteReport,
) {
    use toml_edit::{Item, Key};

    let (from_parent, from_name) = split(m.from);
    let source = match from_parent {
        [_] => Some(supervisor),
        [_, rest @ ..] => item_at(supervisor, rest).and_then(standard_table),
        [] => None,
    };
    let Some((key, mut item)) = source.and_then(|t| t.remove_entry(from_name)) else {
        return;
    };
    let KeyTarget::Moved(to) = m.to else {
        report.dropped.push(m.from.dotted());
        return;
    };
    report.moved.push((m.from.dotted(), to.dotted()));
    if m.from == SUPERVISOR_ENABLED
        && let Some(value) = item.as_value_mut()
    {
        let coordinated = value.as_bool().unwrap_or(false);
        replace_value(
            value,
            toml_edit::Value::from(if coordinated { "coordinated" } else { "bare" }),
        );
    }
    if let Item::Table(table) = &mut item
        && table.is_dotted()
    {
        table.set_dotted(false);
        table.set_position(Some(slot.take()));
    }
    let (to_parent, to_name) = split(to);
    let key = if key.get() == to_name {
        key
    } else {
        let mut renamed = Key::new(to_name);
        *renamed.leaf_decor_mut() = key.leaf_decor().clone();
        renamed
    };
    let dest = table_at(root, to_parent, slot, created);
    dest.insert_formatted(&key, item);
}

/// A location's parent table and its last name: the key for a key location,
/// the table's own name for a table location.
fn split(path: KeyPath) -> (&'static [&'static str], &'static str) {
    if let Some(key) = path.key {
        (path.table, key)
    } else {
        let (name, parent) = path.table.split_last().unwrap_or((&"", &[]));
        (parent, name)
    }
}

/// The table at `path` below `root`, if every segment is a table or an
/// inline table.
fn item_at<'a>(root: &'a mut toml_edit::Table, path: &[&str]) -> Option<&'a mut toml_edit::Item> {
    let (last, parents) = path.split_last()?;
    let mut at: &mut dyn toml_edit::TableLike = root;
    for segment in parents {
        at = at.get_mut(segment)?.as_table_like_mut()?;
    }
    at.get_mut(last)
}

/// `item` as a standard table, converting an inline table in place.
fn standard_table(item: &mut toml_edit::Item) -> Option<&mut toml_edit::Table> {
    if item.is_inline_table() {
        let inline = std::mem::take(item);
        *item = toml_edit::Item::Table(inline.into_table().ok()?);
    }
    item.as_table_mut()
}

/// The standard table at `path` below `root`, creating each missing table
/// (implicit for a parent, with a header at the next [`Slot`] for the last)
/// and converting an inline table it passes through. Each table it gives a
/// header to is pushed onto `created`.
fn table_at<'a>(
    root: &'a mut toml_edit::Table,
    path: &'static [&'static str],
    slot: &mut Slot,
    created: &mut Vec<Vec<&'static str>>,
) -> &'a mut toml_edit::Table {
    let mut at = root;
    for (i, segment) in path.iter().enumerate() {
        let item = at.entry(segment).or_insert_with(|| {
            let mut table = toml_edit::Table::new();
            table.set_implicit(true);
            toml_edit::Item::Table(table)
        });
        if item.is_inline_table() {
            let inline = std::mem::take(item);
            let mut table = inline.into_table().unwrap_or_default();
            table.set_position(Some(slot.take()));
            *item = toml_edit::Item::Table(table);
        } else if !item.is_table() {
            // A scalar where a table belongs cannot load either way; replace it.
            *item = toml_edit::Item::Table(toml_edit::Table::new());
        }
        let Some(table) = item.as_table_mut() else {
            unreachable!("made a table above");
        };
        if i + 1 == path.len() && table.is_implicit() {
            table.set_implicit(false);
            table.set_position(Some(slot.take()));
            table.decor_mut().set_prefix("\n");
            created.push(path.to_vec());
        }
        at = table;
    }
    at
}

/// Multiplies every table position by [`POSITION_GAP`].
fn scale_positions(table: &mut toml_edit::Table) {
    if let Some(at) = table.position() {
        table.set_position(Some(at * POSITION_GAP));
    }
    for (_, item) in table.iter_mut() {
        match item {
            toml_edit::Item::Table(t) => scale_positions(t),
            toml_edit::Item::ArrayOfTables(a) => a.iter_mut().for_each(scale_positions),
            _ => {}
        }
    }
}

/// The largest table position in the document.
fn max_position(table: &toml_edit::Table) -> isize {
    table
        .iter()
        .map(|(_, item)| match item {
            toml_edit::Item::Table(t) => max_position(t),
            toml_edit::Item::ArrayOfTables(a) => a.iter().map(max_position).max().unwrap_or(0),
            _ => 0,
        })
        .chain(table.position())
        .max()
        .unwrap_or(0)
}

/// Replaces `value`, keeping the whitespace and comments around it.
fn replace_value(value: &mut toml_edit::Value, mut new: toml_edit::Value) {
    *new.decor_mut() = value.decor().clone();
    *value = new;
}

/// Writes `version = 2`. A file without `version` gets it as its first line,
/// below a header comment that a blank line separates from the rest.
fn stamp_version(root: &mut toml_edit::Table) {
    let version = toml_edit::Value::from(i64::from(CURRENT_CONFIG_VERSION));
    if let Some(existing) = root
        .get_mut("version")
        .and_then(toml_edit::Item::as_value_mut)
    {
        replace_value(existing, version);
        return;
    }
    let mut key = toml_edit::Key::new("version");
    let split_header = |text: &str| -> (String, String) {
        match text.rfind("\n\n") {
            Some(at) => (text[..at + 2].to_string(), text[at + 2..].to_string()),
            None => (String::new(), text.to_string()),
        }
    };
    let first_key = root
        .iter()
        .find(|(_, item)| item.is_value())
        .map(|(k, _)| k.to_string());
    if let Some(name) = first_key {
        if let Some(mut first) = root.key_mut(&name) {
            let text = prefix_text(first.leaf_decor());
            let (header, rest) = split_header(&text);
            key.leaf_decor_mut().set_prefix(header);
            first.leaf_decor_mut().set_prefix(rest);
        }
    } else if let Some(path) = first_table_path(root) {
        let path: Vec<&str> = path.iter().map(String::as_str).collect();
        if let Some(first) = item_at(root, &path).and_then(toml_edit::Item::as_table_mut) {
            let text = prefix_text(first.decor());
            let (header, rest) = split_header(&text);
            key.leaf_decor_mut().set_prefix(header);
            first.decor_mut().set_prefix(format!("\n{rest}"));
        }
    }
    root.insert_formatted(&key, toml_edit::Item::Value(version));
}

/// The text of a decor's prefix, empty when it has none or the default.
fn prefix_text(decor: &toml_edit::Decor) -> String {
    decor
        .prefix()
        .and_then(toml_edit::RawString::as_str)
        .unwrap_or("")
        .to_string()
}

/// The path of the table with a header that the file renders first.
fn first_table_path(root: &toml_edit::Table) -> Option<Vec<String>> {
    fn visit(
        table: &toml_edit::Table,
        path: &mut Vec<String>,
        best: &mut Option<(isize, Vec<String>)>,
    ) {
        for (key, item) in table {
            let toml_edit::Item::Table(t) = item else {
                continue;
            };
            path.push(key.to_string());
            if let Some(at) = t.position().filter(|_| !t.is_implicit() && !t.is_dotted())
                && best.as_ref().is_none_or(|(b, _)| at < *b)
            {
                *best = Some((at, path.clone()));
            }
            visit(t, path, best);
            path.pop();
        }
    }
    let mut best = None;
    visit(root, &mut Vec::new(), &mut best);
    best.map(|(_, path)| path)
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
