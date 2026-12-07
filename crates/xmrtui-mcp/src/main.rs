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
//!
//! A missing wallet is *not* fatal: the server starts and every tool says
//! why it cannot work, which an agent can read and act on.

use std::sync::Arc;

use rmcp::{
    handler::server::wrapper::Parameters,
    model::{CallToolResult, ContentBlock},
    schemars, tool, tool_handler, tool_router,
    transport::stdio,
    ErrorData as McpError, ServerHandler, ServiceExt,
};
use serde::Deserialize;
use tokio::sync::Mutex;
use xmrtui_core::{
    session::{self, Session},
    swap::{self, CypherGoat},
    wallet,
};

/// Blocks per scan batch.
const SCAN_BATCH: u64 = 500;
/// Hard cap on batches per call, so a first sync of the whole chain can
/// never hold a tool call open indefinitely.
const SCAN_BATCHES: u32 = 40;

struct State {
    /// Deferred on purpose: a bad environment must surface in the tool
    /// result, not as a server that dies during handshake.
    session: Result<Session, String>,
    cyphergoat: CypherGoat,
}

#[derive(Clone)]
struct XmrForAgents {
    state: Arc<Mutex<State>>,
}

// --- tool parameters ----------------------------------------------------

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct NoParams {}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct QuoteParams {
    /// Ticker to sell, e.g. "btc", "usdt", "eth".
    from: String,
    /// Ticker to buy. Defaults to "xmr".
    #[serde(default)]
    to: Option<String>,
    /// Amount of `from` to sell.
    amount: f64,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct CreateSwapParams {
    /// Ticker to sell, e.g. "btc".
    from: String,
    /// Ticker to buy. Defaults to "xmr".
    #[serde(default)]
    to: Option<String>,
    /// Amount of `from` to sell.
    amount: f64,
    /// Where the bought coin is paid out. Defaults to this wallet's
    /// address, which is the whole point of swapping here.
    #[serde(default)]
    payout_address: Option<String>,
    /// Pin a provider from `quote_swap`. Omitted = best rate.
    #[serde(default)]
    provider: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct SendParams {
    /// Destination Monero address.
    address: String,
    /// Amount in XMR as a decimal string, e.g. "0.5".
    amount: String,
}

// --- helpers ------------------------------------------------------------

fn json_result(v: serde_json::Value) -> Result<CallToolResult, McpError> {
    let text = serde_json::to_string_pretty(&v)
        .unwrap_or_else(|e| format!("{{\"error\": \"could not serialise: {e}\"}}"));
    Ok(CallToolResult::success(vec![ContentBlock::text(text)]))
}

/// Tool-level failure. The tool ran and has a specific reason the caller
/// should see, rather than a protocol error a client renders opaquely.
fn failed(msg: impl Into<String>) -> Result<CallToolResult, McpError> {
    Ok(CallToolResult::error(vec![ContentBlock::text(msg.into())]))
}

fn to_ticker(t: &Option<String>) -> String {
    t.as_deref()
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "xmr".to_string())
}

// --- the server --------------------------------------------------------

#[tool_router]
impl XmrForAgents {
    async fn new() -> Self {
        // The swap client works with no wallet at all, so build it first
        // and let a wallet failure stay contained.
        swap::load_key_from_dotenv();
        // A relay needs no key; a direct client needs the one just loaded.
        let cyphergoat = CypherGoat::from_env();
        let session = Session::from_env().await;
        Self {
            state: Arc::new(Mutex::new(State {
                session,
                cyphergoat,
            })),
        }
    }

    #[tool(
        description = "Report this wallet's Monero address and balance in XMR. Syncs toward the chain tip first (bounded), so the numbers reflect the chain rather than whenever the wallet was last opened."
    )]
    async fn get_balance(
        &self,
        Parameters(_): Parameters<NoParams>,
    ) -> Result<CallToolResult, McpError> {
        let mut st = self.state.lock().await;
        if let Err(e) = &st.session {
            return failed(format!("wallet unavailable: {e}"));
        }
        let s = st.session.as_mut().expect("checked just above");

        // A sync failure is reported but does not suppress the balances:
        // stale numbers with a warning beat no answer at all.
        let mut new_outputs = 0u64;
        let mut sync_error = None;
        match s.sync(SCAN_BATCH, SCAN_BATCHES).await {
            Ok((n, _reached)) => new_outputs = n,
            Err(e) => sync_error = Some(e),
        }

        let tip = s.tip;
        let scanned = s.wallet.scanned;
        // A near-tip pass can be current while older history is still
        // missing, and then the balance is only provisional: an agent
        // must not treat it as final, so say so explicitly.
        let partial = s.wallet.is_partial();
        let mut out = serde_json::json!({
            "address": s.address(),
            "network": session::network_name(s.network),
            "balance_xmr": wallet::format_xmr_short(s.balance()),
            "unlocked_xmr": wallet::format_xmr_short(s.unlocked_balance()),
            "scanned_height": scanned,
            "chain_height": tip,
            "synced": tip > 0 && !partial && scanned >= tip,
            "partial": partial,
            "new_outputs": new_outputs,
            "daemon": s.daemon_url,
            "wallet_file": s.file(),
        });
        if let Some(e) = sync_error {
            out["sync_error"] = serde_json::Value::String(e);
        }
        json_result(out)
    }

    #[tool(
        description = "Quote a non-custodial swap into or out of XMR and list the providers behind the best rate with each one's identity-verification level, so the caller can weigh KYC risk before committing. A level is a rating, not a promise. Read-only: creates nothing."
    )]
    async fn quote_swap(
        &self,
        Parameters(p): Parameters<QuoteParams>,
    ) -> Result<CallToolResult, McpError> {
        let st = self.state.lock().await;
        if !st.cyphergoat.ready() {
            return failed(swap::NO_KEY);
        }
        let from = p.from.trim().to_lowercase();
        let to = to_ticker(&p.to);
        if from == to {
            return failed("from and to are the same ticker");
        }
        // Rejects NaN as well as zero and negatives: a NaN amount would
        // otherwise reach the aggregator as a nonsense quote request.
        if !p.amount.is_finite() || p.amount <= 0.0 {
            return failed("amount must be a positive number");
        }
        // Fail in milliseconds when Tor is the route and is not running,
        // instead of spending the request timeout on a bare connect error.
        if let Err(e) = st.cyphergoat.preflight().await {
            return failed(e);
        }

        let rate = match st
            .cyphergoat
            .quote(
                &from,
                &to,
                &swap::ticker_net(&from),
                &swap::ticker_net(&to),
                p.amount,
            )
            .await
        {
            Ok(r) => r,
            Err(e) => return failed(format!("quote failed: {e}")),
        };

        let quotes: Vec<serde_json::Value> = rate
            .quotes
            .iter()
            .map(|q| {
                serde_json::json!({
                    "provider": q.provider,
                    "amount_to": q.amount_to,
                    "kyc_level": q.kyc_level,
                    "kyc_risk": q.kyc_note(),
                })
            })
            .collect();

        json_result(serde_json::json!({
            "from": from,
            "to": to,
            "network_from": swap::ticker_net(&from),
            "network_to": swap::ticker_net(&to),
            "amount_from": rate.amount_from,
            "amount_to_best": rate.amount_to,
            "best_provider": rate.provider,
            "quotes": quotes,
            "note": swap::NOTE,
        }))
    }

    #[tool(
        description = "Create a swap and return the deposit address and the exact amount to send. The swap only advances once funds are sent to that address, so the result is an instruction, not a completed trade."
    )]
    async fn create_swap(
        &self,
        Parameters(p): Parameters<CreateSwapParams>,
    ) -> Result<CallToolResult, McpError> {
        let st = self.state.lock().await;
        if !st.cyphergoat.ready() {
            return failed(swap::NO_KEY);
        }
        let from = p.from.trim().to_lowercase();
        let to = to_ticker(&p.to);
        if from == to {
            return failed("from and to are the same ticker");
        }
        // Rejects NaN as well as zero and negatives: a NaN amount would
        // otherwise reach the aggregator as a nonsense quote request.
        if !p.amount.is_finite() || p.amount <= 0.0 {
            return failed("amount must be a positive number");
        }
        // Fail in milliseconds when Tor is the route and is not running,
        // instead of spending the request timeout on a bare connect error.
        if let Err(e) = st.cyphergoat.preflight().await {
            return failed(e);
        }

        // Payout defaults to this wallet. The refund address is always
        // this wallet's, so a failed swap comes back to us rather than
        // vanishing into a third party's custody.
        let wallet_addr = st.session.as_ref().map(|s| s.address()).unwrap_or_default();
        let payout = p
            .payout_address
            .as_deref()
            .map(str::trim)
            .filter(|a| !a.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| wallet_addr.clone());
        if payout.is_empty() {
            return failed("no payout address — pass payout_address, or open a wallet");
        }

        let rate = match st
            .cyphergoat
            .quote(
                &from,
                &to,
                &swap::ticker_net(&from),
                &swap::ticker_net(&to),
                p.amount,
            )
            .await
        {
            Ok(r) => r,
            Err(e) => return failed(format!("quote failed: {e}")),
        };
        let provider = p
            .provider
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| rate.provider.clone());

        let trade = match st
            .cyphergoat
            .create(
                &rate.trade_id,
                &from,
                &to,
                &swap::ticker_net(&from),
                &swap::ticker_net(&to),
                rate.amount_from,
                &payout,
                &provider,
            )
            .await
        {
            Ok(t) => t,
            Err(e) => return failed(format!("create failed: {e}")),
        };

        json_result(serde_json::json!({
            "trade_id": trade.trade_id,
            "status": trade.status.label(),
            "send_exactly": format!("{} {}", trade.amount_from, trade.ticker_from),
            "deposit_address": trade.deposit_addr,
            "deposit_memo": trade.deposit_memo,
            "payout_address": trade.payout_addr,
            "you_receive": format!("{} {}", trade.amount_to, trade.ticker_to),
            "provider": trade.provider,
            "note": swap::NOTE,
        }))
    }

    #[tool(
        description = "Send XMR from this wallet. Syncs first so the 10-block spend lock is evaluated against the current tip, then builds, signs, publishes and persists. Returns the transaction hash."
    )]
    async fn send(
        &self,
        Parameters(p): Parameters<SendParams>,
    ) -> Result<CallToolResult, McpError> {
        let mut st = self.state.lock().await;
        if let Err(e) = &st.session {
            return failed(format!("wallet unavailable: {e}"));
        }
        let s = st.session.as_mut().expect("checked just above");

        let amount = match wallet::parse_xmr(&p.amount) {
            Ok(a) => a,
            Err(e) => return failed(format!("bad amount: {e}")),
        };

        if let Err(e) = s.sync(SCAN_BATCH, SCAN_BATCHES).await {
            return failed(format!("sync before send failed: {e}"));
        }
        let res = match s.send(p.address.trim(), amount).await {
            Ok(r) => r,
            Err(e) => return failed(format!("send failed: {e}")),
        };

        json_result(serde_json::json!({
            "tx_hash": hex::encode(res.tx_hash),
            "sent_xmr": wallet::format_xmr_short(amount),
            "inputs": res.n_inputs,
            "inputs_total_xmr": wallet::format_xmr_short(res.inputs_sum),
            "change_plus_fee_xmr": wallet::format_xmr_short(
                res.inputs_sum.saturating_sub(amount)
            ),
        }))
    }
}

#[tool_handler(
    name = "xmrtui",
    version = "0.1.0",
    instructions = "A private Monero wallet and a non-custodial swap rail. get_balance and quote_swap are safe to call freely; create_swap creates an order that funds a deposit address; send moves real XMR and cannot be undone."
)]
impl ServerHandler for XmrForAgents {}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // stdio is the protocol channel, so nothing else may write to stdout.
    let server = XmrForAgents::new().await;
    let service = server.serve(stdio()).await?;
    service.waiting().await?;
    Ok(())
}
