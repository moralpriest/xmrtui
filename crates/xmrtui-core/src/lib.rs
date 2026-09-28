//! Non-UI core of xmrtui.
//!
//! Keys, encrypted wallet store, background scanning, sends, daemon
//! transport, the curated node list and instant swaps all live here and
//! none of it knows what a terminal is. That is the point: `xmrtui-tui`
//! draws it and `xmrtui-mcp` exposes it to agents, both over this API.
//!
//! Anything that needs a screen belongs in the other crate.

pub mod nodes;
pub mod session;
pub mod swap;
pub mod wallet;

#[cfg(feature = "local-node")]
pub mod local;
