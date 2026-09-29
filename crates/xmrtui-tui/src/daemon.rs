//! TUI-side daemon connection state (remote URL or embedded Cuprate).
//!
//! The actual RPC client is `wallet::Daemon` (`MoneroDaemon`), shared with
//! the background worker in main.rs.

#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub enum ConnStatus {
    /// No URL has been dialled yet.
    #[default]
    Idle,
    /// A URL is set but no tip has arrived: dialling or fetching.
    Connecting,
    /// At least one tip arrived. Later failures surface in the footer
    /// and `/debug`, not by rewriting this.
    Ready,
    /// The last attempt failed. The short reason lives in `error`; the
    /// full notice stays in the footer and the debug log.
    Failed,
}

#[derive(Default)]
pub struct DaemonState {
    pub url: String,
    pub local: bool,
    pub height: u64,
    pub scanned: u64,
    pub synced: bool,
    pub status: ConnStatus,
    pub error: String,
}

impl DaemonState {
    pub fn mode_label(&self) -> &str {
        if self.local {
            "local cuprate (embedded)"
        } else {
            "remote"
        }
    }
}
