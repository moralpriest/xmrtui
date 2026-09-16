//! TUI-side daemon connection state (remote URL or embedded Cuprate).
//!
//! The actual RPC client is `wallet::Daemon` (`MoneroDaemon`), shared with
//! the background worker in main.rs.

#[derive(Default)]
pub struct DaemonState {
    pub url: String,
    pub local: bool,
    pub height: u64,
    pub scanned: u64,
    pub synced: bool,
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
