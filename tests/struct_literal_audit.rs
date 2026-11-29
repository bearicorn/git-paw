//! The struct-literal rule (`code-architecture` *Widely built structs are
//! built from a default outside their module*).
//!
//! A struct built by a literal at more than three sites outside its defining
//! module is listed in [`COVERED`]. Outside that module its literals end with
//! `..Default::default()` or `..` a fixture builder, so adding a field with a
//! default edits only the struct, its default and the code that reads it.
//!
//! A struct that persists to disk or crosses the wire, or that holds a value
//! with no neutral default (a domain enum, a borrowed package), is
//! [`Kind::Builder`]: production code keeps exhaustive literals of it, so the
//! compiler still flags a forgotten field where it matters, and only test
//! code goes through the fixture builder in its module's `test_support`.

use std::collections::BTreeMap;
use std::path::Path;

#[path = "helpers/source_scan.rs"]
mod source_scan;
#[path = "helpers/struct_literals.rs"]
mod struct_literals;

use struct_literals::literals_of;

/// How a covered struct is built outside its module.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Every literal outside the module ends with a `..base` update.
    Defaulted,
    /// Production literals stay exhaustive; test literals end with `..` the
    /// fixture builder in the module's `test_support`, or `Default` where the
    /// struct has one.
    Builder,
}

/// A struct the rule covers: its name, the file that defines it, and how it
/// is built. Adding a struct is one line here.
struct Covered {
    name: &'static str,
    defined_in: &'static str,
    kind: Kind,
}

const fn defaulted(name: &'static str, defined_in: &'static str) -> Covered {
    Covered {
        name,
        defined_in,
        kind: Kind::Defaulted,
    }
}

const fn builder(name: &'static str, defined_in: &'static str) -> Covered {
    Covered {
        name,
        defined_in,
        kind: Kind::Builder,
    }
}

/// The structs built by a literal at more than three sites outside their
/// module, as counted when the rule was introduced (task 7.1).
const COVERED: &[Covered] = &[
    // Persisted to disk or sent over the wire.
    builder("Session", "src/session.rs"),
    builder("WorktreeEntry", "src/session.rs"),
    builder("RepoAgentEntry", "src/session.rs"),
    builder("RepoSessionFile", "src/session.rs"),
    builder("AgentStatusEntry", "src/broker/mod.rs"),
    builder("WaveStatus", "src/broker/mod.rs"),
    builder("AgentStatus", "src/broker/wire.rs"),
    builder("RecordEntry", "src/cli_setup/record.rs"),
    builder("ActiveRun", "src/delegate.rs"),
    builder("ManualApproval", "src/supervisor/manual_approvals.rs"),
    builder("SkillTemplate", "src/skills.rs"),
    // Mapped from or saved as configuration: a production literal stays
    // exhaustive so a new key is never dropped silently. Tests build them
    // from `Default`.
    builder("PawConfig", "src/config/mod.rs"),
    builder("SupervisorConfig", "src/config/supervisor.rs"),
    builder("GateCommands", "src/skills.rs"),
    builder("GridSettings", "src/surface.rs"),
    // A field with no neutral default.
    builder("Snapshots", "src/cli_setup/plan.rs"),
    builder("ResolvedPackage", "src/skills.rs"),
    builder("RenderInputs", "src/skills.rs"),
    builder("SpecEntry", "src/specs/mod.rs"),
    builder("Attributed", "src/supervisor/drive/budget.rs"),
    builder("HandOff", "src/supervisor/escalation.rs"),
    builder("SessionPlan", "src/terminal/mod.rs"),
    builder("PendingEntryPoint", "src/commands/entry_points.rs"),
    // Built from `Default`.
    defaulted("CommandOutput", "src/command_runner.rs"),
    defaulted("CommandStatus", "src/command_runner.rs"),
    defaulted("SpawnSpec", "src/command_runner.rs"),
    defaulted("SurfaceSpec", "src/terminal/mod.rs"),
    defaulted("GridGeometry", "src/terminal/mod.rs"),
    defaulted("PaneSpec", "src/tmux/command.rs"),
    defaulted("WorktreeAssignment", "src/agents.rs"),
    defaulted("TaskPromptTemplates", "src/task_prompts.rs"),
    defaulted("WorktreeInputs", "src/skills.rs"),
    defaulted("SkillRoots", "src/skills.rs"),
    defaulted("WatchTarget", "src/broker/mod.rs"),
    defaulted("RoleGatingContext", "src/opsx/role_guard.rs"),
    defaulted("GitPawMcpServer", "src/mcp/server.rs"),
    defaulted("RepoContext", "src/mcp/mod.rs"),
    defaulted("CliSetupFacts", "src/cli_setup/facts.rs"),
    builder("SupervisorOptions", "src/commands/supervisor.rs"),
    defaulted("UsageTotals", "src/agent_cli/usage.rs"),
    defaulted("BudgetCaps", "src/supervisor/drive/budget.rs"),
    defaulted("Caps", "src/usage.rs"),
];

/// The threshold: a struct built at more than this many outside sites is
/// covered.
const MAX_UNCOVERED_SITES: usize = 3;

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// Every `.rs` file under `src/` and `tests/`, as (repo-relative path, text),
/// leaving out `tests/fixtures/`: its files are the audit's own inputs.
fn rust_files() -> Vec<(String, String)> {
    fn walk(dir: &Path, out: &mut Vec<(String, String)>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if path != root().join("tests").join("fixtures") {
                    walk(&path, out);
                }
            } else if path.extension().is_some_and(|e| e == "rs")
                && let Ok(text) = std::fs::read_to_string(&path)
            {
                let rel = path
                    .strip_prefix(root())
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                out.push((rel, text));
            }
        }
    }
    let mut out = Vec::new();
    walk(&root().join("src"), &mut out);
    walk(&root().join("tests"), &mut out);
    out.sort();
    assert!(out.len() > 100, "the audit must see the source tree");
    out
}

/// For each file a `#[path = "…"]` attribute pulls in, the file declaring it.
fn path_parents(files: &[(String, String)]) -> BTreeMap<String, String> {
    let mut parents = BTreeMap::new();
    for (path, text) in files {
        let dir = Path::new(path).parent().unwrap_or(Path::new(""));
        for line in text.lines() {
            let Some(rest) = line.trim().strip_prefix("#[path = \"") else {
                continue;
            };
            let Some(target) = rest.split('"').next() else {
                continue;
            };
            parents.insert(normalize(&dir.join(target)), path.clone());
        }
    }
    parents
}

fn normalize(path: &Path) -> String {
    let mut parts: Vec<String> = Vec::new();
    for part in path.components() {
        match part {
            std::path::Component::ParentDir => {
                parts.pop();
            }
            std::path::Component::CurDir => {}
            other => parts.push(other.as_os_str().to_string_lossy().into_owned()),
        }
    }
    parts.join("/")
}

/// The file whose module `path` belongs to, following `#[path]` parents.
fn owner(path: &str, parents: &BTreeMap<String, String>) -> String {
    let mut current = path.to_string();
    while let Some(parent) = parents.get(&current) {
        current.clone_from(parent);
    }
    current
}

/// Whether `path` is inside the module `defined_in` declares: the file
/// itself, a `#[path]` child of it, or a file under its module directory.
fn inside_module(path: &str, defined_in: &str, parents: &BTreeMap<String, String>) -> bool {
    let path = owner(path, parents);
    let module_dir = defined_in.strip_suffix("/mod.rs").map_or_else(
        || defined_in.trim_end_matches(".rs").to_string(),
        str::to_string,
    );
    path == defined_in || path.starts_with(&format!("{module_dir}/"))
}

/// Whether every line of `path` is test code: an integration test, or a file
/// a `#[cfg(test)]` `#[path]` attribute includes.
fn is_test_file(path: &str, parents: &BTreeMap<String, String>) -> bool {
    path.starts_with("tests/")
        || path.ends_with("/tests.rs")
        || path.ends_with("_tests.rs")
        || (parents.contains_key(path) && path.contains("test"))
}

/// The rule's findings for one file, as `path:line: Struct …` lines.
fn violations_in(
    path: &str,
    text: &str,
    covered: &[Covered],
    parents: &BTreeMap<String, String>,
) -> Vec<String> {
    let mut found = Vec::new();
    for c in covered {
        if !text.contains(c.name) {
            continue;
        }
        let inside = inside_module(path, c.defined_in, parents);
        for lit in literals_of(text, c.name) {
            let production = !is_test_file(path, parents) && !lit.in_test_item;
            if c.kind == Kind::Builder
                && production
                && lit.base.as_deref().is_some_and(is_default_base)
            {
                found.push(format!(
                    "{path}:{}: production `{}` literal ends with `..{}`; list every field \
                     so a new one is not dropped silently",
                    lit.line,
                    c.name,
                    lit.base.as_deref().unwrap_or_default()
                ));
                continue;
            }
            if inside || !lit.exhaustive || (c.kind == Kind::Builder && production) {
                continue;
            }
            let fix = match c.kind {
                Kind::Defaulted => "end it with `..Default::default()` or a builder",
                Kind::Builder => "end it with `..` its fixture builder",
            };
            found.push(format!(
                "{path}:{}: exhaustive `{}` literal outside {}; {fix}",
                lit.line, c.name, c.defined_in
            ));
        }
    }
    found
}

/// Whether a `..base` expression is a `Default` value: `Default::default()`
/// or `<Type>::default()`.
fn is_default_base(base: &str) -> bool {
    base == "Default::default()" || base.ends_with("::default()")
}

/// Spec scenario "The audit flags an exhaustive literal outside the module",
/// over the whole tree: no covered struct has an exhaustive literal outside
/// its module, except persisted structs in production code.
#[test]
fn widely_built_structs_are_built_from_a_default_outside_their_module() {
    let files = rust_files();
    let parents = path_parents(&files);
    for c in COVERED {
        assert!(
            root().join(c.defined_in).is_file(),
            "{} names a missing file {}",
            c.name,
            c.defined_in
        );
    }
    let violations: Vec<String> = files
        .iter()
        .flat_map(|(path, text)| violations_in(path, text, COVERED, &parents))
        .collect();
    assert!(
        violations.is_empty(),
        "{} exhaustive literal(s) of covered structs:\n{}",
        violations.len(),
        violations.join("\n")
    );
}

/// The `pub` structs defined in production code under `src/`, with the file
/// defining each; a name defined twice is left out, since a literal could
/// not be told apart.
fn production_structs(
    files: &[(String, String)],
    parents: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    let mut defs: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (path, text) in files {
        if !path.starts_with("src/") || is_test_file(path, parents) {
            continue;
        }
        let production = source_scan::production_code(text);
        for line in production.lines() {
            let line = line.trim_start();
            let Some(rest) = line
                .strip_prefix("pub struct ")
                .or_else(|| line.strip_prefix("pub(crate) struct "))
            else {
                continue;
            };
            let name: String = rest
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            if rest[name.len()..].trim_start().starts_with(['{', '<']) {
                defs.entry(name).or_default().push(path.clone());
            }
        }
    }
    defs.into_iter()
        .filter(|(_, paths)| paths.len() == 1)
        .map(|(name, mut paths)| (name, paths.remove(0)))
        .collect()
}

/// Every struct built at more than [`MAX_UNCOVERED_SITES`] sites outside its
/// module is in [`COVERED`], so a struct that crosses the threshold is added
/// to the rule rather than escaping it.
#[test]
fn every_widely_built_struct_is_covered() {
    let files = rust_files();
    let parents = path_parents(&files);
    let mut uncovered = Vec::new();
    for (name, defined_in) in production_structs(&files, &parents) {
        if COVERED.iter().any(|c| c.name == name) {
            continue;
        }
        let sites: usize = files
            .iter()
            .filter(|(path, text)| {
                text.contains(name.as_str()) && !inside_module(path, &defined_in, &parents)
            })
            .map(|(_, text)| literals_of(text, &name).len())
            .sum();
        if sites > MAX_UNCOVERED_SITES {
            uncovered.push(format!(
                "{name} ({defined_in}): {sites} outside literal sites"
            ));
        }
    }
    assert!(
        uncovered.is_empty(),
        "add these to COVERED in tests/struct_literal_audit.rs:\n{}",
        uncovered.join("\n")
    );
}

/// Spec scenario "The audit flags an exhaustive literal outside the module":
/// a fixture file building a covered struct with every field listed and no
/// `..` makes the audit fail, naming the file, the line and the struct.
#[test]
fn an_exhaustive_literal_in_a_fixture_file_fails_the_audit() {
    let path = "tests/fixtures/struct_literal_audit/exhaustive_literal.rs";
    let text = std::fs::read_to_string(root().join(path)).expect("fixture exists");
    let parents = BTreeMap::new();

    let violations = violations_in(path, &text, COVERED, &parents);

    assert_eq!(violations.len(), 1, "{violations:#?}");
    let line = text
        .lines()
        .position(|l| l.trim_start().starts_with("PawConfig {"))
        .expect("the fixture builds a PawConfig")
        + 1;
    assert!(
        violations[0].starts_with(&format!("{path}:{line}: exhaustive `PawConfig` literal")),
        "{}",
        violations[0]
    );
}

/// A production literal of a builder struct (persisted, or mapped from
/// configuration) that ends with a `Default` base is a finding, inside its
/// module too: a new field would compile and be dropped silently.
#[test]
fn a_defaulted_production_literal_of_a_builder_struct_is_a_finding() {
    let text = "fn to_model() -> SupervisorConfig {\n    SupervisorConfig {\n        \
                cli: None,\n        ..Default::default()\n    }\n}\n";
    let violations = violations_in("src/config/wire.rs", text, COVERED, &BTreeMap::new());
    assert_eq!(violations.len(), 1, "{violations:#?}");
    assert!(
        violations[0].starts_with("src/config/wire.rs:2: production `SupervisorConfig`"),
        "{}",
        violations[0]
    );
}

/// The fixture's update literal and destructuring pattern are not findings.
#[test]
fn a_literal_ending_in_a_base_is_not_a_finding() {
    let text = "fn f(c: PawConfig) {\n    let a = PawConfig {\n        mouse: Some(true),\n        \
                ..Default::default()\n    };\n    let PawConfig { mouse, .. } = c;\n}\n";
    let violations = violations_in("tests/x.rs", text, COVERED, &BTreeMap::new());
    assert!(violations.is_empty(), "{violations:#?}");
}
