//! HTTP broker configuration and its filesystem-watcher tuning.

/// Configuration for the broker filesystem watcher.
///
/// The watcher publishes `agent.status: working` from git-status changes.
/// Bug 8 (`auto-approve-scope-v0-6-x`) adds a post-commit re-entry: after an
/// `agent.artifact status: "committed"` event, a subsequent file modification
/// observed within [`Self::republish_working_ttl_seconds`] re-publishes
/// `working` so the dashboard reflects the agent's continued activity.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WatcherConfig {
    /// TTL (seconds) after a `committed` event during which a file write
    /// re-publishes `working`.
    ///
    /// `None` resolves to [`Self::DEFAULT_REPUBLISH_TTL_SECONDS`] (60) via
    /// [`Self::republish_working_ttl_seconds`]. A value of `0` disables the
    /// auto-republish entirely (restoring the v0.5.0 "committed is terminal
    /// until explicit republish" model). Non-zero values below
    /// [`Self::MIN_REPUBLISH_TTL_SECONDS`] (5) are clamped to that floor with
    /// a stderr warning.
    pub republish_working_ttl_seconds: Option<u64>,
}

impl WatcherConfig {
    /// Default post-commit re-entry TTL in seconds.
    pub const DEFAULT_REPUBLISH_TTL_SECONDS: u64 = 60;
    /// Minimum non-zero TTL; smaller positive values clamp up to this floor.
    pub const MIN_REPUBLISH_TTL_SECONDS: u64 = 5;

    /// Returns the effective post-commit re-entry TTL in seconds.
    ///
    /// - `None` → [`Self::DEFAULT_REPUBLISH_TTL_SECONDS`].
    /// - `Some(0)` → `0` (auto-republish disabled).
    /// - `Some(n)` with `0 < n < 5` → clamped to
    ///   [`Self::MIN_REPUBLISH_TTL_SECONDS`] with a stderr warning.
    /// - `Some(n)` with `n >= 5` → `n`.
    #[must_use]
    pub fn republish_working_ttl_seconds(&self) -> u64 {
        match self.republish_working_ttl_seconds {
            None => Self::DEFAULT_REPUBLISH_TTL_SECONDS,
            Some(0) => 0,
            Some(n) if n < Self::MIN_REPUBLISH_TTL_SECONDS => {
                eprintln!(
                    "warning: [broker.watcher] republish_working_ttl_seconds = {n} clamped to {}s minimum",
                    Self::MIN_REPUBLISH_TTL_SECONDS
                );
                Self::MIN_REPUBLISH_TTL_SECONDS
            }
            Some(n) => n,
        }
    }
}

/// HTTP broker configuration for agent coordination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrokerConfig {
    /// Whether the broker is enabled.
    pub enabled: bool,
    /// TCP port pinned by a config file; `None` means the per-repository
    /// default ([`Self::effective_port`]).
    pub port: Option<u16>,
    /// Bind address for the broker.
    pub bind: String,
    /// Filesystem watcher tuning.
    pub watcher: WatcherConfig,
    /// Minutes of wave inactivity after which `GET /status` reports the wave
    /// as stalled.
    ///
    /// `None` resolves to [`Self::DEFAULT_WAVE_STALL_MINUTES`] (30) via
    /// [`Self::wave_stall_seconds`]. A value of `0` disables the `stalled`
    /// flag while `idle_seconds` is still reported.
    pub wave_stall_minutes: Option<u64>,
}

impl Default for BrokerConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            port: None,
            bind: "127.0.0.1".to_string(),
            watcher: WatcherConfig::default(),
            wave_stall_minutes: None,
        }
    }
}

impl BrokerConfig {
    /// Default wave-stall threshold in minutes.
    ///
    /// Sits just above the unattended drive loop's 25-minute heartbeat. The
    /// loop publishes its heartbeat notice at 25 minutes and keeps running,
    /// so the broker's `stalled` flag follows a notice the orchestrator has
    /// already had.
    pub const DEFAULT_WAVE_STALL_MINUTES: u64 = 30;

    /// The port a session receipt without a recorded broker address used:
    /// the default before the per-repository port.
    pub const LEGACY_PORT: u16 = 9119;
    /// First port of the per-repository default range.
    pub const DERIVED_PORT_BASE: u16 = 9120;
    /// Number of ports in the per-repository default range (9120–9919).
    pub const DERIVED_PORT_SPAN: u16 = 800;

    /// Returns the full URL for the broker endpoint: the pinned port, or
    /// [`Self::LEGACY_PORT`] for an unpinned config. A launcher pins the port
    /// it chose ([`Self::with_port`]) before reading it, and every other
    /// reader resolves through [`Self::effective_port`] or the session's
    /// recorded address.
    pub fn url(&self) -> String {
        self.url_on(self.url_port())
    }

    /// The port [`Self::url`] names: the pinned port, else
    /// [`Self::LEGACY_PORT`].
    #[must_use]
    pub fn url_port(&self) -> u16 {
        self.port.unwrap_or(Self::LEGACY_PORT)
    }

    /// The URL a client uses on `port`: this config's bind address, with an
    /// unspecified address mapped to loopback ([`client_host`]).
    #[must_use]
    pub fn url_on(&self, port: u16) -> String {
        format!("http://{}:{port}", client_host(&self.bind))
    }

    /// This config with its port pinned to `port`.
    #[must_use]
    pub fn with_port(&self, port: u16) -> Self {
        Self {
            port: Some(port),
            ..self.clone()
        }
    }

    /// The pinned port, else the per-repository default for the repository
    /// containing `repo_root` ([`derived_port`]).
    #[must_use]
    pub fn effective_port(&self, repo_root: &std::path::Path) -> u16 {
        self.port.unwrap_or_else(|| {
            let main = crate::git::main_worktree_root(repo_root)
                .unwrap_or_else(|| repo_root.to_path_buf());
            derived_port(&main.canonicalize().unwrap_or(main))
        })
    }

    /// The port `steps` places after `port` in the per-repository range,
    /// wrapping at its end.
    #[must_use]
    pub fn derived_step(port: u16, steps: u16) -> u16 {
        let offset = port.saturating_sub(Self::DERIVED_PORT_BASE) % Self::DERIVED_PORT_SPAN;
        Self::DERIVED_PORT_BASE + (offset + steps) % Self::DERIVED_PORT_SPAN
    }

    /// Returns the effective wave-stall threshold in seconds.
    ///
    /// - `None` → [`Self::DEFAULT_WAVE_STALL_MINUTES`] converted to seconds.
    /// - `Some(0)` → `0`, which disables the `stalled` flag (the broker still
    ///   reports `idle_seconds`).
    /// - `Some(n)` → `n * 60`.
    #[must_use]
    pub fn wave_stall_seconds(&self) -> u64 {
        self.wave_stall_minutes
            .unwrap_or(Self::DEFAULT_WAVE_STALL_MINUTES)
            .saturating_mul(60)
    }
}

/// The host a client addresses a broker bound to `bind` at: an unspecified
/// address (`0.0.0.0`, `::`) listens on loopback too and is not itself a
/// destination, so it maps to `127.0.0.1` / `[::1]`; an IPv6 literal is
/// bracketed. The helpers only accept a loopback URL, so a URL naming
/// `0.0.0.0` would send them to the 9119 fallback instead.
#[must_use]
pub fn client_host(bind: &str) -> String {
    match bind {
        "0.0.0.0" => "127.0.0.1".to_string(),
        "::" | "[::]" | "::1" => "[::1]".to_string(),
        other if other.contains(':') && !other.starts_with('[') => format!("[{other}]"),
        other => other.to_string(),
    }
}

/// The per-repository default broker port: `9120 + FNV-1a 64 of the main
/// working tree's canonical path (UTF-8 bytes) mod 800`. Fixed by the
/// `broker-runtime` spec, so it never changes between releases.
#[must_use]
pub fn derived_port(main_worktree: &std::path::Path) -> u16 {
    const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;
    let hash = main_worktree
        .to_string_lossy()
        .bytes()
        .fold(FNV_OFFSET, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(FNV_PRIME)
        });
    // Below 800, so the narrowing never truncates.
    #[allow(clippy::cast_possible_truncation)]
    let offset = (hash % u64::from(BrokerConfig::DERIVED_PORT_SPAN)) as u16;
    BrokerConfig::DERIVED_PORT_BASE + offset
}

/// How the broker port a reader uses was chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortSource {
    /// A config file sets `[broker] port`.
    Pinned,
    /// A session receipt recorded the port its broker bound.
    Session,
    /// The per-repository default ([`derived_port`]).
    Derived,
}

impl std::fmt::Display for PortSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Pinned => "pinned",
            Self::Session => "session",
            Self::Derived => "derived",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// The derived port is fixed by the spec (FNV-1a 64 into 9120–9919), so
    /// these values must never change between releases.
    #[test]
    fn derived_port_is_pinned_for_a_fixed_path() {
        assert_eq!(derived_port(Path::new("/repos/example")), 9306);
        assert_eq!(derived_port(Path::new("/repos/other")), 9158);
    }

    #[test]
    fn client_urls_map_unspecified_binds_to_loopback() {
        let at = |bind: &str| BrokerConfig {
            bind: bind.to_string(),
            ..BrokerConfig::default()
        };
        assert_eq!(at("0.0.0.0").url_on(9300), "http://127.0.0.1:9300");
        assert_eq!(at("::").url_on(9300), "http://[::1]:9300");
        assert_eq!(at("127.0.0.1").url_on(9300), "http://127.0.0.1:9300");
        assert_eq!(at("192.168.1.5").url_on(9300), "http://192.168.1.5:9300");
    }

    #[test]
    fn derived_step_wraps_inside_the_range() {
        assert_eq!(BrokerConfig::derived_step(9120, 0), 9120);
        assert_eq!(BrokerConfig::derived_step(9918, 1), 9919);
        assert_eq!(BrokerConfig::derived_step(9919, 1), 9120);
        assert_eq!(BrokerConfig::derived_step(9917, 7), 9124);
    }

    /// `broker-runtime` "An explicit 9119 stays 9119" and "Worktrees share
    /// the repository's default": a pinned port is verbatim; an unpinned one
    /// is the same from the main working tree and an agent worktree.
    #[test]
    fn effective_port_is_pinned_or_shared_by_every_worktree() {
        let pinned = BrokerConfig {
            port: Some(9119),
            ..BrokerConfig::default()
        };
        assert_eq!(pinned.effective_port(Path::new("/anywhere")), 9119);

        let dir = tempfile::tempdir().expect("tempdir");
        let main = dir.path().join("main");
        std::fs::create_dir_all(&main).expect("create main");
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .current_dir(&main)
                .args(args)
                .output()
                .expect("run git");
            assert!(out.status.success(), "git {args:?}: {out:?}");
        };
        git(&["init", "-q", "-b", "main"]);
        git(&[
            "-c",
            "user.email=t@t",
            "-c",
            "user.name=t",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "init",
        ]);
        let worktree = dir.path().join("wt");
        git(&[
            "worktree",
            "add",
            "-q",
            "-b",
            "feat",
            worktree.to_str().expect("utf-8"),
        ]);

        let unpinned = BrokerConfig::default();
        let from_main = unpinned.effective_port(&main);
        assert_eq!(from_main, unpinned.effective_port(&worktree));
        assert_eq!(
            from_main,
            derived_port(&main.canonicalize().expect("canonical"))
        );
        assert!((9120..=9919).contains(&from_main));
    }
}
