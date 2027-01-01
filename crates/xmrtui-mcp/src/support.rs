use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use crate::policy::{MCP_READS_ENV, SCAN_BATCH, SCAN_BATCHES};
use rmcp::{
    model::{CallToolResult, ContentBlock},
    schemars, ErrorData as McpError,
};
use serde::Deserialize;
use tokio::sync::Mutex;
use xmrtui_core::{session::Session, swap::SwapRouter, wallet};

pub(crate) struct State {
    /// Deferred on purpose: a bad environment must surface in the tool
    /// result, not as a server that dies during handshake.
    pub(crate) session: Result<Session, String>,
    /// Wallet read tools enabled by the owner (`XMRTUI_MCP_READS=1`).
    pub(crate) reads: bool,
    /// Owner-set spend limits for `send`, read once at startup. A bad
    /// value is as fatal to a send as a bad password is to the wallet:
    /// the error rides along in the state and every spend refuses with
    /// it, rather than silently running uncapped.
    pub(crate) caps: Result<wallet::SpendCaps, String>,
    /// Optional destination address allowlist for `send`. Misconfiguration
    /// refuses every send loudly.
    pub(crate) allowlist: Result<Option<HashSet<String>>, String>,
    /// Optional minimum seconds between broadcast sends.
    pub(crate) cooldown_secs: Result<Option<u64>, String>,
    /// Unix timestamp of the most recent broadcast send in this process.
    pub(crate) last_send_unix: Option<u64>,
    /// Optional JSONL audit log path.
    pub(crate) audit_log: Option<PathBuf>,
    pub(crate) swaps: SwapRouter,
}

#[derive(Clone)]
pub(crate) struct XmrForAgents {
    pub(crate) state: Arc<Mutex<State>>,
}

// --- tool parameters ----------------------------------------------------

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct NoParams {}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct QuoteParams {
    /// Ticker to sell, e.g. "btc", "usdt", "eth".
    pub(crate) from: String,
    /// Ticker to buy. Defaults to "xmr".
    #[serde(default)]
    pub(crate) to: Option<String>,
    /// Amount of `from` to sell.
    pub(crate) amount: f64,
    /// Swap rail: "cyphergoat" (default, a non-custodial aggregator
    /// ranking partners) or "ghostswap" (the direct counterparty,
    /// which holds the deposit during the swap). "ghost" also works.
    #[serde(default)]
    pub(crate) rail: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct CreateSwapParams {
    /// Ticker to sell, e.g. "btc".
    pub(crate) from: String,
    /// Ticker to buy. Defaults to "xmr".
    #[serde(default)]
    pub(crate) to: Option<String>,
    /// Amount of `from` to sell.
    pub(crate) amount: f64,
    /// Swap rail: "cyphergoat" (default) or "ghostswap".
    #[serde(default)]
    pub(crate) rail: Option<String>,
    /// Where the bought coin is paid out. Defaults to this wallet's
    /// address, which is the whole point of swapping here.
    #[serde(default)]
    pub(crate) payout_address: Option<String>,
    /// Pin a provider from `quote_swap`. CypherGoat rail only:
    /// GhostSwap is a single counterparty, so there is no choice to
    /// pin, and setting this on that rail is refused.
    #[serde(default)]
    pub(crate) provider: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct SwapStatusParams {
    /// Order id returned by `create_swap`. Omit to list the saved recent
    /// orders instead.
    #[serde(default)]
    pub(crate) order_id: Option<String>,
    /// Rail of `order_id`: "cyphergoat" (default) or "ghostswap". Only
    /// applies when `order_id` is set.
    #[serde(default)]
    pub(crate) rail: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct ListTransactionsParams {
    /// Rows to return, newest first. Defaults to 50, capped at 500.
    #[serde(default)]
    pub(crate) limit: Option<u32>,
    /// Only one direction: "in" or "out". Omit for both.
    #[serde(default)]
    pub(crate) kind: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct SendParams {
    /// Destination Monero address.
    pub(crate) address: String,
    /// Amount in XMR as a decimal string, e.g. "0.5".
    pub(crate) amount: String,
    /// Optional source address: empty/`all` spends every address (change
    /// to main), `main` spends only main, `3` is account 0 subaddress 3,
    /// `1/12` is account 1 subaddress 12. Change returns to the source.
    #[serde(default)]
    pub(crate) from: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct TxKeyParams {
    /// Transaction hash (64 hex characters) of a send this wallet built.
    pub(crate) txid: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct CheckTxKeyParams {
    /// Transaction hash (64 hex characters).
    pub(crate) txid: String,
    /// Per-transaction secret key (64 hex characters) given by the sender.
    pub(crate) tx_key: String,
    /// Monero address the payment was sent to.
    pub(crate) address: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
pub(crate) struct ValidateAddressParams {
    /// Monero address to validate.
    pub(crate) address: String,
    /// Optional expected network: "mainnet", "stagenet", or "testnet".
    /// Defaults to this wallet's network when a wallet is loaded.
    #[serde(default)]
    pub(crate) network: Option<String>,
}

// --- helpers ------------------------------------------------------------

pub(crate) fn json_result(v: serde_json::Value) -> Result<CallToolResult, McpError> {
    let text = serde_json::to_string_pretty(&v)
        .unwrap_or_else(|e| format!("{{\"error\": \"could not serialise: {e}\"}}"));
    Ok(CallToolResult::success(vec![ContentBlock::text(text)]))
}

/// Tool-level failure. The tool ran and has a specific reason the caller
/// should see, rather than a protocol error a client renders opaquely.
pub(crate) fn failed(msg: impl Into<String>) -> Result<CallToolResult, McpError> {
    Ok(CallToolResult::error(vec![ContentBlock::text(msg.into())]))
}

pub(crate) fn to_ticker(t: Option<&str>) -> String {
    normalized_optional(t).unwrap_or_else(|| "xmr".to_string())
}

/// Sync, but never let a sync failure hide the data: the caller adds
/// the error to the result alongside whatever the wallet already knows,
/// the same bargain `get_balance` makes. Returns the error, if any.
pub(crate) async fn sync_lenient(s: &mut Session) -> Option<String> {
    // Bounded, like the caps' send: sync already stops at its batch
    // cap, but a wedged daemon read must not hold the state lock
    // (and every other tool) forever.
    match tokio::time::timeout(
        std::time::Duration::from_secs(120),
        s.sync(SCAN_BATCH, SCAN_BATCHES),
    )
    .await
    {
        Ok(r) => r.err(),
        Err(_) => Some("sync timed out after 120s".to_string()),
    }
}

pub(crate) fn clamp_limit(limit: Option<u32>) -> usize {
    usize::try_from(limit.unwrap_or(50).clamp(1, 500)).unwrap_or(50)
}

/// The gate every wallet read tool checks before touching the session.
/// The refusal names the variable so an operator can fix it without
/// reading source.
pub(crate) fn reads_refusal(reads: bool) -> Option<String> {
    (!reads).then(|| {
        format!(
            "wallet reads are disabled — set {MCP_READS_ENV}=1 in the server environment to enable them"
        )
    })
}

pub(crate) fn read_session(state: &State) -> Result<&Session, String> {
    if let Some(error) = reads_refusal(state.reads) {
        return Err(error);
    }
    state
        .session
        .as_ref()
        .map_err(|error| format!("wallet unavailable: {error}"))
}

pub(crate) fn read_session_mut(state: &mut State) -> Result<&mut Session, String> {
    if let Some(error) = reads_refusal(state.reads) {
        return Err(error);
    }
    state
        .session
        .as_mut()
        .map_err(|error| format!("wallet unavailable: {error}"))
}

pub(crate) fn parse_hash32(s: &str, what: &str) -> Result<[u8; 32], String> {
    let bytes = hex::decode(s.trim()).map_err(|_| format!("the {what} must be 32 bytes of hex"))?;
    bytes
        .try_into()
        .map_err(|_| format!("the {what} must be 32 bytes of hex"))
}

fn normalized_optional(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_lowercase)
}

pub(crate) fn parse_kind(kind: &Option<String>) -> Result<Option<wallet::EntryKind>, String> {
    const KINDS: &[(&str, wallet::EntryKind)] = &[
        ("in", wallet::EntryKind::In),
        ("out", wallet::EntryKind::Out),
    ];

    let Some(value) = normalized_optional(kind.as_deref()) else {
        return Ok(None);
    };
    KINDS
        .iter()
        .find_map(|(name, entry_kind)| (*name == value).then_some(*entry_kind))
        .map(Some)
        .ok_or_else(|| format!("kind must be \"in\" or \"out\", not {value:?}"))
}

/// Newest-first ordering, the TUI's: a pending send (height 0) is the
/// newest thing that happened even though it has no block time yet.
pub(crate) fn time_key(h: &wallet::HistoryEntry) -> u64 {
    if h.height == 0 {
        u64::MAX
    } else {
        h.time
    }
}

/// The caps as the agent sees them, in `get_balance`/`get_address`:
/// per-send and daily limits as human XMR strings, `null` when that
/// cap is not set (unlimited). Advertised so a caller can plan
/// around them instead of discovering them by failing — they are not
/// secret once a send has been refused for naming one.
pub(crate) fn caps_json(caps: &Result<wallet::SpendCaps, String>) -> serde_json::Value {
    match caps {
        Ok(c) => serde_json::json!({
            "max_send_xmr": c.per_send.map(wallet::format_xmr_short),
            "daily_cap_xmr": c.daily.map(wallet::format_xmr_short),
        }),
        Err(e) => serde_json::json!({ "error": e }),
    }
}

pub(crate) fn entry_json(w: &wallet::OpenWallet, h: &wallet::HistoryEntry) -> serde_json::Value {
    serde_json::json!({
        "direction": match h.kind {
            wallet::EntryKind::In => "in",
            wallet::EntryKind::Out => "out",
        },
        "amount_xmr": wallet::format_xmr_short(h.amount),
        "height": h.height,
        "pending": h.height == 0,
        // Null, not 0: an old file may carry no time, and 1970 would be
        // a lie an agent might quote back as fact.
        "time": (h.time > 0).then_some(h.time),
        "tx_hash": hex::encode(h.tx_hash),
        "label": h.label,
        // What the person wrote about this row, when they wrote anything.
        "note": h.note,
        // Only a send this wallet built knows its fee; incoming rows
        // carry null rather than a guessed zero.
        "fee_xmr": h.fee.map(wallet::format_xmr_short),
        // Where the payment landed (in) or left from (out), named the
        // way the screens name it: "main", "sub 3 rent".
        "subaddress": h.subaddress.map(|sa| {
            wallet::sub_label_named(Some(sa), w.label_of(Some(sa)))
        }),
    })
}

// --- the server --------------------------------------------------------
