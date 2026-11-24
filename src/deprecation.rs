//! The deprecation registry and its single warning helper.
//!
//! Every deprecated user-visible item — a flag, a configuration key or value,
//! a skill name, a broker wire value, an output field — is recorded once in
//! [`REGISTRY`]. Warnings, `config check` findings, doctor rows and the CLI
//! reference's Deprecations section are all produced from it, so no second
//! list of deprecated items exists.
//!
//! A warning goes to stderr through [`warn`], at most once per item and
//! context per process, and never touches stdout or the exit code.

use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};

/// What sort of surface a deprecated item is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeprecationKind {
    /// A command-line flag spelling.
    Flag,
    /// A configuration key or table.
    ConfigKey,
    /// A deprecated value of a configuration key that is itself current.
    ConfigValue,
    /// A skill name.
    SkillName,
    /// A value the broker accepts on the wire.
    WireValue,
    /// A field of machine-readable output; published, never warned.
    OutputField,
}

impl DeprecationKind {
    /// The kind as the CLI reference names it.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Flag => "flag",
            Self::ConfigKey => "configuration key",
            Self::ConfigValue => "configuration value",
            Self::SkillName => "skill name",
            Self::WireValue => "wire value",
            Self::OutputField => "output field",
        }
    }
}

/// What replaces a deprecated item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Replacement {
    /// The spelling to use instead.
    Use(&'static str),
    /// The item was retired with no effect and nothing replaces it.
    NoEffect,
}

/// One deprecated item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Deprecation {
    /// The item as users write it (`--supervisor`, `[supervisor] cli`, …).
    pub item: &'static str,
    /// What sort of surface the item is.
    pub kind: DeprecationKind,
    /// The release that deprecated the item.
    pub since: &'static str,
    /// What to use instead, or the no-effect marker.
    pub replacement: Replacement,
    /// The release that removes the item; `None` when it stays readable for
    /// the life of the current format version.
    pub removed_in: Option<&'static str>,
}

/// The deprecated spelling of the broker's root identity.
pub const ROOT_IDENTITY: Deprecation = Deprecation {
    item: "supervisor (broker root identity)",
    kind: DeprecationKind::WireValue,
    since: "0.21.0",
    replacement: Replacement::Use("orchestrator"),
    removed_in: Some("1.0.0"),
};

/// The deprecated spelling of the verify nudge's message type.
pub const VERIFY_NOW_TYPE: Deprecation = Deprecation {
    item: "supervisor.verify-now (broker message type)",
    kind: DeprecationKind::WireValue,
    since: "0.21.0",
    replacement: Replacement::Use("orchestrator.verify-now"),
    removed_in: Some("1.0.0"),
};

/// The deprecated name of the orchestrator skill.
pub const SUPERVISOR_SKILL_NAME: Deprecation = Deprecation {
    item: "supervisor (skill name)",
    kind: DeprecationKind::SkillName,
    since: "0.21.0",
    replacement: Replacement::Use("orchestrator"),
    removed_in: Some("1.0.0"),
};

/// The deprecated user-override directory name of the orchestrator skill.
pub const SUPERVISOR_SKILL_OVERRIDE: Deprecation = Deprecation {
    item: "supervisor/ (skill override directory)",
    kind: DeprecationKind::SkillName,
    since: "0.21.0",
    replacement: Replacement::Use("orchestrator/"),
    removed_in: Some("1.0.0"),
};

/// The version-1 approval value `"auto"`, which version 2 spells
/// `"accept-edits"`. Read through migration, so it is never removed.
pub const V1_AUTO_APPROVAL: Deprecation = Deprecation {
    item: "\"auto\" (version-1 approval value)",
    kind: DeprecationKind::ConfigValue,
    since: "0.21.0",
    replacement: Replacement::Use("\"accept-edits\""),
    removed_in: None,
};

/// What a version-1 `"auto"` means once a file declares version 2.
pub const V1_AUTO_APPROVAL_DETAIL: &str =
    "in config version 2, \"auto\" launches the agent CLI's own auto mode";

/// The deprecated items that are not generated from another table.
pub static REGISTRY: &[Deprecation] = &[
    ROOT_IDENTITY,
    VERIFY_NOW_TYPE,
    SUPERVISOR_SKILL_NAME,
    SUPERVISOR_SKILL_OVERRIDE,
    V1_AUTO_APPROVAL,
    Deprecation {
        item: "mode (get_session_status output field)",
        kind: DeprecationKind::OutputField,
        since: "0.21.0",
        replacement: Replacement::Use("session_mode"),
        removed_in: Some("1.0.0"),
    },
    Deprecation {
        item: "--supervisor",
        kind: DeprecationKind::Flag,
        since: "0.21.0",
        replacement: Replacement::Use("--coordinated"),
        removed_in: Some("1.0.0"),
    },
    Deprecation {
        item: "--no-supervisor",
        kind: DeprecationKind::Flag,
        since: "0.21.0",
        replacement: Replacement::Use("--bare"),
        removed_in: Some("1.0.0"),
    },
];

/// The release that moved the version-1 `[supervisor]` keys.
const CONFIG_V2_SINCE: &str = "0.21.0";

/// The release that retired the auto-approval tables.
const AUTO_APPROVAL_SINCE: &str = "0.17.0";

/// Every deprecated item git-paw knows about: [`REGISTRY`] plus one
/// configuration-key entry per row of the version-1 → version-2 mapping
/// ([`crate::config::migrate::V1_TO_V2`]). Configuration entries have no
/// removal release: version-1 files keep loading through migration.
#[must_use]
pub fn registry() -> &'static [Deprecation] {
    static ALL: OnceLock<Vec<Deprecation>> = OnceLock::new();
    ALL.get_or_init(|| {
        use crate::config::migrate::{KeyTarget, V1_TO_V2};
        let leak = |s: String| -> &'static str { Box::leak(s.into_boxed_str()) };
        let mut all = REGISTRY.to_vec();
        all.extend(V1_TO_V2.iter().map(|m| {
            let (since, replacement) = match m.to {
                KeyTarget::Moved(to) => (CONFIG_V2_SINCE, Replacement::Use(leak(to.to_string()))),
                KeyTarget::Dropped => (AUTO_APPROVAL_SINCE, Replacement::NoEffect),
            };
            Deprecation {
                item: leak(m.from.to_string()),
                kind: DeprecationKind::ConfigKey,
                since,
                replacement,
                removed_in: None,
            }
        }));
        all
    })
}

/// The warning line for `dep`, prefixed with `context` (a file path, for a
/// configuration item) when given.
#[must_use]
pub fn notice(dep: &Deprecation, context: Option<&str>) -> String {
    notice_for(&[dep], context)
}

/// One warning line naming every item in `deps`, which share their
/// deprecating release, removal release and replacement.
///
/// Used where a capability groups several items into one line per file (a
/// version-1 key family, the deprecated auto-approval tables).
#[must_use]
pub fn notice_for(deps: &[&Deprecation], context: Option<&str>) -> String {
    let items = deps.iter().map(|d| d.item).collect::<Vec<_>>().join(", ");
    notice_line(deps, &items, context)
}

/// The warning line for `deps`, naming them as `items`.
fn notice_line(deps: &[&Deprecation], items: &str, context: Option<&str>) -> String {
    let Some(first) = deps.first() else {
        return String::new();
    };
    let verb = if deps.len() == 1 { "is" } else { "are" };
    let context = context.map(|ctx| format!("{ctx}: ")).unwrap_or_default();
    let removal = first
        .removed_in
        .map(|removed| format!(" and will be removed in {removed}"))
        .unwrap_or_default();
    let mut replacements: Vec<&str> = Vec::new();
    for dep in deps {
        if let Replacement::Use(new) = dep.replacement
            && !replacements.contains(&new)
        {
            replacements.push(new);
        }
    }
    let advice = if replacements.is_empty() {
        "it has no effect and can be removed".to_string()
    } else {
        format!("use {} instead", replacements.join(", "))
    };
    format!(
        "warning: {context}{items} {verb} deprecated since {}{removal}; {advice}",
        first.since
    )
}

/// One warning line for `dep` used at each of `paths` in `context`, with
/// `detail` appended, e.g. `warning: <file>: "auto" (version-1 approval
/// value) at supervisor.agent_approval, profiles.routine.approval is
/// deprecated since 0.21.0; use "accept-edits" instead — <detail>`.
#[must_use]
pub fn notice_at(
    dep: &Deprecation,
    paths: &[String],
    context: Option<&str>,
    detail: &str,
) -> String {
    let items = format!("{} at {}", dep.item, paths.join(", "));
    format!("{} — {detail}", notice_line(&[dep], &items, context))
}

/// Warns once per process for `dep` used at `paths` in `context`, as one line
/// (see [`notice_at`]). Prints nothing when `paths` is empty. Returns whether
/// a line was printed.
pub fn warn_at(dep: &Deprecation, paths: &[String], context: Option<&str>, detail: &str) -> bool {
    if paths.is_empty() || dep.kind == DeprecationKind::OutputField {
        return false;
    }
    let key = format!(
        "{}\u{1e}{}\u{1e}{}",
        context.unwrap_or(""),
        dep.item,
        paths.join("\u{1f}")
    );
    warn_once(key, &notice_at(dep, paths, context, detail))
}

fn already_warned() -> &'static Mutex<HashSet<String>> {
    static SEEN: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    SEEN.get_or_init(|| Mutex::new(HashSet::new()))
}

/// Prints `line` to stderr unless a line with the same `key` was already
/// printed by this process. Returns whether it printed.
fn warn_once(key: String, line: &str) -> bool {
    let first = already_warned()
        .lock()
        .map_or(true, |mut seen| seen.insert(key));
    if first {
        eprintln!("{line}");
    }
    first
}

/// Warns on stderr that `dep` was used, once per item and context per
/// process. Output fields never warn. Returns whether a line was printed.
pub fn warn(dep: &Deprecation, context: Option<&str>) -> bool {
    warn_group(&[dep], context)
}

/// Warns once per process for the group `deps` in `context`, as one line
/// naming every item (see [`notice_for`]). Returns whether a line was printed.
pub fn warn_group(deps: &[&Deprecation], context: Option<&str>) -> bool {
    let deps: Vec<&Deprecation> = deps
        .iter()
        .copied()
        .filter(|d| d.kind != DeprecationKind::OutputField)
        .collect();
    if deps.is_empty() {
        return false;
    }
    let items = deps
        .iter()
        .map(|d| d.item)
        .collect::<Vec<_>>()
        .join("\u{1f}");
    let key = format!("{}\u{1e}{items}", context.unwrap_or(""));
    warn_once(key, &notice_for(&deps, context))
}

/// The registry entry for `item`, if it is deprecated.
#[must_use]
pub fn lookup(item: &str) -> Option<&'static Deprecation> {
    registry().iter().find(|d| d.item == item)
}

/// The deprecated flag spellings present in the raw arguments `raw`, in the
/// order they appear. Arguments after a `--` terminator are not inspected.
#[must_use]
pub fn scan_args<S: AsRef<str>>(raw: &[S]) -> Vec<&'static Deprecation> {
    scan_args_in(registry(), raw)
}

fn scan_args_in<S: AsRef<str>>(
    registry: &'static [Deprecation],
    raw: &[S],
) -> Vec<&'static Deprecation> {
    let mut found: Vec<&'static Deprecation> = Vec::new();
    for arg in raw.iter().map(AsRef::as_ref) {
        if arg == "--" {
            break;
        }
        let spelling = arg.split_once('=').map_or(arg, |(flag, _)| flag);
        if let Some(dep) = registry
            .iter()
            .find(|d| d.kind == DeprecationKind::Flag && d.item == spelling)
            && !found.contains(&dep)
        {
            found.push(dep);
        }
    }
    found
}

#[cfg(test)]
fn parse_version(v: &str) -> Option<(u64, u64, u64)> {
    let mut parts = v.split('.').map(|p| p.parse::<u64>().ok());
    let version = (parts.next()??, parts.next()??, parts.next()??);
    parts.next().is_none().then_some(version)
}

#[cfg(test)]
/// The entries of `registry` whose removal release is at or before `version`.
fn overdue<'a>(registry: &'a [Deprecation], version: &str) -> Vec<&'a Deprecation> {
    let Some(current) = parse_version(version) else {
        return Vec::new();
    };
    registry
        .iter()
        .filter(|d| {
            d.removed_in
                .and_then(parse_version)
                .is_some_and(|removed| removed <= current)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const FLAG: Deprecation = Deprecation {
        item: "--old-flag",
        kind: DeprecationKind::Flag,
        since: "0.21.0",
        replacement: Replacement::Use("--new-flag"),
        removed_in: Some("1.0.0"),
    };
    const KEY: Deprecation = Deprecation {
        item: "[old] key",
        kind: DeprecationKind::ConfigKey,
        since: "0.21.0",
        replacement: Replacement::Use("[new] key"),
        removed_in: None,
    };
    const NO_EFFECT: Deprecation = Deprecation {
        item: "[old.table]",
        kind: DeprecationKind::ConfigKey,
        since: "0.17.0",
        replacement: Replacement::NoEffect,
        removed_in: None,
    };
    const VALUE: Deprecation = Deprecation {
        item: "\"old\" (in [t] k)",
        kind: DeprecationKind::ConfigValue,
        since: "0.21.0",
        replacement: Replacement::Use("\"new\""),
        removed_in: None,
    };
    const FIELD: Deprecation = Deprecation {
        item: "old_field",
        kind: DeprecationKind::OutputField,
        since: "0.21.0",
        replacement: Replacement::Use("new_field"),
        removed_in: Some("1.0.0"),
    };
    static TEST_REGISTRY: &[Deprecation] = &[FLAG, KEY, NO_EFFECT, VALUE, FIELD];

    #[test]
    fn notice_renders_each_kind_with_and_without_removal_and_context() {
        let cases: &[(&Deprecation, Option<&str>, &str)] = &[
            (
                &FLAG,
                None,
                "warning: --old-flag is deprecated since 0.21.0 and will be removed in 1.0.0; use --new-flag instead",
            ),
            (
                &KEY,
                Some("/repo/.git-paw/config.toml"),
                "warning: /repo/.git-paw/config.toml: [old] key is deprecated since 0.21.0; use [new] key instead",
            ),
            (
                &NO_EFFECT,
                Some("cfg.toml"),
                "warning: cfg.toml: [old.table] is deprecated since 0.17.0; it has no effect and can be removed",
            ),
            (
                &VALUE,
                Some("cfg.toml"),
                "warning: cfg.toml: \"old\" (in [t] k) is deprecated since 0.21.0; use \"new\" instead",
            ),
            (
                &FIELD,
                None,
                "warning: old_field is deprecated since 0.21.0 and will be removed in 1.0.0; use new_field instead",
            ),
        ];
        for (dep, ctx, expected) in cases {
            assert_eq!(notice(dep, *ctx), *expected, "{}", dep.item);
        }
    }

    #[test]
    fn grouped_notice_names_every_item_on_one_line() {
        let other = Deprecation {
            item: "[old.other]",
            ..NO_EFFECT
        };
        assert_eq!(
            notice_for(&[&NO_EFFECT, &other], Some("cfg.toml")),
            "warning: cfg.toml: [old.table], [old.other] are deprecated since 0.17.0; it has no effect and can be removed"
        );
    }

    #[test]
    fn scan_args_reports_present_flags_and_ignores_absent_ones() {
        let cases: &[(&[&str], &[&str])] = &[
            (&["git-paw", "start", "--old-flag"], &["--old-flag"]),
            (&["git-paw", "start", "--old-flag=x"], &["--old-flag"]),
            (&["git-paw", "start", "--new-flag"], &[]),
            (
                &["git-paw", "start", "--old-flag", "--old-flag"],
                &["--old-flag"],
            ),
            // Only flag entries are matched against arguments.
            (&["git-paw", "old_field"], &[]),
        ];
        for (raw, expected) in cases {
            let found: Vec<&str> = scan_args_in(TEST_REGISTRY, raw)
                .iter()
                .map(|d| d.item)
                .collect();
            assert_eq!(&found, expected, "{raw:?}");
        }
    }

    #[test]
    fn arguments_after_a_terminator_are_not_inspected() {
        let raw = ["git-paw", "start", "--", "--old-flag"];
        assert!(scan_args_in(TEST_REGISTRY, &raw).is_empty());
        assert!(scan_args(&["start", "--", "--supervisor"]).is_empty());
    }

    #[test]
    fn a_deprecated_configuration_value_warns_once_per_file() {
        let repo = "/tmp/once-per-file/repo/.git-paw/config.toml";
        let global = "/tmp/once-per-file/global/config.toml";
        assert!(warn(&VALUE, Some(repo)), "first use in the repo file warns");
        assert!(!warn(&VALUE, Some(repo)), "second load stays silent");
        assert!(
            warn(&VALUE, Some(global)),
            "the global file warns on its own"
        );
        assert!(!warn(&VALUE, Some(global)));
    }

    #[test]
    fn output_fields_never_warn() {
        assert!(!warn(&FIELD, None));
    }

    #[test]
    fn each_entry_is_complete() {
        for dep in registry().iter().chain(TEST_REGISTRY) {
            assert!(!dep.item.trim().is_empty(), "empty item: {dep:?}");
            let since = parse_version(dep.since)
                .unwrap_or_else(|| panic!("{}: since {:?} is not x.y.z", dep.item, dep.since));
            if let Replacement::Use(new) = dep.replacement {
                assert!(!new.trim().is_empty(), "{}: empty replacement", dep.item);
            }
            if let Some(removed) = dep.removed_in {
                let removed = parse_version(removed)
                    .unwrap_or_else(|| panic!("{}: removed_in {removed:?} is not x.y.z", dep.item));
                assert!(removed > since, "{}: removed before deprecated", dep.item);
            }
        }
    }

    #[test]
    fn no_entry_outlives_its_removal() {
        let late = overdue(registry(), env!("CARGO_PKG_VERSION"));
        assert!(
            late.is_empty(),
            "registry entries past their removal release must be removed: {:?}",
            late.iter().map(|d| d.item).collect::<Vec<_>>()
        );
    }

    #[test]
    fn an_overdue_entry_fails_the_guard() {
        let registry = [FLAG];
        let cases = [
            ("1.0.0", true),
            ("1.2.3", true),
            ("0.21.0", false),
            ("0.99.9", false),
        ];
        for (version, fails) in cases {
            let late = overdue(&registry, version);
            assert_eq!(!late.is_empty(), fails, "crate version {version}");
            if fails {
                assert_eq!(late[0].item, "--old-flag");
            }
        }
    }
}
