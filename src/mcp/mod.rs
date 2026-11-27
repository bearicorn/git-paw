//! Read-only Model Context Protocol (MCP) server for `git paw mcp`.
//!
//! Exposes this repository's deterministic read-only state — coordination
//! intents/conflicts, governance docs, specs and tasks, session status and
//! learnings, agent skills, and git context — over the standard MCP protocol
//! on stdio, so any MCP-aware client (Claude Desktop, Cursor, `ChatGPT`
//! Desktop, Windsurf, VS Code MCP) can query it.
//!
//! # Module layout & dependency rule (design D2)
//!
//! ```text
//! mcp/
//! ├── mod.rs     entry: cmd_mcp(), RepoContext + repo resolution
//! ├── server.rs  stdio transport setup, tool registry wiring, lifecycle
//! ├── tools/     MCP tool definitions (one file per category)
//! └── query/     data-layer reads (no MCP types here)
//! ```
//!
//! The dependency direction is strict and one-way:
//!
//! - `query` knows **nothing** about MCP — it returns plain Rust / serde
//!   types built from broker HTTP state, files on disk, and git output.
//! - `tools` knows about MCP **and** `query`, but not about `server`.
//! - `server` only wires `tools` onto a transport.
//!
//! This keeps the future v2.0.0 HTTP transport additive: drop in a new
//! `server.rs` variant and reuse `tools` + `query` unchanged.
//!
//! # Guardrails
//!
//! - **No agent CLI is ever spawned** as an inference backend. Every tool
//!   result is derived from deterministic data sources only.
//! - **stdout is reserved** for JSON-RPC frames. All logging goes to stderr
//!   (see [`crate::mcp::server`]); there are no `print!`/`println!` calls in
//!   this module tree (enforced by a unit test in this file).

pub mod logging;
pub mod query;
pub mod repo_write;
pub mod server;
pub mod tools;

use std::path::{Path, PathBuf};

use crate::error::PawError;
use crate::session::{self, Session, SessionStatus};

/// Resolved context for a single `git paw mcp` invocation, constructed once
/// at startup and shared (read-only) by every tool.
#[derive(Debug, Clone, Default)]
pub struct RepoContext {
    /// Absolute repository root (a worktree root resolves to its own root,
    /// not the main repository — see [`resolve_repo`]).
    pub root: PathBuf,
    /// `<root>/.git-paw/` when it exists, else `None` (cold / pure-manual
    /// repo).
    pub git_paw_dir: Option<PathBuf>,
    /// Broker base URL (`http://host:port`) derived from the active session
    /// receipt, or `None` when no session is active. Liveness is **not**
    /// probed here — query helpers attempt the HTTP call and degrade to
    /// empty results on failure.
    pub broker_url: Option<String>,
    /// Effective server identity advertised in the `initialize` handshake's
    /// `serverInfo.name`. Resolved once at construction from the loaded
    /// config's `[mcp].name` (defaulting to `"git-paw"`) so the server handler
    /// never re-loads config per `get_info()` call.
    pub server_name: String,
    /// Whether the server runs in the repository's main working tree (a root
    /// session) rather than a linked worktree, as git reports it. Only a root
    /// session is offered the lifecycle and verdict tools.
    pub is_main_worktree: bool,
    /// The repository's `[mcp] allow_repo_writes` consent, resolved once at
    /// startup from the repository's own config (a user-level value never
    /// applies). Together with [`Self::is_main_worktree`] it decides, through
    /// [`repo_write::repo_write_access`], whether the repository-write tools
    /// exist for this session.
    pub allow_repo_writes: bool,
    /// The session's broker authority credential — loaded only for a root
    /// session, never for a worktree server, although that server resolves
    /// the owning repository's session too.
    pub authority: Option<SessionAuthority>,
}

/// A session's broker authority credential, as the root session's verdict
/// tools present it in the `X-Paw-Authority` header.
///
/// Its `Debug` output is redacted, so a logged [`RepoContext`] never carries
/// the credential.
#[derive(Clone, PartialEq, Eq)]
pub struct SessionAuthority(String);

impl SessionAuthority {
    /// Wraps a credential read from the session receipt.
    #[must_use]
    pub fn new(value: String) -> Self {
        Self(value)
    }

    /// The credential, for the request header only.
    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for SessionAuthority {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SessionAuthority(<redacted>)")
    }
}

impl RepoContext {
    /// Builds a [`RepoContext`] from a resolved repository root.
    ///
    /// Reads the active session receipt (if any) to populate
    /// [`RepoContext::broker_url`]; a missing or stopped session simply
    /// leaves it `None`. The receipt is looked up with
    /// [`session::find_session_for_repo_or_owner`], because an agent's CLI
    /// spawns `git paw mcp` with the agent's WORKTREE as its working
    /// directory and no `--repo` — and a worktree root never equals the
    /// repository root. This widening is confined to the MCP server's
    /// read-only session view; mutating commands keep the exact match.
    /// Resolves the advertised server identity from the
    /// merged config's `[mcp].name`, defaulting to `"git-paw"` when unset (or
    /// when the config cannot be loaded), and the `[mcp] allow_repo_writes`
    /// consent, `false` when the config cannot be loaded.
    ///
    /// Decides once whether `root` is the repository's main working tree,
    /// through the same [`RepoLayout::is_linked_worktree`] check `git paw
    /// setup-cli` and `git paw __authority` make (the checkout's git
    /// directory versus the common one, correct under `--separate-git-dir`).
    /// A check that cannot run counts as a linked worktree, so a failure
    /// never grants the root-only tools. The authority credential is loaded
    /// for the main working tree only. A server whose environment carries
    /// `GIT_PAW_DELEGATE` (inside a delegate run) is never a root session,
    /// whatever `root` resolves to.
    ///
    /// [`RepoLayout::is_linked_worktree`]: crate::cli_setup::shell::RepoLayout::is_linked_worktree
    #[must_use]
    pub fn for_root(root: PathBuf) -> Self {
        let git_paw_dir = {
            let candidate = root.join(".git-paw");
            candidate.is_dir().then_some(candidate)
        };
        let broker_url = session::find_session_for_repo_or_owner(&root)
            .ok()
            .flatten()
            .as_ref()
            .and_then(broker_url_from_session);
        // The MCP server's stdout is the protocol: config warnings are dropped.
        let config = crate::config::load_config(&root, None)
            .ok()
            .map(crate::config::Loaded::discard_warnings);
        let server_name = config.as_ref().map_or_else(
            || "git-paw".to_string(),
            crate::config::PawConfig::mcp_server_name,
        );
        let allow_repo_writes = config.is_some_and(|cfg| cfg.mcp.allow_repo_writes);
        // A server started inside a delegate run is never a root session: no
        // credential, no lifecycle, verdict or repository-write tools.
        let is_main_worktree =
            crate::delegate::current_delegate_run().is_none() && is_main_working_tree(&root);
        let authority = if is_main_worktree {
            session::authority_for_repo(&root)
                .ok()
                .flatten()
                .map(SessionAuthority::new)
        } else {
            None
        };
        Self {
            root,
            git_paw_dir,
            broker_url,
            server_name,
            is_main_worktree,
            allow_repo_writes,
            authority,
        }
    }
}

/// Whether `root` is the repository's main working tree rather than a linked
/// worktree. A check that cannot run answers `false`.
///
/// git runs with its repository-location variables removed, so the answer is
/// about `root` and not about a repository an inherited environment points
/// at.
fn is_main_working_tree(root: &Path) -> bool {
    crate::cli_setup::shell::resolve_layout(&LocationNeutralGit, root)
        .is_ok_and(|layout| !layout.is_linked_worktree())
}

/// git's repository-location environment variables. Inherited — from a client
/// that exported them, or a server spawned from inside a git command — they
/// make `git -C <root>` describe that repository instead of `<root>`, which
/// would let a linked worktree read as the main working tree.
const GIT_LOCATION_ENV: [&str; 3] = ["GIT_DIR", "GIT_WORK_TREE", "GIT_COMMON_DIR"];

/// Runs commands with [`GIT_LOCATION_ENV`] removed from the child's
/// environment, for the root-session check.
struct LocationNeutralGit;

impl LocationNeutralGit {
    fn command(program: &str, args: &[&str]) -> std::process::Command {
        let mut command = std::process::Command::new(program);
        command.args(args);
        for var in GIT_LOCATION_ENV {
            command.env_remove(var);
        }
        command
    }
}

impl crate::command_runner::CommandRunner for LocationNeutralGit {
    fn run(
        &self,
        program: &str,
        args: &[&str],
    ) -> std::io::Result<crate::command_runner::CommandOutput> {
        self.run_with_env(program, args, &[])
    }

    fn run_with_env(
        &self,
        program: &str,
        args: &[&str],
        env: &[(&str, &str)],
    ) -> std::io::Result<crate::command_runner::CommandOutput> {
        let output = Self::command(program, args)
            .envs(env.iter().copied())
            .output()?;
        Ok(crate::command_runner::CommandOutput {
            success: output.status.success(),
            code: output.status.code(),
            stdout: output.stdout,
            stderr: output.stderr,
            ..Default::default()
        })
    }

    fn run_inheriting_stdio(
        &self,
        program: &str,
        args: &[&str],
    ) -> std::io::Result<crate::command_runner::CommandStatus> {
        let status = Self::command(program, args).status()?;
        Ok(crate::command_runner::CommandStatus {
            success: status.success(),
            code: status.code(),
            ..Default::default()
        })
    }
}

/// Derives the broker base URL from a session receipt, or `None` when the
/// session carries no broker port (broker disabled, or session not active).
pub(crate) fn broker_url_from_session(session: &Session) -> Option<String> {
    // A stopped session's broker is gone; a paused session has stopped its
    // broker too. Only an active session can have a reachable broker.
    if session.status != SessionStatus::Active {
        return None;
    }
    let port = session.broker_port?;
    let bind = session
        .broker_bind
        .as_deref()
        .filter(|b| !b.is_empty())
        .unwrap_or("127.0.0.1");
    // An unspecified bind is not a connectable address from a client.
    Some(format!(
        "http://{}:{port}",
        crate::config::client_host(bind)
    ))
}

/// Resolves the target repository root per design D3.
///
/// Precedence:
/// 1. `--repo <path>` if provided — canonicalized, then required to be a git
///    repository (errors clearly with the path otherwise).
/// 2. Otherwise the nearest ancestor of the current directory containing a
///    `.git` entry. Worktrees resolve to their **own** root (git
///    `rev-parse --show-toplevel` returns the worktree root).
///
/// Returns a clear, human-readable [`PawError::McpError`] when no repository
/// can be resolved — the server never silently serves nothing.
pub fn resolve_repo(repo_flag: Option<&Path>) -> Result<PathBuf, PawError> {
    if let Some(flag) = repo_flag {
        let canonical = flag.canonicalize().map_err(|e| {
            PawError::McpError(format!(
                "--repo path {} could not be opened: {e}. Pass an existing repository path.",
                flag.display()
            ))
        })?;
        crate::git::validate_repo(&canonical).map_err(|_| {
            PawError::McpError(format!(
                "--repo path {} is not a git repository. Point --repo at a directory inside a git repo.",
                canonical.display()
            ))
        })
    } else {
        let cwd = std::env::current_dir()
            .map_err(|e| PawError::McpError(format!("cannot read current directory: {e}")))?;
        crate::git::validate_repo(&cwd).map_err(|_| {
            PawError::McpError(
                "no git repository found in the current directory or any parent. \
                 Run `git paw mcp` from inside a git repository, or pass \
                 `--repo <path>` (required for clients like Claude Desktop that \
                 spawn from a fixed directory)."
                    .to_string(),
            )
        })
    }
}

/// Entry point for the `git paw mcp` subcommand.
///
/// Resolves the repository, builds the [`RepoContext`], initializes stderr
/// logging, and runs the stdio MCP server until the client closes stdin.
pub fn cmd_mcp(repo_flag: Option<&Path>, log_file: Option<&Path>) -> Result<(), PawError> {
    let root = resolve_repo(repo_flag)?;
    let context = RepoContext::for_root(root);
    server::run(context, log_file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    /// Initializes a throwaway git repo at `dir`.
    fn git_init(dir: &Path) {
        for args in [
            vec!["init", "-q"],
            vec!["config", "user.email", "t@example.com"],
            vec!["config", "user.name", "Test"],
        ] {
            let ok = Command::new("git")
                .current_dir(dir)
                .args(&args)
                .status()
                .expect("git runs")
                .success();
            assert!(ok, "git {args:?} failed");
        }
    }

    #[test]
    fn resolve_repo_with_valid_repo_path_returns_root() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("proj");
        std::fs::create_dir(&repo).unwrap();
        git_init(&repo);

        let resolved = resolve_repo(Some(&repo)).expect("valid repo resolves");
        assert_eq!(
            resolved.canonicalize().unwrap(),
            repo.canonicalize().unwrap()
        );
    }

    #[test]
    fn resolve_repo_with_non_git_path_errors_with_path() {
        let tmp = tempfile::tempdir().unwrap();
        let not_repo = tmp.path().join("plain");
        std::fs::create_dir(&not_repo).unwrap();

        let err = resolve_repo(Some(&not_repo)).expect_err("non-git path must error");
        let msg = err.to_string();
        assert!(msg.contains("not a git repository"), "got: {msg}");
    }

    #[test]
    fn resolve_repo_with_nonexistent_path_errors() {
        let err = resolve_repo(Some(Path::new("/no/such/path/at/all")))
            .expect_err("nonexistent path must error");
        assert!(
            err.to_string().contains("could not be opened"),
            "got: {err}"
        );
    }

    #[test]
    fn resolve_repo_from_subdir_finds_enclosing_repo() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("proj");
        std::fs::create_dir(&repo).unwrap();
        git_init(&repo);
        let sub = repo.join("a").join("b");
        std::fs::create_dir_all(&sub).unwrap();

        // resolve_repo(Some(subdir)) exercises the same validate_repo path the
        // CWD branch uses, without mutating the process-wide current dir.
        let resolved = resolve_repo(Some(&sub)).expect("subdir resolves to enclosing repo");
        assert_eq!(
            resolved.canonicalize().unwrap(),
            repo.canonicalize().unwrap()
        );
    }

    #[test]
    fn resolve_repo_worktree_resolves_to_worktree_root() {
        let tmp = tempfile::tempdir().unwrap();
        let main = tmp.path().join("main");
        std::fs::create_dir(&main).unwrap();
        git_init(&main);
        // Need a commit before adding a worktree.
        std::fs::write(main.join("README.md"), "hi").unwrap();
        for args in [vec!["add", "."], vec!["commit", "-q", "-m", "init"]] {
            assert!(
                Command::new("git")
                    .current_dir(&main)
                    .args(&args)
                    .status()
                    .unwrap()
                    .success()
            );
        }
        let wt = tmp.path().join("wt");
        assert!(
            Command::new("git")
                .current_dir(&main)
                .args([
                    "worktree",
                    "add",
                    "-q",
                    wt.to_str().unwrap(),
                    "-b",
                    "feat/x"
                ])
                .status()
                .unwrap()
                .success(),
            "worktree add failed"
        );

        let resolved = resolve_repo(Some(&wt)).expect("worktree resolves");
        assert_eq!(
            resolved.canonicalize().unwrap(),
            wt.canonicalize().unwrap(),
            "worktree must resolve to its own root, not the main repo"
        );
    }

    #[test]
    fn for_root_without_git_paw_dir_yields_none() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("proj");
        std::fs::create_dir(&repo).unwrap();
        git_init(&repo);

        let ctx = RepoContext::for_root(repo.canonicalize().unwrap());
        assert!(ctx.git_paw_dir.is_none());
        assert!(ctx.broker_url.is_none());
    }

    #[test]
    fn for_root_with_git_paw_dir_is_some() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("proj");
        std::fs::create_dir(&repo).unwrap();
        git_init(&repo);
        std::fs::create_dir(repo.join(".git-paw")).unwrap();

        let ctx = RepoContext::for_root(repo.canonicalize().unwrap());
        assert!(ctx.git_paw_dir.is_some());
    }

    /// A repository at `<tmp>/main` with one commit and a linked worktree at
    /// `<tmp>/wt` on `feat/x`.
    fn repo_with_worktree(tmp: &Path) -> (PathBuf, PathBuf) {
        let main = tmp.join("main");
        std::fs::create_dir(&main).unwrap();
        git_init(&main);
        for args in [
            vec!["commit", "--allow-empty", "-q", "-m", "init"],
            vec!["worktree", "add", "-q", "-b", "feat/x", "../wt"],
        ] {
            assert!(
                Command::new("git")
                    .current_dir(&main)
                    .args(&args)
                    .status()
                    .unwrap()
                    .success(),
                "git {args:?} failed"
            );
        }
        (
            main.canonicalize().unwrap(),
            tmp.join("wt").canonicalize().unwrap(),
        )
    }

    // mcp-server "Root-session detection": the main working tree is a root
    // session; a `git worktree add` worktree is not, and holds no credential.
    #[test]
    fn root_detection_tells_the_main_working_tree_from_a_linked_worktree() {
        let tmp = tempfile::tempdir().unwrap();
        let (main, wt) = repo_with_worktree(tmp.path());

        assert!(RepoContext::for_root(main).is_main_worktree);
        let worktree = RepoContext::for_root(wt);
        assert!(!worktree.is_main_worktree);
        assert!(worktree.authority.is_none());
    }

    // mcp-server "A separate-git-dir main checkout is a root session".
    #[test]
    fn a_separate_git_dir_main_checkout_is_a_root_session() {
        let tmp = tempfile::tempdir().unwrap();
        let checkout = tmp.path().join("checkout");
        let git_dir = tmp.path().join("store.git");
        assert!(
            Command::new("git")
                .args([
                    "init",
                    "-q",
                    "--separate-git-dir",
                    git_dir.to_str().unwrap(),
                    checkout.to_str().unwrap(),
                ])
                .status()
                .unwrap()
                .success()
        );
        assert!(checkout.join(".git").is_file(), "`.git` is a pointer file");
        assert!(RepoContext::for_root(checkout.canonicalize().unwrap()).is_main_worktree);
    }

    // A directory git cannot resolve never counts as a root session.
    #[test]
    fn root_detection_fails_closed_outside_a_repository() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(!RepoContext::for_root(tmp.path().to_path_buf()).is_main_worktree);
    }

    // The credential never appears in a logged context.
    #[test]
    fn the_authority_credential_is_redacted_from_debug_output() {
        let secret = "s3cr3t-credential-value";
        let ctx = RepoContext {
            root: PathBuf::from("/tmp"),
            git_paw_dir: None,
            broker_url: None,
            server_name: "git-paw".to_string(),
            is_main_worktree: true,
            allow_repo_writes: false,
            authority: Some(SessionAuthority::new(secret.to_string())),
        };
        let shown = format!("{ctx:?}");
        assert!(!shown.contains(secret), "got: {shown}");
        assert!(shown.contains("redacted"), "got: {shown}");
    }

    /// Lint (design risk: stdout pollution kills the MCP protocol): assert no
    /// `print!`/`println!` invocations exist anywhere under `src/mcp/`. Only
    /// `eprint!`/`eprintln!`/`tracing` (all stderr) are permitted.
    #[test]
    fn no_stdout_macros_under_src_mcp() {
        let mcp_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src")
            .join("mcp");
        let mut offenders = Vec::new();
        visit_rs_files(&mcp_dir, &mut |path, contents| {
            for (lineno, line) in contents.lines().enumerate() {
                // Skip comment lines (the doc-comment naming the macros).
                let trimmed = line.trim_start();
                if trimmed.starts_with("//") || trimmed.starts_with('*') {
                    continue;
                }
                // Flag genuine macro *calls* (`println!(`), not the literal text
                // appearing inside a string (e.g. this detector itself, where it
                // is preceded by a `"`).
                if is_macro_call(line, "println!(") || is_macro_call(line, "print!(") {
                    offenders.push(format!("{}:{}", path.display(), lineno + 1));
                }
            }
        });
        assert!(
            offenders.is_empty(),
            "stdout macros found under src/mcp/ (stdout is reserved for JSON-RPC): {offenders:?}"
        );
    }

    /// Returns true if `needle` (a macro-call prefix like `println!(`) appears
    /// in `line` as a real invocation — i.e. not immediately preceded by a `"`
    /// (which would mean it is inside a string literal, like in this detector).
    fn is_macro_call(line: &str, needle: &str) -> bool {
        let mut from = 0;
        while let Some(rel) = line[from..].find(needle) {
            let idx = from + rel;
            let prev = line[..idx].chars().next_back();
            if prev != Some('"') {
                return true;
            }
            from = idx + needle.len();
        }
        false
    }

    fn visit_rs_files(dir: &Path, f: &mut impl FnMut(&Path, &str)) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                visit_rs_files(&path, f);
            } else if path.extension().is_some_and(|e| e == "rs")
                && let Ok(contents) = std::fs::read_to_string(&path)
            {
                f(&path, &contents);
            }
        }
    }
}

#[cfg(test)]
mod broker_url_from_session_tests {
    use super::broker_url_from_session;
    use crate::session::{Session, SessionMode, SessionStatus};

    fn active(bind: &str) -> Session {
        Session {
            session_name: crate::domain::SessionName::from_recorded("paw-x".to_string()),
            repo_path: std::path::PathBuf::from("/r"),
            project_name: "x".to_string(),
            created_at: std::time::SystemTime::UNIX_EPOCH,
            status: SessionStatus::Active,
            worktrees: Vec::new(),
            broker_port: Some(9300),
            broker_bind: Some(bind.to_string()),
            broker_log_path: None,
            mode: SessionMode::Bare,
            dashboard_pane: None,
            layout: None,
            broker_authority: None,
            grid: None,
            orchestrator_invocations: Vec::new(),
            ..crate::session::test_support::session()
        }
    }

    /// Unspecified and empty binds are addressed on loopback, IPv6 bracketed.
    #[test]
    fn unspecified_binds_map_to_a_connectable_loopback_url() {
        for (bind, url) in [
            ("0.0.0.0", "http://127.0.0.1:9300"),
            ("::", "http://[::1]:9300"),
            ("", "http://127.0.0.1:9300"),
            ("127.0.0.1", "http://127.0.0.1:9300"),
        ] {
            assert_eq!(
                broker_url_from_session(&active(bind)).as_deref(),
                Some(url),
                "bind {bind:?}"
            );
        }
    }
}
