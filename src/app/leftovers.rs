//! What v0.23.0 left behind: finding it, path by path, and clearing it for
//! `doctor --fix`. Files a person may want (logs, summaries, anything they
//! added themselves) stay, and so does whatever git tracks until the
//! repository has a version 3 config.

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::app::Env;
use crate::app::records::{WorktreeRec, Worktrees, read, write};
use crate::error::Result;

/// Something v0.23.0 left behind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Leftover {
    /// What it is.
    pub kind: Kind,
    /// Which: a path, a line, a session's name.
    pub what: String,
}

/// The kinds of leftover.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// A session's record, outside the repository.
    SessionRecord,
    /// The tmux session it recorded.
    TmuxSession,
    /// A block in a git hook.
    Hook,
    /// A marker file in a worktree's git folder.
    Marker,
    /// Its helper scripts, skills and scratch files under `.git-paw/`.
    Helper,
    /// Its sections in the tracked `AGENTS.md`.
    AgentsSection,
    /// A line in the tracked `.gitignore`.
    IgnoreLine,
    /// An allow or deny rule `setup-cli` wrote to a CLI's settings.
    SetupRule,
    /// `setup-cli`'s record of those rules.
    SetupRecord,
    /// The user-level config, in a folder this release doesn't read.
    UserConfig,
}

impl Kind {
    /// The kind in words.
    pub fn label(self) -> &'static str {
        match self {
            Kind::SessionRecord => "session record",
            Kind::TmuxSession => "tmux session",
            Kind::Hook => "hook",
            Kind::Marker => "marker file",
            Kind::Helper => "helper files",
            Kind::AgentsSection => "AGENTS.md section",
            Kind::IgnoreLine => ".gitignore line",
            Kind::SetupRule => "CLI rule",
            Kind::SetupRecord => "setup record",
            Kind::UserConfig => "user-level config",
        }
    }

    /// Whether clearing it changes a file git tracks.
    pub fn tracked(self) -> bool {
        matches!(self, Kind::AgentsSection | Kind::IgnoreLine)
    }
}

impl Leftover {
    /// What to do about it, before `--fix`.
    pub fn way(&self, deferred: bool) -> String {
        match self.kind {
            Kind::TmuxSession => format!(
                "`tmux kill-session -t {}` stops it if it still runs",
                self.what
            ),
            Kind::SetupRule => "remove it by hand if you no longer want it".into(),
            Kind::UserConfig => {
                "`git paw init` keeps it as config.v2.toml and lists what to carry over".into()
            }
            k if k.tracked() && deferred => {
                "`git paw doctor --fix` clears it once the version 3 config is committed".into()
            }
            _ => "`git paw doctor --fix` clears it".into(),
        }
    }
}

const HOOK_START: &str = "# >>> git-paw managed hook >>>";
const HOOK_END: &str = "# <<< git-paw managed hook <<<";
const HOOKS: &[&str] = &["post-commit", "post-rewrite", "pre-push", "pre-commit"];
const MARKERS: &[&str] = &["paw-agent-id", "paw-frozen", "paw-verified"];
const SECTIONS: &[(&str, &str)] = &[
    ("<!-- git-paw:start", "<!-- git-paw:end -->"),
    (
        "<!-- git-paw-orchestrator:start -->",
        "<!-- git-paw-orchestrator:end -->",
    ),
];
/// Folders it filled, and the names it put there: anything else in them is
/// the person's.
const FOLDERS: &[(&str, &[&str])] = &[
    (
        ".git-paw/skills",
        &[
            ".gitignore",
            "cli-setup",
            "coordination",
            "doc-auditor",
            "docs-fetch",
            "explorer",
            "orchestrator",
            "security-auditor",
            "spec-auditor",
        ],
    ),
    (
        ".git-paw/scripts",
        &[
            ".gitignore",
            "_paw_common.sh",
            "broker.sh",
            "docs-fetch.sh",
            "sweep.sh",
        ],
    ),
];
const FILES: &[&str] = &[
    ".git-paw/sessions",
    ".git-paw/AGENTS.local.md",
    ".git-paw/.sweep-progress",
    ".git-paw/.sweep-stuck-dedup",
    ".git-paw/.add-remove.lock",
];
/// The lines it added to `.gitignore`, but for the worktree folder's, which
/// is still in use.
const IGNORES: &[&str] = &[
    ".git-paw/logs/",
    ".git-paw/tmp/",
    ".git-paw/skills/",
    ".git-paw/scripts/",
    ".git-paw/sessions/",
    ".git-paw/session-summary.md",
    ".git-paw/session-learnings.md",
    ".git-paw/AGENTS.local.md",
    ".git-paw/.sweep-progress",
    ".git-paw/.sweep-stuck-dedup",
    ".git-paw/.add-remove.lock",
];
const SETUP_RECORD: &str = "git-paw/cli-setup.json";

/// This repository's session records: (file, session name, contents).
fn receipts(env: &Env) -> Vec<(PathBuf, String, serde_json::Value)> {
    let dir = env.places.v023_sessions.clone();
    let main = env.main.canonicalize().unwrap_or_else(|_| env.main.clone());
    let mut out = Vec::new();
    for f in env.files.list_dir(&dir) {
        if f.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let name = f.file_name().unwrap_or_default().to_string_lossy();
        let Some(v) = env
            .files
            .read_file(&dir, &name)
            .ok()
            .flatten()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        else {
            continue;
        };
        let text = |key: &str| v.get(key).and_then(|x| x.as_str()).map(str::to_string);
        let repo = text("repo_path").map(PathBuf::from);
        if repo.and_then(|r| r.canonicalize().ok()).as_ref() == Some(&main) {
            let session = text("session_name").unwrap_or_default();
            out.push((f, session, v));
        }
    }
    out
}

/// Whether any of its hook blocks is still in place: such a hook refuses
/// pushes and commits `land` and its agents make.
pub fn hooks(env: &Env) -> Result<Vec<PathBuf>> {
    let dir = env.git.common_dir()?.join("hooks");
    let mut out = Vec::new();
    for h in HOOKS {
        if env
            .files
            .read_file(&dir, h)
            .is_ok_and(|t| t.is_some_and(|t| t.contains(HOOK_START)))
        {
            out.push(dir.join(h));
        }
    }
    Ok(out)
}

/// The helper files in one checkout, untracked ones only.
fn helpers(env: &Env, checkout: &Path) -> Result<Vec<PathBuf>> {
    let mut out: Vec<PathBuf> = Vec::new();
    for (folder, names) in FOLDERS {
        out.extend(names.iter().map(|n| checkout.join(folder).join(n)));
    }
    out.extend(FILES.iter().map(|f| checkout.join(f)));
    out.retain(|p| env.files.exists(p));
    let mut untracked = Vec::new();
    for p in out {
        let rel = p.strip_prefix(checkout).unwrap_or(&p).to_string_lossy();
        // A branch can commit `.git-paw` as a link to a folder of the
        // person's, whose files git lists as untracked too.
        if env.files.within(checkout, &rel) && !env.git.tracks(checkout, &rel)? {
            untracked.push(p);
        }
    }
    Ok(untracked)
}

/// Whether a helper file's folder is still really in its checkout.
fn still_inside(env: &Env, helper: &Path) -> bool {
    let folder = helper.ancestors().find(|a| a.ends_with(".git-paw"));
    let checkout = folder.and_then(Path::parent);
    checkout.is_some_and(|c| {
        let rel = helper.strip_prefix(c).unwrap_or(helper);
        env.files.within(c, &rel.to_string_lossy())
    })
}

/// Its `.gitignore` lines that name nothing the person still has.
fn ignore_lines(env: &Env, gone: &[Leftover]) -> Result<Vec<String>> {
    let text = env
        .files
        .read_file(&env.main, ".gitignore")?
        .unwrap_or_default();
    let still_there = |rel: &str| {
        let path = env.main.join(rel.trim_end_matches('/'));
        if !env.files.exists(&path) {
            return false;
        }
        let under: Vec<PathBuf> = env.files.list_dir(&path);
        let goes = |p: &Path| gone.iter().any(|l| Path::new(&l.what) == p);
        !goes(&path) && (under.is_empty() || !under.iter().all(|p| goes(p)))
    };
    Ok(text
        .lines()
        .map(str::trim)
        .filter(|l| IGNORES.contains(l) && !still_there(l))
        .map(str::to_string)
        .collect())
}

/// `setup-cli`'s record, and the rules in it that are still in the files it
/// wrote.
fn setup_rules(env: &Env, common: &Path) -> Result<Vec<Leftover>> {
    let Some(text) = env.files.read_file(common, SETUP_RECORD)? else {
        return Ok(Vec::new());
    };
    let record: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
    let mut out = Vec::new();
    for e in record
        .get("entries")
        .and_then(|e| e.as_array())
        .into_iter()
        .flatten()
    {
        let text = |key: &str| e.get(key).and_then(|x| x.as_str()).unwrap_or_default();
        let (file, value) = (Path::new(text("file")), text("value"));
        let quoted = serde_json::to_string(value).unwrap_or_default();
        let there = env
            .files
            .read_file(
                file.parent().unwrap_or(Path::new("/")),
                &file.file_name().unwrap_or_default().to_string_lossy(),
            )
            .ok()
            .flatten()
            .is_some_and(|t| t.contains(&quoted) || t.lines().any(|l| l.trim() == value));
        if there {
            out.push(Leftover {
                kind: Kind::SetupRule,
                what: format!("{} `{value}` in {}", text("kind"), file.display()),
            });
        }
    }
    out.push(Leftover {
        kind: Kind::SetupRecord,
        what: common.join(SETUP_RECORD).display().to_string(),
    });
    Ok(out)
}

/// Everything v0.23.0 left in this repository and for it.
pub fn find(env: &Env) -> Result<Vec<Leftover>> {
    let mut out = Vec::new();
    let mut add = |kind: Kind, what: String| out.push(Leftover { kind, what });
    for (f, name, _) in receipts(env) {
        add(Kind::SessionRecord, f.display().to_string());
        if !name.is_empty() {
            add(Kind::TmuxSession, name);
        }
    }
    for h in hooks(env)? {
        add(Kind::Hook, h.display().to_string());
    }
    for w in env.git.worktrees()?.iter().filter(|w| !w.prunable) {
        if let Ok(dir) = env.git.git_dir(&w.path) {
            for m in MARKERS.iter().map(|m| dir.join(m)) {
                if env.files.exists(&m) {
                    add(Kind::Marker, m.display().to_string());
                }
            }
        }
        for h in helpers(env, &w.path)? {
            add(Kind::Helper, h.display().to_string());
        }
    }
    if env
        .files
        .read_file(&env.main, "AGENTS.md")?
        .is_some_and(|t| SECTIONS.iter().any(|(s, _)| t.contains(s)))
    {
        add(
            Kind::AgentsSection,
            env.main.join("AGENTS.md").display().to_string(),
        );
    }
    let lines = ignore_lines(env, &out)?;
    out.extend(lines.into_iter().map(|what| Leftover {
        kind: Kind::IgnoreLine,
        what,
    }));
    out.extend(setup_rules(env, &env.git.common_dir()?)?);
    let old = &env.places.v023_config;
    if *old != env.places.user_file() && env.files.exists(old) {
        out.push(Leftover {
            kind: Kind::UserConfig,
            what: old.display().to_string(),
        });
    }
    Ok(out)
}

fn strip_block(text: &str, start: &str, end: &str) -> String {
    let mut out = text.to_string();
    while let Some(s) = out.find(start) {
        let Some(e) = out[s..].find(end).map(|e| s + e + end.len()) else {
            break;
        };
        let e = if out[e..].starts_with('\n') { e + 1 } else { e };
        out.replace_range(s..e, "");
    }
    out
}

/// The id v0.23.0 gave a branch's hooks as `{worktree_id}`, whatever folder
/// its worktree was in.
fn v023_id(branch: &str) -> String {
    branch
        .replace('/', "-")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        .collect()
}

/// Saves each session's worktrees in `v023-sessions.json`, records the ones
/// still there as git-paw's own, so `clean` removes them with their hooks and
/// their port slots stay taken, and drops the session records.
fn take_over_sessions(env: &Env) -> Result<Vec<String>> {
    let records = receipts(env);
    if records.is_empty() {
        return Ok(Vec::new());
    }
    let mut kept: Vec<serde_json::Value> =
        read::<serde_json::Value>(&*env.store, "v023-sessions.json")?
            .and_then(|v| v.get("sessions").and_then(|s| s.as_array()).cloned())
            .unwrap_or_default();
    let mut said = Vec::new();
    for (_, name, v) in &records {
        for w in v
            .get("worktrees")
            .and_then(|w| w.as_array())
            .into_iter()
            .flatten()
        {
            let text = |key: &str| w.get(key).and_then(|x| x.as_str()).unwrap_or_default();
            let (branch, path) = (text("branch"), text("worktree_path"));
            let id = text("cli_session_id");
            kept.push(serde_json::json!({
                "session": name,
                "branch": branch,
                "path": path,
                "cli": text("cli"),
                "cli_session_id": w.get("cli_session_id"),
            }));
            said.push(format!(
                "{branch} in {path} ran {}{}",
                text("cli"),
                if id.is_empty() {
                    String::new()
                } else {
                    format!(", session id {id}")
                }
            ));
            let at = Path::new(path);
            if !env.files.exists(at) {
                continue;
            }
            let rec = WorktreeRec {
                id: v023_id(branch),
                path: path.to_string(),
                branch: branch.to_string(),
                purpose: "provision".into(),
                made_worktree: true,
                made_branch: w.get("branch_created").and_then(serde_json::Value::as_bool)
                    == Some(true),
                slot: w
                    .get("runtime_slot")
                    .and_then(serde_json::Value::as_u64)
                    .and_then(|s| u32::try_from(s).ok()),
                at: env.clock.now(),
                ..WorktreeRec::default()
            };
            Worktrees::update(&*env.store, |all| {
                if !all.list.iter().any(|r| r.path == rec.path) {
                    all.list.push(rec);
                }
                Ok(())
            })?;
        }
    }
    write(
        &*env.store,
        "v023-sessions.json",
        &serde_json::json!({ "sessions": kept }),
    )?;
    for (f, _, _) in &records {
        env.files.remove_path(f)?;
        env.files.remove_path(&f.with_extension("authority"))?;
    }
    said.push(format!(
        "saved these in {}; the worktrees and branches stay, now recorded as git-paw's own",
        env.store.root().join("v023-sessions.json").display()
    ));
    Ok(said)
}

/// Clears what `found` lists, and says what it did. Edits to tracked files
/// wait while `deferred`: the team still runs v0.23.0.
pub fn clear(env: &Env, found: &[Leftover], deferred: bool) -> Result<Vec<String>> {
    let mut said = take_over_sessions(env)?;
    for l in found {
        let path = Path::new(&l.what);
        // Looked at again right before it goes: agents may be at work in
        // these worktrees.
        if l.kind == Kind::Helper && !still_inside(env, path) {
            continue;
        }
        match l.kind {
            Kind::Hook => {
                let dir = path.parent().unwrap_or(Path::new("/"));
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                let text = env.files.read_file(dir, &name)?.unwrap_or_default();
                let left = strip_block(&text, HOOK_START, HOOK_END);
                if left.trim().is_empty() || left.trim() == "#!/bin/sh" {
                    env.files.remove_path(path)?;
                } else {
                    env.files.write_file(dir, &name, &left)?;
                }
                said.push(format!("removed git-paw's block from {}", l.what));
            }
            Kind::Marker | Kind::Helper | Kind::SetupRecord => {
                env.files.remove_path(path)?;
                if let Some(dir) = path.parent()
                    && FOLDERS.iter().any(|(f, _)| dir.ends_with(f))
                    && env.files.list_dir(dir).is_empty()
                {
                    env.files.remove_path(dir)?;
                }
                said.push(format!("removed {}", l.what));
            }
            _ => {}
        }
    }
    let mut commit = Vec::new();
    if !deferred && found.iter().any(|l| l.kind == Kind::AgentsSection) {
        let mut text = env
            .files
            .read_file(&env.main, "AGENTS.md")?
            .unwrap_or_default();
        for (s, e) in SECTIONS {
            text = strip_block(&text, s, e);
        }
        env.files.write_file(&env.main, "AGENTS.md", &text)?;
        said.push("removed v0.23.0's sections from AGENTS.md".into());
        commit.push("AGENTS.md");
    }
    let lines = ignore_lines(env, &[])?;
    if !deferred && !lines.is_empty() {
        let text = env
            .files
            .read_file(&env.main, ".gitignore")?
            .unwrap_or_default();
        let mut left: String = String::new();
        for l in text
            .lines()
            .filter(|l| !lines.iter().any(|x| x == l.trim()))
        {
            left.push_str(l);
            left.push('\n');
        }
        env.files.write_file(&env.main, ".gitignore", &left)?;
        said.push(format!("removed {} from .gitignore", lines.join(", ")));
        commit.push(".gitignore");
    }
    if !commit.is_empty() {
        said.push(format!(
            "commit what changed: git add {} && git commit -m \"chore: remove what git-paw v0.23.0 added\"",
            commit.join(" ")
        ));
    }
    Ok(said)
}

#[cfg(test)]
mod tests {
    use super::{Kind, clear, find};
    use crate::app::Env;
    use crate::app::records::Worktrees;
    use crate::testing::{Fakes, GATED, Repo};

    const AGENTS: &str =
        "# Mine\n<!-- git-paw:start v0.23.0 -->\ntheirs\n<!-- git-paw:end -->\nkept\n";

    /// A repository v0.23.0 ran in, with one session worktree on `feat/a`.
    fn left_by_v023(config: &str) -> (Repo, std::path::PathBuf) {
        let r = Repo::new();
        r.write("AGENTS.md", AGENTS);
        r.write(
            ".gitignore",
            "target/\n.git-paw/logs/\n.git-paw/scripts/\n.git-paw/skills/\n.git-paw/worktrees/\n",
        );
        r.config(config);
        r.git(&["branch", "feat/a"]);
        let wt = r.dir.join(".git-paw/worktrees/feat-a");
        r.git(&["worktree", "add", "-q", wt.to_str().unwrap(), "feat/a"]);
        let git_dir = r.git_in(&wt, &["rev-parse", "--absolute-git-dir"]);
        for m in ["paw-agent-id", "paw-frozen", "paw-verified"] {
            std::fs::write(format!("{git_dir}/{m}"), "x").unwrap();
        }
        r.write(".git-paw/scripts/sweep.sh", "x");
        r.write(".git-paw/skills/explorer/SKILL.md", "x");
        r.write(".git-paw/skills/my-own/SKILL.md", "mine");
        r.write(".git-paw/logs/a.cast", "a log");
        r.write(".git-paw/session-learnings.md", "learned");
        (r, wt)
    }

    /// The session record v0.23.0 kept for it.
    fn session(env: &Env, r: &Repo, wt: &std::path::Path) -> std::path::PathBuf {
        let rec = serde_json::json!({
            "session_name": "paw-repo",
            "repo_path": r.dir,
            "worktrees": [{
                "branch": "feat/a", "worktree_path": wt, "cli": "claude",
                "cli_session_id": "abc-123", "branch_created": true, "runtime_slot": 3,
            }],
        });
        let dir = &env.places.v023_sessions;
        std::fs::create_dir_all(dir).unwrap();
        let f = dir.join("paw-repo.json");
        std::fs::write(&f, rec.to_string()).unwrap();
        f
    }

    fn kinds(env: &Env) -> Vec<Kind> {
        let mut k: Vec<Kind> = find(env).unwrap().iter().map(|l| l.kind).collect();
        k.dedup();
        k
    }

    #[test]
    fn its_own_files_go_and_the_persons_stay() {
        let (r, wt) = left_by_v023(GATED);
        let f = Fakes::default();
        let env = r.env(&f);
        let said = clear(&env, &find(&env).unwrap(), false).unwrap().join("\n");
        assert_eq!(kinds(&env), []);
        assert_eq!(
            std::fs::read_to_string(r.dir.join("AGENTS.md")).unwrap(),
            "# Mine\nkept\n"
        );
        for kept in [
            ".git-paw/skills/my-own/SKILL.md",
            ".git-paw/logs/a.cast",
            ".git-paw/session-learnings.md",
        ] {
            assert!(r.dir.join(kept).exists(), "{kept}");
        }
        assert!(!r.dir.join(".git-paw/scripts").exists());
        assert!(!r.dir.join(".git-paw/skills/explorer").exists());
        // The lines that still hide something the person has stay with it.
        assert_eq!(
            std::fs::read_to_string(r.dir.join(".gitignore")).unwrap(),
            "target/\n.git-paw/logs/\n.git-paw/skills/\n.git-paw/worktrees/\n"
        );
        assert!(said.contains("git add AGENTS.md .gitignore"), "{said}");
        assert!(wt.exists());
    }

    #[test]
    fn tracked_files_wait_until_the_repository_has_a_version_3_config() {
        let (r, _wt) = left_by_v023("version = 2\n");
        let f = Fakes::default();
        let env = r.env(&f);
        assert!(env.loaded.old_version);
        clear(&env, &find(&env).unwrap(), true).unwrap();
        assert_eq!(kinds(&env), [Kind::AgentsSection, Kind::IgnoreLine]);
        assert_eq!(r.git(&["status", "--porcelain", "-uno"]), "");
    }

    #[test]
    fn a_session_worktree_becomes_git_paws_own_with_its_slot() {
        let (r, wt) = left_by_v023(GATED);
        let f = Fakes::default();
        let env = r.env(&f);
        let file = session(&env, &r, &wt);
        assert!(kinds(&env).contains(&Kind::TmuxSession));
        let said = clear(&env, &find(&env).unwrap(), false).unwrap().join("\n");
        assert!(said.contains("session id abc-123"), "{said}");
        assert!(!file.exists());
        let all = Worktrees::load(&*env.store).unwrap();
        let rec = all.for_branch("feat/a").unwrap();
        assert!(rec.made_worktree && rec.made_branch);
        assert_eq!(rec.slot, Some(3));
        let kept = env.store.read("v023-sessions.json").unwrap().unwrap();
        assert!(kept.contains("abc-123"), "{kept}");
    }

    #[test]
    fn the_rules_setup_cli_wrote_are_named_and_left() {
        let (r, _wt) = left_by_v023(GATED);
        let settings = r.dir.join(".claude/settings.local.json");
        r.write(
            ".claude/settings.local.json",
            r#"{"permissions":{"allow":["Bash(git paw:*)"]}}"#,
        );
        let entry = |value: &str| serde_json::json!({ "cli": "claude", "item": "x", "file": settings, "kind": "allow", "value": value });
        r.write(
            ".git/git-paw/cli-setup.json",
            &serde_json::json!({
                "schema_version": 1,
                "entries": [entry("Bash(git paw:*)"), entry("Bash(gone:*)")],
            })
            .to_string(),
        );
        let f = Fakes::default();
        let env = r.env(&f);
        let found = find(&env).unwrap();
        let rules: Vec<_> = found.iter().filter(|l| l.kind == Kind::SetupRule).collect();
        assert_eq!(rules.len(), 1, "only what is still there: {rules:?}");
        assert!(rules[0].what.contains("Bash(git paw:*)"));
        clear(&env, &found, false).unwrap();
        assert!(
            std::fs::read_to_string(&settings)
                .unwrap()
                .contains("Bash(git paw:*)")
        );
        assert_eq!(kinds(&env), []);
    }

    #[test]
    fn a_worktree_beside_the_repository_keeps_the_id_v023_gave_its_hooks() {
        let (r, _wt) = left_by_v023(GATED);
        r.git(&["branch", "feat/b"]);
        let wt = r.tmp.path().join("repo-feat-b");
        r.git(&["worktree", "add", "-q", wt.to_str().unwrap(), "feat/b"]);
        let f = Fakes::default();
        let env = r.env(&f);
        let file = session(&env, &r, &wt);
        let text = std::fs::read_to_string(&file).unwrap();
        std::fs::write(&file, text.replace("feat/a", "feat/b")).unwrap();
        clear(&env, &find(&env).unwrap(), false).unwrap();
        let all = Worktrees::load(&*env.store).unwrap();
        assert_eq!(all.for_branch("feat/b").unwrap().id, "feat-b");
    }

    #[test]
    fn a_user_config_where_v023_kept_it_is_found() {
        let (r, _wt) = left_by_v023(GATED);
        let f = Fakes::default();
        let old = r.env(&f).places.v023_config;
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::write(&old, "x = 1\n").unwrap();
        assert!(kinds(&r.env(&f)).contains(&Kind::UserConfig));
    }

    #[test]
    fn a_folder_that_links_out_of_the_repository_is_never_cleared() {
        for linked in [".git-paw", ".git-paw/scripts", ".git-paw/skills"] {
            let r = Repo::new();
            let theirs = r.tmp.path().join("theirs");
            let inner = linked.strip_prefix(".git-paw").unwrap();
            let has = |rel: &str| {
                let rel = format!(".git-paw/{rel}");
                rel.strip_prefix(linked).map(|p| theirs.join(&p[1..]))
            };
            let files: Vec<_> = ["scripts/sweep.sh", "skills/explorer/SKILL.md", "logs/a"]
                .iter()
                .filter_map(|p| has(p))
                .collect();
            assert!(!files.is_empty());
            for p in &files {
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(p, "x").unwrap();
            }
            if !inner.is_empty() {
                std::fs::create_dir_all(r.dir.join(".git-paw")).unwrap();
            }
            std::os::unix::fs::symlink(&theirs, r.dir.join(linked)).unwrap();
            let f = Fakes::default();
            let env = r.env(&f);
            let found = find(&env).unwrap();
            assert!(
                found.iter().all(|l| l.kind != Kind::Helper),
                "{linked}: {found:?}"
            );
            clear(&env, &found, false).unwrap();
            for p in &files {
                assert!(p.exists(), "{linked}: {}", p.display());
            }
        }
    }
}
