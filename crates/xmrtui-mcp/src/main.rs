//! xmrtui-mcp — the wallet and the swap rail as MCP tools.
//!
//! Agents are the one audience that will run a terminal program with no
//! human present, so this is the distribution channel the TUI cannot be:
//! the wallet stops being something someone has to open and starts being
//! something an agent calls.
//!
//! Configuration is environment-only, because an MCP server is spawned by
//! a client and never gets a command line anyone typed:
//!
//!   XMRTUI_WALLET         path to a .xmrw file, or a wallet name
//!   XMRTUI_PASSWORD_FILE  file holding the password (preferred)
//!   XMRTUI_PASSWORD       password inline
//!   XMRTUI_NETWORK        mainnet | stagenet | testnet
//!   XMRTUI_DAEMON         daemon URL (default http://127.0.0.1:18081)
//!   CYPHERGOAT_API_KEY    CypherGoat aggregator key (or `.env`)
//!   GHOSTSWAP_PUBLIC_KEY  GhostSwap partner public key (only with the
//!   GHOSTSWAP_SECRET      ghostswap rail; both are required)
//!   XMRTUI_MAX_SEND       per-send cap in XMR (0 = refuse all)
//!   XMRTUI_DAILY_CAP      rolling-24h cap in XMR over broadcast sends
//!   XMRTUI_ALLOW_UNCAPPED_SEND  set to 1 to allow sends with no caps
//!                               (deliberate opt-in; default is refuse-all)
//!   XMRTUI_ALLOWLIST            comma/whitespace-separated destination
//!                               addresses permitted for `send`
//!   XMRTUI_ALLOWLIST_FILE       file with one permitted address per line
//!   XMRTUI_SEND_COOLDOWN_SECS   minimum seconds between broadcast sends
//!   XMRTUI_AUDIT_LOG            path to a JSONL file recording tool calls
//!   XMRTUI_MCP_READS            set to 1 to enable wallet read tools
//!                               (default: reads disabled, wallet tools refuse)
//!
//! A missing wallet is *not* fatal: the server starts and every tool says
//! why it cannot work, which an agent can read and act on.

use rmcp::{transport::stdio, ServiceExt};

mod policy;
mod send;
mod server;
mod support;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    if std::env::args_os()
        .skip(1)
        .any(|a| a == "--help" || a == "-h")
    {
        println!(
            "\
xmrtui-mcp — MCP server for the xmrtui Monero wallet and swap rail

USAGE:
    xmrtui-mcp

The server speaks MCP over stdio and is configured through the environment
(see README.md). -V/--version prints the version."
        );
        return Ok(());
    }
    if std::env::args_os()
        .skip(1)
        .any(|a| a == "--version" || a == "-V")
    {
        println!("xmrtui-mcp {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    xmrtui_core::harden_process();
    // stdio is the protocol channel, so nothing else may write to stdout.
    let server = support::XmrForAgents::new().await;
    let service = server.serve(stdio()).await?;
    service.waiting().await?;
    Ok(())
}
