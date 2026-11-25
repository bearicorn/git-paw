//! Layout configuration for git-paw-managed tmux sessions.

/// Layout configuration for git-paw-managed tmux sessions.
///
/// Controls the optional pane "affordances" — heavy borders, per-pane title
/// labels, and active-pane highlighting — applied to `paw-*` sessions, and
/// the shape of the agent grid: its agent cap and columns per row.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LayoutConfig {
    /// Whether to apply the border affordances (heavy borders, dim/active
    /// border styling, per-pane label strip, and per-pane titles) to
    /// git-paw-managed sessions.
    ///
    /// `None` (the default, including when the `[layout]` section is absent)
    /// resolves to `true` via [`LayoutConfig::border_affordances_enabled`].
    /// Set to `false` to opt out and inherit the user's default tmux styling.
    pub border_affordances: Option<bool>,

    /// Most coding agents one session may hold. `None` resolves to
    /// [`DEFAULT_MAX_AGENTS`](crate::surface::DEFAULT_MAX_AGENTS);
    /// `git paw start --max-agents` overrides it for one launch. Must be at
    /// least 1.
    pub max_agents: Option<usize>,

    /// Most agent panes in one agent-grid row. `None` resolves to
    /// [`DEFAULT_AGENTS_PER_ROW`](crate::surface::DEFAULT_AGENTS_PER_ROW).
    /// Must be at least 1.
    pub agents_per_row: Option<usize>,
}

impl LayoutConfig {
    /// Resolve the border-affordances setting, defaulting to `true` when unset.
    #[must_use]
    pub fn border_affordances_enabled(&self) -> bool {
        self.border_affordances.unwrap_or(true)
    }
}
