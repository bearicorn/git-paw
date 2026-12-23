//! Reads the three config layers in order (the user file, the repository's file
//! as committed on the base branch, the local file for this clone), merges them
//! field by field and records where each value came from.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::Serialize;
use toml::Value;

use super::check::{Finding, Level, check_value_tree};
use super::{Config, REPO_FILE, VERSION};
use crate::error::{PawError, Result};
use crate::ports::Git;
use crate::util::fnv64;

/// The move steps from a version 2 config.
pub const MOVE_STEPS: &str = "run `git paw doctor`, then `git paw doctor --fix`, then `git paw init` (it keeps the old file as config.v2.toml)";

/// The user's config folder: `$XDG_CONFIG_HOME/git-paw`, else `~/.config/git-paw`.
pub fn config_home() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config").join("git-paw")
}

/// The user's state folder for git-paw: `$XDG_STATE_HOME/git-paw`, else
/// `~/.local/state/git-paw`.
pub fn state_home() -> PathBuf {
    xdg("XDG_STATE_HOME", ".local/state").join("git-paw")
}

fn xdg(var: &str, fallback: &str) -> PathBuf {
    match std::env::var_os(var) {
        Some(v) if !v.is_empty() => PathBuf::from(v),
        _ => home().join(fallback),
    }
}

/// The home folder.
pub fn home() -> PathBuf {
    std::env::var_os("HOME").map_or_else(|| PathBuf::from("/"), PathBuf::from)
}

/// The repository's name in state and local-config paths: its folder name and
/// a short hash of its canonical path, so two clones named `app` never meet.
pub fn repo_key(main_checkout: &Path) -> String {
    let canon = main_checkout
        .canonicalize()
        .unwrap_or_else(|_| main_checkout.to_path_buf());
    let name = canon
        .file_name()
        .map_or_else(|| "repo".into(), |n| n.to_string_lossy().into_owned());
    let hash = format!("{:016x}", fnv64(canon.to_string_lossy().as_bytes()));
    format!("{}-{}", crate::util::slug(&name), &hash[..8])
}

/// The local config file for a clone.
pub fn local_file(main_checkout: &Path) -> PathBuf {
    config_home()
        .join("repos")
        .join(format!("{}.toml", repo_key(main_checkout)))
}

/// The user-level config file.
pub fn user_file() -> PathBuf {
    config_home().join("config.toml")
}

/// The state folder for a clone.
pub fn state_dir(main_checkout: &Path) -> PathBuf {
    state_home().join(repo_key(main_checkout))
}

/// One config layer, as found.
#[derive(Debug, Clone, Serialize)]
pub struct Source {
    /// `user`, `repository` or `local`.
    pub layer: &'static str,
    /// Where it is: a path, or `<ref>:.git-paw/config.toml`.
    pub location: String,
    /// Whether it exists.
    pub exists: bool,
    /// Its `version`, when it has one.
    pub version: Option<i64>,
    /// Whether it was skipped, and why.
    pub skipped: Option<String>,
}

/// The repository's default branch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Base {
    /// Its name, such as `main`.
    pub name: String,
    /// The ref read for it: the local branch or its remote-tracking copy,
    /// whichever is ahead.
    pub rev: String,
}

/// The merged config with everything a command needs to say about it.
#[derive(Debug, Clone, Default)]
pub struct Loaded {
    /// The merged config.
    pub config: Config,
    /// The default branch, when there is one.
    pub base: Option<Base>,
    /// The three layers.
    pub sources: Vec<Source>,
    /// Dotted key to the layer it came from.
    pub provenance: BTreeMap<String, String>,
    /// One-line notices to print.
    pub notes: Vec<String>,
    /// Findings per file, keyed by layer.
    pub findings: Vec<(String, Finding)>,
    /// Whether the working tree's repository file is new or edited and not
    /// committed.
    pub uncommitted: bool,
    /// Why the config can't be used, if it can't.
    pub blocking: Option<PawError>,
    /// Whether a version 2 repository file was skipped for a version 3 local
    /// file.
    pub skipped_v2_base: bool,
}

impl Loaded {
    /// The config, or the reason it can't be used.
    pub fn require(&self) -> Result<&Config> {
        match &self.blocking {
            Some(e) => Err(e.clone()),
            None => Ok(&self.config),
        }
    }

    /// The default branch, or a refusal naming how to set one.
    pub fn base_name(&self) -> Result<String> {
        self.base.as_ref().map(|b| b.name.clone()).ok_or_else(|| {
            PawError::refused(
                "no default branch: the remote has none set and there is no `main`; run `git remote set-head origin --auto`",
            )
        })
    }
}

/// The remote git-paw reads the default branch from: `origin`, else the only one.
pub fn default_remote(git: &dyn Git) -> Result<Option<String>> {
    let remotes = git.remotes()?;
    if remotes.iter().any(|r| r == "origin") {
        return Ok(Some("origin".into()));
    }
    Ok(remotes.into_iter().next())
}

/// Finds the default branch, and which of the local branch and its
/// remote-tracking copy to read; a warning when they have diverged.
pub fn find_base(git: &dyn Git) -> Result<(Option<Base>, Option<String>)> {
    let remote = default_remote(git)?;
    let name = match &remote {
        Some(r) => git.remote_default(r)?,
        None => None,
    };
    let name = if let Some(n) = name {
        n
    } else {
        let has_main = git.tip("refs/heads/main")?.is_some()
            || remote.as_ref().is_some_and(|r| {
                git.tip(&format!("refs/remotes/{r}/main"))
                    .ok()
                    .flatten()
                    .is_some()
            });
        if !has_main {
            return Ok((None, None));
        }
        "main".to_string()
    };
    let local = format!("refs/heads/{name}");
    let tracking = remote.as_ref().map(|r| format!("refs/remotes/{r}/{name}"));
    let has_local = git.tip(&local)?.is_some();
    let has_tracking = match &tracking {
        Some(t) => git.tip(t)?.is_some(),
        None => false,
    };
    let (rev, warn) = match (has_local, has_tracking, tracking) {
        (true, true, Some(t)) => {
            if git.is_ancestor(&local, &t)? {
                (t, None)
            } else if git.is_ancestor(&t, &local)? {
                (local, None)
            } else {
                let w =
                    format!("{name} and its remote copy have diverged; reading the local branch");
                (local, Some(w))
            }
        }
        (false, true, Some(t)) => (t, None),
        _ => (local, None),
    };
    Ok((Some(Base { name, rev }), warn))
}

fn read_version(v: &Value) -> Option<i64> {
    v.get("version").and_then(Value::as_integer)
}

fn version_error(location: &str, version: Option<i64>) -> PawError {
    match version {
        Some(n) if n > VERSION => PawError::refused(format!(
            "{location} is config version {n}; this git-paw reads version {VERSION}: upgrade git-paw"
        )),
        Some(n) => PawError::refused(format!(
            "{location} is config version {n}, from git-paw v0.23.0 or earlier; {MOVE_STEPS}"
        )),
        None => PawError::refused(format!(
            "{location} has no `version`, so it is a config from git-paw v0.23.0 or earlier; {MOVE_STEPS}"
        )),
    }
}

fn merge(
    into: &mut Value,
    from: &Value,
    layer: &str,
    prefix: &str,
    prov: &mut BTreeMap<String, String>,
) {
    let (Value::Table(dst), Value::Table(src)) = (into, from) else {
        return;
    };
    for (k, v) in src {
        let key = if prefix.is_empty() {
            k.clone()
        } else {
            format!("{prefix}.{k}")
        };
        if let (Some(d @ Value::Table(_)), Value::Table(_)) = (dst.get_mut(k), v) {
            merge(d, v, layer, &key, prov);
        } else {
            dst.insert(k.clone(), v.clone());
            record(v, layer, &key, prov);
        }
    }
}

fn record(v: &Value, layer: &str, key: &str, prov: &mut BTreeMap<String, String>) {
    if let Value::Table(t) = v {
        for (k, x) in t {
            record(x, layer, &format!("{key}.{k}"), prov);
        }
    } else {
        prov.retain(|p, _| !p.starts_with(&format!("{key}.")));
        prov.insert(key.to_string(), layer.to_string());
    }
}

/// The host preset's commands, compiled in.
pub fn host_preset(name: &str) -> Option<Value> {
    let text = match name {
        "github" => include_str!("../../presets/hosts/github.toml"),
        "gitlab" => include_str!("../../presets/hosts/gitlab.toml"),
        _ => return None,
    };
    toml::from_str(text).ok()
}

fn parse(text: &str, location: &str) -> std::result::Result<Value, PawError> {
    toml::from_str::<Value>(text)
        .map_err(|e| PawError::failed(format!("{location} is not valid TOML: {}", e.message())))
}

/// Inputs for [`load`]: where each layer lives.
pub struct LoadFrom<'a> {
    /// The repository's main checkout.
    pub main: &'a Path,
    /// The user-level file.
    pub user: PathBuf,
    /// The local file.
    pub local: PathBuf,
    /// Read the working tree's repository file (or this file) instead of the
    /// base's, as `config check` does.
    pub working_file: Option<PathBuf>,
}

impl<'a> LoadFrom<'a> {
    /// The standard locations for a clone.
    pub fn standard(main: &'a Path) -> Self {
        LoadFrom {
            main,
            user: user_file(),
            local: local_file(main),
            working_file: None,
        }
    }
}

/// One layer's file: its name, where it is, and its text when it exists.
type Layer = (&'static str, String, Option<String>);

fn read_layers(git: &dyn Git, from: &LoadFrom<'_>, base: Option<&Base>) -> Result<Vec<Layer>> {
    let read = |p: &Path| std::fs::read_to_string(p).ok();
    let repo = match (&from.working_file, base) {
        (Some(f), _) => (f.display().to_string(), read(f)),
        (None, Some(b)) => (
            format!("{}:{REPO_FILE}", b.name),
            git.show_file(&b.rev, REPO_FILE)?,
        ),
        (None, None) => (format!("<no default branch>:{REPO_FILE}"), None),
    };
    Ok(vec![
        ("user", from.user.display().to_string(), read(&from.user)),
        ("repository", repo.0, repo.1),
        ("local", from.local.display().to_string(), read(&from.local)),
    ])
}

/// Checks each parsed layer's version and findings, and merges the usable ones.
fn merge_layers(parsed: &[(&'static str, String, Option<Value>)], out: &mut Loaded) -> Value {
    let local_v3 = parsed.iter().any(|(l, _, v)| {
        *l == "local" && v.as_ref().is_some_and(|v| read_version(v) == Some(VERSION))
    });
    let mut merged = Value::Table(toml::map::Map::new());
    for (layer, loc, value) in parsed {
        let mut source = Source {
            layer,
            location: loc.clone(),
            exists: value.is_some(),
            version: value.as_ref().and_then(read_version),
            skipped: None,
        };
        let Some(v) = value else {
            out.sources.push(source);
            continue;
        };
        let version = read_version(v);
        if version == Some(VERSION) {
            for f in check_value_tree(v) {
                if f.level == Level::Error {
                    out.blocking
                        .get_or_insert(PawError::failed(format!("{loc}: {}", f.message)));
                }
                out.findings.push(((*layer).to_string(), f));
            }
            merge(&mut merged, v, layer, "", &mut out.provenance);
        } else if *layer == "repository" && local_v3 && version.is_none_or(|n| n < VERSION) {
            let why = format!(
                "{loc} is a version 2 config, skipped while the local file is version 3; the team moves with {MOVE_STEPS}"
            );
            out.notes.push(why.clone());
            source.skipped = Some(why);
            out.skipped_v2_base = true;
        } else {
            out.blocking.get_or_insert(version_error(loc, version));
        }
        out.sources.push(source);
    }
    merged
}

/// Fills the commands the config leaves unset from its host preset.
fn apply_preset(merged: &mut Value, prov: &mut BTreeMap<String, String>) {
    let host = merged
        .get("land")
        .and_then(|l| l.get("host"))
        .and_then(Value::as_str)
        .map(str::to_string);
    if let Some(host) = host
        && let (Some(preset), Some(Value::Table(land))) =
            (host_preset(&host), merged.get_mut("land"))
    {
        for (k, v) in preset.as_table().into_iter().flatten() {
            if !land.contains_key(k) {
                land.insert(k.clone(), v.clone());
                prov.insert(format!("land.{k}"), format!("preset {host}"));
            }
        }
    }
}

/// Reads and merges the three layers. Never fails for a bad config: the
/// reason lands in [`Loaded::blocking`], so `doctor` and `init` can still run.
pub fn load(git: &dyn Git, from: &LoadFrom<'_>) -> Result<Loaded> {
    let mut out = Loaded::default();
    let (base, warn) = find_base(git)?;
    out.notes.extend(warn);
    out.base.clone_from(&base);

    let mut parsed = Vec::new();
    for (layer, loc, text) in read_layers(git, from, base.as_ref())? {
        let value = text.and_then(|t| match parse(&t, &loc) {
            Ok(v) => Some(v),
            Err(e) => {
                out.blocking.get_or_insert(e);
                None
            }
        });
        parsed.push((layer, loc, value));
    }
    let mut merged = merge_layers(&parsed, &mut out);
    apply_preset(&mut merged, &mut out.provenance);
    if let Value::Table(t) = &mut merged {
        t.remove("clone");
    }
    if out.blocking.is_none() {
        match merged.try_into::<Config>() {
            Ok(c) => out.config = c,
            Err(e) => out.blocking = Some(PawError::failed(format!("config: {}", e.message()))),
        }
    }

    // A working-tree file that is new or edited and not committed.
    if from.working_file.is_none() && from.main.join(REPO_FILE).exists() {
        let dirty = git.dirty_paths(from.main).unwrap_or_default();
        if dirty
            .iter()
            .any(|p| p == REPO_FILE || REPO_FILE.starts_with(p.as_str()))
        {
            out.uncommitted = true;
            let on = base
                .as_ref()
                .map_or("the base branch".to_string(), |b| b.name.clone());
            out.notes.push(format!(
                "{REPO_FILE} in the working tree is not committed; using the copy on {on}"
            ));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merging_keeps_the_last_layer_per_field_and_records_it() {
        let mut m = Value::Table(toml::map::Map::new());
        let mut prov = BTreeMap::new();
        let a: Value = toml::from_str("[land]\nmode = \"host\"\nremote = \"up\"\n").unwrap();
        let b: Value = toml::from_str("[land]\nremote = \"origin\"\n").unwrap();
        merge(&mut m, &a, "user", "", &mut prov);
        merge(&mut m, &b, "local", "", &mut prov);
        let c: Config = m.try_into().unwrap();
        assert_eq!(c.land.mode, super::super::Mode::Host);
        assert_eq!(c.land.remote, "origin");
        assert_eq!(prov["land.mode"], "user");
        assert_eq!(prov["land.remote"], "local");
    }

    #[test]
    fn repo_keys_are_stable_and_distinct() {
        let a = repo_key(Path::new("/nonexistent/a/app"));
        let b = repo_key(Path::new("/nonexistent/b/app"));
        assert!(a.starts_with("app-") && b.starts_with("app-"));
        assert_ne!(a, b);
        assert_eq!(a, repo_key(Path::new("/nonexistent/a/app")));
    }

    #[test]
    fn host_presets_parse_and_fill_every_command() {
        for h in ["github", "gitlab"] {
            let p = host_preset(h).unwrap();
            for k in ["request", "state", "retarget", "login"] {
                assert!(p.get(k).and_then(Value::as_array).is_some(), "{h} {k}");
            }
            assert!(
                check_value_tree(
                    &toml::from_str::<Value>(&format!("[land]\n{}", toml::to_string(&p).unwrap()))
                        .unwrap()
                )
                .is_empty()
            );
        }
    }

    #[test]
    fn version_errors_name_the_fix() {
        assert!(
            version_error("f", Some(4))
                .to_string()
                .contains("upgrade git-paw")
        );
        assert!(
            version_error("f", None)
                .to_string()
                .contains("git paw doctor --fix")
        );
        assert_eq!(version_error("f", Some(2)).code(), 2);
    }
}
