//! Dashboard configuration, including the broker-log panel.

/// Dashboard configuration.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DashboardConfig {
    /// Whether sessions that run the broker get a dashboard pane. Absent
    /// means no dashboard; `git paw start --dashboard` overrides it for one
    /// launch.
    pub enabled: Option<bool>,
    /// Accepted for old configs and ignored: whether to show the legacy broker messages panel in the dashboard.
    ///
    /// Superseded by the type-filterable "Broker log" panel
    /// ([`DashboardConfig::broker_log`]).
    pub show_message_log: bool,
    /// Configuration for the v0.6.0 "Broker log" panel — its ring-buffer cap
    /// and default visibility. An absent `[dashboard.broker_log]` section
    /// loads [`BrokerLogConfig::default`] so v0.5.0 configs parse unchanged.
    pub broker_log: BrokerLogConfig,
}

/// Configuration for the dashboard's "Broker log" panel.
///
/// Every field defaults in the file format, so a v0.5.0 `[dashboard]` section
/// with no `broker_log` table — or a `[dashboard.broker_log]` table that
/// sets only some fields — loads with the documented defaults for the rest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrokerLogConfig {
    /// Maximum number of messages retained in the panel's in-memory ring
    /// buffer. Older messages drop off the top as new ones arrive. Default:
    /// `500`.
    pub max_messages: usize,
    /// Whether the panel is visible when the dashboard first launches. The
    /// `l` hotkey toggles visibility at runtime regardless of this value.
    /// Default: `true`.
    pub default_visible: bool,
    /// Number of terminal rows the panel occupies when visible. Raised from
    /// the v0.6.0 fixed `12` so more broker messages are visible without
    /// scrolling; the agent table keeps a positive minimum and yields slack
    /// to the panel only on tall terminals. Default: `20`.
    pub height_lines: u16,
}

impl DashboardConfig {
    /// Whether the dashboard is enabled; absent means not.
    #[must_use]
    pub fn is_enabled(&self) -> bool {
        self.enabled.unwrap_or(false)
    }
}

impl Default for BrokerLogConfig {
    fn default() -> Self {
        Self {
            max_messages: Self::default_max_messages(),
            default_visible: Self::default_visible(),
            height_lines: Self::default_height_lines(),
        }
    }
}

impl BrokerLogConfig {
    fn default_max_messages() -> usize {
        500
    }

    fn default_visible() -> bool {
        true
    }

    /// Default panel height in terminal rows. Strictly greater than the
    /// v0.6.0 fixed `12` so the panel shows materially more messages.
    pub(crate) fn default_height_lines() -> u16 {
        20
    }
}
