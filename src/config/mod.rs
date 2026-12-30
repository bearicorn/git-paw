//! Config version 3: its types, defaults and the questions every command asks
//! of it (which branch type a branch is, where it lands, which checks run).
//!
//! [`load`] reads the three layers; [`check`] reports what is wrong with a
//! file; [`template`] expands argument lists; [`v2`] says where each old key
//! went.

pub mod check;
pub mod load;
pub mod template;
pub mod v2;

use std::collections::BTreeMap;
use std::time::Duration;

use serde::Deserialize;

use crate::util::parse_duration;

/// The config version this git-paw reads.
pub const VERSION: i64 = 3;

/// The repository's config file, relative to the main checkout.
pub const REPO_FILE: &str = ".git-paw/config.toml";

/// The merged config every command reads.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Always 3 once loaded.
    pub version: Option<i64>,
    /// Branch types, by name.
    pub branches: BTreeMap<String, BranchType>,
    /// Worktree provisioning.
    pub worktree: WorktreeCfg,
    /// Named checks.
    pub verify: VerifyCfg,
    /// Landing.
    pub land: LandCfg,
    /// Git guards.
    pub guards: GuardsCfg,
}

/// A `[branches.<type>]` section.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct BranchType {
    /// The name template, with `{name}`.
    pub name: Option<String>,
    /// The branch it starts from; the default branch when unset.
    pub base: Option<String>,
    /// The branch it lands on; `base` when unset.
    pub land: Option<String>,
    /// Its own gate, in place of `[verify] gate`.
    pub gate: Option<Vec<String>>,
}

/// `[worktree]`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct WorktreeCfg {
    /// Where worktrees go, with `{repo}` and `{id}`.
    pub location: Option<String>,
    /// Files copied into each worktree.
    pub env: EnvCfg,
    /// Paths linked to the main checkout's copy.
    pub shared: Vec<String>,
    /// Port slots.
    pub ports: Option<PortsCfg>,
    /// Hooks.
    pub hooks: HooksCfg,
}

/// `[worktree] env`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct EnvCfg {
    /// Files copied, never linked.
    pub copy: Vec<String>,
}

/// `[worktree] ports`.
#[derive(Debug, Clone, Deserialize)]
pub struct PortsCfg {
    /// Variables that get a port each, in `.env.local`.
    #[serde(default)]
    pub vars: Vec<String>,
    /// The first port of slot 0.
    #[serde(default = "default_port_base")]
    pub base: u32,
    /// Ports per slot.
    #[serde(default = "default_stride")]
    pub stride: u32,
}

fn default_port_base() -> u32 {
    3100
}

fn default_stride() -> u32 {
    10
}

/// `[worktree] hooks`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct HooksCfg {
    /// Run after a worktree is set up.
    pub on_create: Option<Vec<String>>,
    /// Run before a worktree is removed.
    pub on_remove: Option<Vec<String>>,
}

/// `[verify]`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct VerifyCfg {
    /// The checks a worker runs before it stops.
    pub quick: Vec<String>,
    /// The checks git-paw runs on the commit that lands; unset means none
    /// configured, `[]` means no gate on purpose.
    pub gate: Option<Vec<String>>,
    /// A check running longer fails.
    pub timeout: Option<String>,
    /// What checks need installed.
    pub setup: Option<Vec<String>>,
    /// Files whose change after a rebase runs `setup` again.
    pub setup_on: Vec<String>,
    /// The checks, by name.
    pub checks: BTreeMap<String, Vec<String>>,
}

impl VerifyCfg {
    /// The check timeout; 30 minutes when unset.
    pub fn timeout(&self) -> Duration {
        self.timeout
            .as_deref()
            .and_then(parse_duration)
            .unwrap_or(Duration::from_mins(30))
    }
}

/// Local or host mode.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Land by fast-forward.
    #[default]
    Local,
    /// Push and open a request per branch.
    Host,
}

/// What host mode runs before it pushes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HostChecks {
    /// The full gate.
    #[default]
    Gate,
    /// The quick checks only.
    Quick,
    /// None: the request's CI is the gate of record.
    None,
}

/// `[land]`.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct LandCfg {
    /// Local or host mode.
    pub mode: Mode,
    /// Checkbox files whose tick-only conflicts keep every tick.
    pub ticks: Option<Vec<String>>,
    /// Reserved for v0.25.x.
    pub strategy: Option<String>,
    /// Where branches are pushed.
    pub remote: String,
    /// A host preset: `github` or `gitlab`.
    pub host: Option<String>,
    /// Opens a request.
    pub request: Option<Vec<String>>,
    /// Prints the branch's requests as a JSON array.
    pub state: Option<Vec<String>>,
    /// Changes a request's target.
    pub retarget: Option<Vec<String>>,
    /// Checks the host login, read-only.
    pub login: Option<Vec<String>>,
    /// What runs before a push.
    pub checks: HostChecks,
    /// Whether `clean` deletes pushed branches once merged.
    pub delete_remote: bool,
    /// Whether a bare `clean` keeps a branch that landed only on another branch
    /// than its own target, such as `staging`, until its work is there too.
    pub keep_until_target: bool,
    /// For how many days the last commit of a branch git-paw deleted is kept;
    /// 0 keeps none.
    pub keep_deleted_days: u32,
}

impl Default for LandCfg {
    fn default() -> Self {
        LandCfg {
            mode: Mode::Local,
            ticks: None,
            strategy: None,
            remote: "origin".to_string(),
            host: None,
            request: None,
            state: None,
            retarget: None,
            login: None,
            checks: HostChecks::Gate,
            delete_remote: true,
            keep_until_target: true,
            keep_deleted_days: 30,
        }
    }
}

impl LandCfg {
    /// The checkbox file globs; every `tasks.md` by default.
    pub fn tick_globs(&self) -> Vec<String> {
        self.ticks
            .clone()
            .unwrap_or_else(|| vec!["tasks.md".to_string()])
    }
}

/// `[guards]`.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct GuardsCfg {
    /// Also guard the worktrees `provision` sets up.
    pub provisioned: bool,
    /// Refuse `git push` from a guarded worktree.
    pub push: bool,
    /// Refuse a commit on any branch but the worktree's own.
    pub branch: bool,
    /// Hold integration when a worker changed git hooks or config (v0.25.0).
    pub hooks: bool,
}

impl Default for GuardsCfg {
    fn default() -> Self {
        GuardsCfg {
            provisioned: false,
            push: true,
            branch: true,
            hooks: true,
        }
    }
}

/// A branch's type, as its name or the record of `provision` says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TypeMatch {
    /// One type matches, with the `{name}` part.
    One(String, String),
    /// None matches.
    None,
    /// Several match.
    Several(Vec<String>),
}

/// The `{name}` part of `branch` under a name template, if it matches.
pub fn template_name(template: &str, branch: &str) -> Option<String> {
    let (pre, post) = template.split_once("{name}")?;
    let mid = branch.strip_prefix(pre)?.strip_suffix(post)?;
    (!mid.is_empty()).then(|| mid.to_string())
}

impl Config {
    /// Which branch type `branch` belongs to, by its name.
    pub fn type_of(&self, branch: &str) -> TypeMatch {
        let hits: Vec<(String, String)> = self
            .branches
            .iter()
            .filter_map(|(t, bt)| {
                let tmpl = bt.name.as_deref()?;
                template_name(tmpl, branch).map(|n| (t.clone(), n))
            })
            .collect();
        match hits.len() {
            0 => TypeMatch::None,
            1 => {
                let (t, n) = hits.into_iter().next().unwrap_or_default();
                TypeMatch::One(t, n)
            }
            _ => TypeMatch::Several(hits.into_iter().map(|(t, _)| t).collect()),
        }
    }

    /// The branch a type lands on, falling back to `default`.
    pub fn land_target(&self, kind: Option<&str>, default: &str) -> String {
        kind.and_then(|k| self.branches.get(k))
            .and_then(|bt| bt.land.clone().or_else(|| bt.base.clone()))
            .unwrap_or_else(|| default.to_string())
    }

    /// The branch a type starts from, falling back to `default`.
    pub fn start_point(&self, kind: Option<&str>, default: &str) -> String {
        kind.and_then(|k| self.branches.get(k))
            .and_then(|bt| bt.base.clone())
            .unwrap_or_else(|| default.to_string())
    }

    /// The gate for a branch type: its own, else `[verify] gate`.
    pub fn gate_for(&self, kind: Option<&str>) -> Option<Vec<String>> {
        kind.and_then(|k| self.branches.get(k))
            .and_then(|bt| bt.gate.clone())
            .or_else(|| self.verify.gate.clone())
    }

    /// Two types whose name templates can match one branch name.
    pub fn overlapping_types(&self) -> Vec<(String, String)> {
        let named: Vec<(&String, &str)> = self
            .branches
            .iter()
            .filter_map(|(t, bt)| bt.name.as_deref().map(|n| (t, n)))
            .collect();
        let mut out = Vec::new();
        for (i, (ta, a)) in named.iter().enumerate() {
            for (tb, b) in &named[i + 1..] {
                if templates_overlap(a, b) {
                    out.push(((*ta).clone(), (*tb).clone()));
                }
            }
        }
        out
    }
}

fn templates_overlap(a: &str, b: &str) -> bool {
    let (Some((ap, asu)), Some((bp, bsu))) = (a.split_once("{name}"), b.split_once("{name}"))
    else {
        return a == b;
    };
    (ap.starts_with(bp) || bp.starts_with(ap)) && (asu.ends_with(bsu) || bsu.ends_with(asu))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg(text: &str) -> Config {
        toml::from_str(text).unwrap()
    }

    #[test]
    fn matches_a_branch_to_its_type() {
        let c = cfg(
            "[branches.feature]\nname = \"feat/{name}\"\n[branches.fix]\nname = \"fix/{name}\"\nland = \"release\"\n",
        );
        assert_eq!(
            c.type_of("feat/login"),
            TypeMatch::One("feature".into(), "login".into())
        );
        assert_eq!(c.type_of("other"), TypeMatch::None);
        assert_eq!(c.land_target(Some("fix"), "main"), "release");
        assert_eq!(c.land_target(Some("feature"), "main"), "main");
        assert_eq!(c.land_target(None, "main"), "main");
    }

    #[test]
    fn reports_types_that_match_one_name() {
        let c = cfg(
            "[branches.a]\nname = \"feat/{name}\"\n[branches.b]\nname = \"feat/x{name}\"\n[branches.c]\nname = \"fix/{name}\"\n",
        );
        assert_eq!(
            c.overlapping_types(),
            vec![("a".to_string(), "b".to_string())]
        );
        assert!(matches!(c.type_of("feat/xy"), TypeMatch::Several(_)));
    }

    #[test]
    fn gate_prefers_the_type_then_verify() {
        let c = cfg(
            "[verify]\ngate = [\"lint\"]\n[branches.fix]\nname = \"fix/{name}\"\ngate = [\"test\"]\n",
        );
        assert_eq!(c.gate_for(Some("fix")), Some(vec!["test".to_string()]));
        assert_eq!(c.gate_for(None), Some(vec!["lint".to_string()]));
        assert_eq!(Config::default().gate_for(None), None);
    }

    #[test]
    fn defaults_hold_when_sections_are_missing() {
        let c = Config::default();
        assert_eq!(c.land.remote, "origin");
        assert!(c.land.delete_remote && c.land.keep_until_target);
        assert_eq!(c.verify.timeout(), Duration::from_mins(30));
        assert_eq!(c.land.tick_globs(), vec!["tasks.md"]);
        assert!(!c.guards.provisioned && c.guards.push);
    }
}
