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

use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use monero_address::{AddressType, MoneroAddress, Network};

use rmcp::{
    handler::server::wrapper::Parameters,
    model::{CallToolResult, ContentBlock},
    schemars, tool, tool_handler, tool_router,
    transport::stdio,
    ErrorData as McpError, ServerHandler, ServiceExt,
};
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;
use xmrtui_core::{
    session::{self, Session},
    swap::{self, Rail, SwapRouter},
    wallet,
};

/// Blocks per scan batch.
const SCAN_BATCH: u64 = 500;
/// Hard cap on batches per call, so a first sync of the whole chain can
/// never hold a tool call open indefinitely.
const SCAN_BATCHES: u32 = 40;

/// Owner opt-in for wallet read tools. Default off: an agent host
/// that merely spawns this server — and logs everything it says —
/// must not be able to enumerate the wallet. `XMRTUI_MCP_READS=1`
/// enables `get_balance`, `get_address`, `list_addresses`,
/// `list_transactions`, `new_subaddress`, `get_keys`, `get_tx_key`
/// and `check_tx_key`.
const MCP_READS_ENV: &str = "XMRTUI_MCP_READS";
const ALLOWLIST_ENV: &str = "XMRTUI_ALLOWLIST";
const ALLOWLIST_FILE_ENV: &str = "XMRTUI_ALLOWLIST_FILE";
const SEND_COOLDOWN_ENV: &str = "XMRTUI_SEND_COOLDOWN_SECS";
const AUDIT_LOG_ENV: &str = "XMRTUI_AUDIT_LOG";

fn reads_enabled() -> bool {
    std::env::var(MCP_READS_ENV).ok().as_deref() == Some("1")
}

/// Load the optional destination address allowlist from `XMRTUI_ALLOWLIST`
/// and/or `XMRTUI_ALLOWLIST_FILE`. Returns `Ok(None)` when neither is set,
/// or `Err(...)` if a file cannot be read or an entry is not a valid Monero
/// address — misconfiguration refuses sends loudly instead of failing open.
fn load_allowlist_from_env() -> Result<Option<HashSet<String>>, String> {
    let inline = std::env::var(ALLOWLIST_ENV).ok();
    let file = std::env::var(ALLOWLIST_FILE_ENV).ok();
    parse_allowlist(inline.as_deref(), file.as_deref())
}

fn parse_allowlist(
    inline: Option<&str>,
    file_path: Option<&str>,
) -> Result<Option<HashSet<String>>, String> {
    let mut raw: Vec<String> = Vec::new();
    let mut configured = false;

    if let Some(s) = inline.map(str::trim).filter(|s| !s.is_empty()) {
        configured = true;
        for part in s.split(|c: char| c == ',' || c.is_whitespace()) {
            let trimmed = part.trim();
            if !trimmed.is_empty() {
                raw.push(trimmed.to_string());
            }
        }
    }

    if let Some(p) = file_path.map(str::trim).filter(|s| !s.is_empty()) {
        configured = true;
        let content =
            std::fs::read_to_string(p).map_err(|e| format!("{ALLOWLIST_FILE_ENV} ({p}): {e}"))?;
        for line in content.lines() {
            let trimmed = line.split('#').next().unwrap_or("").trim();
            if !trimmed.is_empty() {
                raw.push(trimmed.to_string());
            }
        }
    }

    if !configured {
        return Ok(None);
    }

    let mut set = HashSet::with_capacity(raw.len());
    for addr in raw {
        let parsed = MoneroAddress::from_str_with_unchecked_network(&addr)
            .map_err(|e| format!("invalid address in allowlist ({addr:?}): {e}"))?;
        set.insert(parsed.to_string());
    }
    Ok(Some(set))
}

/// Load the optional minimum cooldown between broadcast sends in seconds.
fn load_cooldown_from_env() -> Result<Option<u64>, String> {
    match std::env::var(SEND_COOLDOWN_ENV) {
        Err(_) => Ok(None),
        Ok(s) if s.trim().is_empty() => Ok(None),
        Ok(s) => s
            .trim()
            .parse::<u64>()
            .map(|v| (v > 0).then_some(v))
            .map_err(|_| {
                format!("{SEND_COOLDOWN_ENV}: expected non-negative integer seconds, got {s:?}")
            }),
    }
}

fn load_audit_log_from_env() -> Option<PathBuf> {
    std::env::var(AUDIT_LOG_ENV)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

/// Open (or create) the audit log file and enforce `0600` permissions on
/// Unix — tightening already-existing files as well as newly created ones.
fn open_audit_log(path: &Path) -> Result<std::fs::File, String> {
    let mut opts = std::fs::OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        opts.mode(0o600);
    }
    let file = opts
        .open(path)
        .map_err(|e| format!("{AUDIT_LOG_ENV} ({}): {e}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        file.set_permissions(std::fs::Permissions::from_mode(0o600))
            .map_err(|e| {
                format!(
                    "{AUDIT_LOG_ENV} ({}): could not set 0600 permissions: {e}",
                    path.display()
                )
            })?;
    }
    Ok(file)
}

/// Fail-closed preflight for `XMRTUI_AUDIT_LOG`: when configured, verify
/// the audit log can be opened for append and tightened to `0600` before
/// any send proceeds.
fn verify_audit_log(path: Option<&Path>) -> Result<(), String> {
    if let Some(path) = path {
        let mut f = open_audit_log(path)?;
        f.flush()
            .map_err(|e| format!("{AUDIT_LOG_ENV} ({}): {e}", path.display()))?;
    }
    Ok(())
}

/// Append a single JSONL audit record. Never writes to stdout (which is the
/// MCP stdio channel).
fn write_audit(
    path: Option<&Path>,
    tool: &str,
    args: serde_json::Value,
    result: &Result<CallToolResult, McpError>,
) {
    let Some(path) = path else {
        return;
    };
    let (ok, error) = match result {
        Ok(r) if r.is_error.unwrap_or(false) => {
            let msg = r
                .content
                .first()
                .and_then(|c| c.as_text())
                .map(|t| t.text.clone());
            (false, msg)
        }
        Ok(_) => (true, None),
        Err(e) => (false, Some(e.to_string())),
    };
    let mut record = serde_json::json!({
        "ts": wallet::now_unix(),
        "tool": tool,
        "ok": ok,
        "args": args,
    });
    if let Some(err) = error {
        record["error"] = serde_json::Value::String(err);
    }
    match open_audit_log(path) {
        Ok(mut f) => {
            if let Err(e) = writeln!(f, "{record}") {
                eprintln!(
                    "xmrtui-mcp: audit log write failed ({}): {e}",
                    path.display()
                );
            }
        }
        Err(e) => {
            eprintln!("xmrtui-mcp: audit log open failed: {e}");
        }
    }
}

static RESERVATION_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum LedgerStatus {
    Pending,
    Committed,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
struct LedgerEntry {
    id: String,
    status: LedgerStatus,
    ts: u64,
    amount: u64,
    #[serde(default)]
    fee: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tx_hash: Option<String>,
}

/// Wallet-scoped cross-process spend ledger (`<wallet>.mcp-spend.jsonl`)
/// guarded by an OS advisory lock (`<wallet>.mcp-spend.lock`).
///
/// Serializes daily-cap and cooldown checks across multiple MCP server
/// processes sharing the same wallet file so concurrent processes cannot
/// outrace `XMRTUI_DAILY_CAP` or bypass `XMRTUI_SEND_COOLDOWN_SECS`.
struct SpendLedger {
    lock_path: PathBuf,
    ledger_path: PathBuf,
}

impl SpendLedger {
    fn for_wallet(wallet_path: &Path) -> Result<Self, String> {
        if wallet_path.as_os_str().is_empty() {
            return Err("wallet path is empty; cannot enforce spend ledger".to_string());
        }
        Ok(Self {
            lock_path: append_path_suffix(wallet_path, ".mcp-spend.lock"),
            ledger_path: append_path_suffix(wallet_path, ".mcp-spend.jsonl"),
        })
    }

    fn lock_exclusive(&self) -> Result<std::fs::File, String> {
        let mut opts = std::fs::OpenOptions::new();
        opts.create(true).read(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            opts.mode(0o600);
        }
        let file = opts.open(&self.lock_path).map_err(|e| {
            format!(
                "could not open spend lock ({}): {e}",
                self.lock_path.display()
            )
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            file.set_permissions(std::fs::Permissions::from_mode(0o600))
                .map_err(|e| {
                    format!(
                        "could not set 0600 on spend lock ({}): {e}",
                        self.lock_path.display()
                    )
                })?;
        }
        file.lock().map_err(|e| {
            format!(
                "could not acquire spend lock ({}): {e}",
                self.lock_path.display()
            )
        })?;
        Ok(file)
    }

    fn load_entries(&self) -> Result<Vec<LedgerEntry>, String> {
        if !self.ledger_path.exists() {
            return Ok(Vec::new());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&self.ledger_path, std::fs::Permissions::from_mode(0o600))
                .map_err(|e| {
                    format!(
                        "could not set 0600 on spend ledger ({}): {e}",
                        self.ledger_path.display()
                    )
                })?;
        }
        let content = std::fs::read_to_string(&self.ledger_path).map_err(|e| {
            format!(
                "could not read spend ledger ({}): {e}",
                self.ledger_path.display()
            )
        })?;
        let mut entries = Vec::new();
        for (idx, line) in content.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let entry: LedgerEntry = serde_json::from_str(trimmed).map_err(|e| {
                format!(
                    "corrupted spend ledger ({} line {}): {e}",
                    self.ledger_path.display(),
                    idx + 1
                )
            })?;
            entries.push(entry);
        }
        Ok(entries)
    }

    fn save_entries(&self, entries: &[LedgerEntry]) -> Result<(), String> {
        let seq = RESERVATION_SEQ.fetch_add(1, Ordering::Relaxed);
        let tmp_path = append_path_suffix(
            &self.ledger_path,
            &format!(".tmp.{}.{seq}", std::process::id()),
        );
        let mut opts = std::fs::OpenOptions::new();
        opts.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt as _;
            opts.mode(0o600);
        }
        let write_result = (|| -> Result<(), String> {
            let mut file = opts.open(&tmp_path).map_err(|e| {
                format!(
                    "could not create temp spend ledger ({}): {e}",
                    tmp_path.display()
                )
            })?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                file.set_permissions(std::fs::Permissions::from_mode(0o600))
                    .map_err(|e| {
                        format!(
                            "could not set 0600 on temp spend ledger ({}): {e}",
                            tmp_path.display()
                        )
                    })?;
            }
            for entry in entries {
                let line = serde_json::to_string(entry)
                    .map_err(|e| format!("could not serialize spend ledger entry: {e}"))?;
                writeln!(file, "{line}").map_err(|e| {
                    format!(
                        "could not write temp spend ledger ({}): {e}",
                        tmp_path.display()
                    )
                })?;
            }
            file.sync_all().map_err(|e| {
                format!(
                    "could not sync temp spend ledger ({}): {e}",
                    tmp_path.display()
                )
            })?;
            drop(file);
            std::fs::rename(&tmp_path, &self.ledger_path).map_err(|e| {
                format!(
                    "could not replace spend ledger ({}): {e}",
                    self.ledger_path.display()
                )
            })?;
            Ok(())
        })();
        if write_result.is_err() {
            let _ = std::fs::remove_file(&tmp_path);
        }
        write_result
    }

    /// Acquire the cross-process lock, verify cooldown + spend caps against
    /// the combined wallet history and durable ledger, and atomically record
    /// a pending reservation before broadcast.
    fn reserve(
        &self,
        caps: wallet::SpendCaps,
        cooldown_secs: Option<u64>,
        last_send_unix: Option<u64>,
        history: &[wallet::HistoryEntry],
        amount: u64,
        now: u64,
    ) -> Result<String, String> {
        let _lock = self.lock_exclusive()?;
        let retain_secs = wallet::SPEND_WINDOW_SECS.max(cooldown_secs.unwrap_or(0));
        let mut entries = prune_ledger_entries(self.load_entries()?, now, retain_secs);

        if let Some(secs) = cooldown_secs {
            check_cooldown(secs, last_send_unix, history, &entries, now)?;
        }
        if let Some(cap) = caps.per_send {
            if amount > cap {
                return Err(format!(
                    "{} XMR exceeds the per-send cap of {} XMR (XMRTUI_MAX_SEND)",
                    wallet::format_xmr_short(amount),
                    wallet::format_xmr_short(cap)
                ));
            }
        }
        if let Some(cap) = caps.daily {
            let spent = combined_spent_in_window(history, &entries, now);
            if amount.checked_add(spent).is_none_or(|t| t > cap) {
                return Err(format!(
                    "daily cap reached: {} XMR sent in the last 24h + {} XMR would exceed the {} XMR daily cap (XMRTUI_DAILY_CAP)",
                    wallet::format_xmr_short(spent),
                    wallet::format_xmr_short(amount),
                    wallet::format_xmr_short(cap)
                ));
            }
        }

        let id = next_reservation_id();
        entries.push(LedgerEntry {
            id: id.clone(),
            status: LedgerStatus::Pending,
            ts: now,
            amount,
            fee: 0,
            tx_hash: None,
        });
        self.save_entries(&entries)?;
        Ok(id)
    }

    /// Promote a pending reservation to a committed broadcast record with
    /// its transaction hash and actual fee.
    fn commit(
        &self,
        id: &str,
        tx_hash: [u8; 32],
        amount: u64,
        fee: u64,
        now: u64,
        retain_secs: u64,
    ) -> Result<(), String> {
        let _lock = self.lock_exclusive()?;
        let mut entries = prune_ledger_entries(self.load_entries()?, now, retain_secs);
        let tx_hex = hex::encode(tx_hash);
        if let Some(entry) = entries.iter_mut().find(|e| e.id == id) {
            entry.status = LedgerStatus::Committed;
            entry.ts = now;
            entry.amount = amount;
            entry.fee = fee;
            entry.tx_hash = Some(tx_hex);
        } else {
            entries.push(LedgerEntry {
                id: id.to_string(),
                status: LedgerStatus::Committed,
                ts: now,
                amount,
                fee,
                tx_hash: Some(tx_hex),
            });
        }
        self.save_entries(&entries)
    }

    /// Release a pending reservation when broadcast never occurred.
    fn release(&self, id: &str, now: u64, retain_secs: u64) -> Result<(), String> {
        let _lock = self.lock_exclusive()?;
        let mut entries = prune_ledger_entries(self.load_entries()?, now, retain_secs);
        entries.retain(|e| !(e.id == id && e.status == LedgerStatus::Pending));
        self.save_entries(&entries)
    }
}

fn append_path_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

fn next_reservation_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let seq = RESERVATION_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{}-{nanos}-{seq}", std::process::id())
}

fn prune_ledger_entries(entries: Vec<LedgerEntry>, now: u64, retain_secs: u64) -> Vec<LedgerEntry> {
    let floor = now.saturating_sub(retain_secs);
    entries
        .into_iter()
        .filter(|e| e.ts > 0 && e.ts >= floor)
        .collect()
}

/// Rolling-24h fee-inclusive spend combining wallet history and durable
/// ledger records (committed entries deduped against wallet history by
/// transaction hash, plus any in-flight pending reservations).
fn combined_spent_in_window(
    history: &[wallet::HistoryEntry],
    ledger: &[LedgerEntry],
    now: u64,
) -> u64 {
    let floor = now.saturating_sub(wallet::SPEND_WINDOW_SECS);
    let mut by_tx: HashMap<[u8; 32], u64> = HashMap::new();
    let mut extra: u64 = 0;

    for h in history {
        if h.kind != wallet::EntryKind::Out || h.time == 0 || h.time < floor || h.time > now {
            continue;
        }
        let cost = h.amount.saturating_add(h.fee.unwrap_or(0));
        by_tx
            .entry(h.tx_hash)
            .and_modify(|v| *v = (*v).max(cost))
            .or_insert(cost);
    }

    for e in ledger {
        if e.ts == 0 || e.ts < floor {
            continue;
        }
        match e.status {
            LedgerStatus::Pending => {
                extra = extra.saturating_add(e.amount);
            }
            LedgerStatus::Committed => {
                let cost = e.amount.saturating_add(e.fee);
                let parsed_hash = e
                    .tx_hash
                    .as_deref()
                    .and_then(|s| hex::decode(s).ok())
                    .and_then(|b| <[u8; 32]>::try_from(b).ok());
                if let Some(hash) = parsed_hash {
                    by_tx
                        .entry(hash)
                        .and_modify(|v| *v = (*v).max(cost))
                        .or_insert(cost);
                } else {
                    extra = extra.saturating_add(cost);
                }
            }
        }
    }

    by_tx.values().copied().fold(extra, u64::saturating_add)
}

/// Check the send cooldown against in-memory `last_send_unix`, the wallet's
/// broadcast history, and the cross-process spend ledger (both pending and
/// committed entries). Returns `Ok(())` or a refusal message.
fn check_cooldown(
    cooldown_secs: u64,
    last_send_unix: Option<u64>,
    history: &[wallet::HistoryEntry],
    ledger: &[LedgerEntry],
    now: u64,
) -> Result<(), String> {
    let latest_history = history
        .iter()
        .filter(|h| matches!(h.kind, wallet::EntryKind::Out) && h.time > 0)
        .map(|h| h.time)
        .max();
    let latest_ledger = ledger.iter().filter(|e| e.ts > 0).map(|e| e.ts).max();
    let latest = [last_send_unix, latest_history, latest_ledger]
        .into_iter()
        .flatten()
        .max();
    if let Some(last) = latest {
        let elapsed = now.saturating_sub(last);
        if elapsed < cooldown_secs {
            let remaining = cooldown_secs - elapsed;
            return Err(format!(
                "cooldown active ({SEND_COOLDOWN_ENV}={cooldown_secs}s, retry in {remaining}s)"
            ));
        }
    }
    Ok(())
}

fn parse_network_name(s: &str) -> Result<Network, String> {
    match s.trim().to_lowercase().as_str() {
        "mainnet" | "main" => Ok(Network::Mainnet),
        "stagenet" | "stage" => Ok(Network::Stagenet),
        "testnet" | "test" => Ok(Network::Testnet),
        other => Err(format!(
            "network must be \"mainnet\", \"stagenet\", or \"testnet\", not {other:?}"
        )),
    }
}

struct State {
    /// Deferred on purpose: a bad environment must surface in the tool
    /// result, not as a server that dies during handshake.
    session: Result<Session, String>,
    /// Wallet read tools enabled by the owner (`XMRTUI_MCP_READS=1`).
    reads: bool,
    /// Owner-set spend limits for `send`, read once at startup. A bad
    /// value is as fatal to a send as a bad password is to the wallet:
    /// the error rides along in the state and every spend refuses with
    /// it, rather than silently running uncapped.
    caps: Result<wallet::SpendCaps, String>,
    /// Optional destination address allowlist for `send`. Misconfiguration
    /// refuses every send loudly.
    allowlist: Result<Option<HashSet<String>>, String>,
    /// Optional minimum seconds between broadcast sends.
    cooldown_secs: Result<Option<u64>, String>,
    /// Unix timestamp of the most recent broadcast send in this process.
    last_send_unix: Option<u64>,
    /// Optional JSONL audit log path.
    audit_log: Option<PathBuf>,
    swaps: SwapRouter,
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
    /// Swap rail: "cyphergoat" (default, a non-custodial aggregator
    /// ranking partners) or "ghostswap" (the direct counterparty,
    /// which holds the deposit during the swap). "ghost" also works.
    #[serde(default)]
    rail: Option<String>,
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
    /// Swap rail: "cyphergoat" (default) or "ghostswap".
    #[serde(default)]
    rail: Option<String>,
    /// Where the bought coin is paid out. Defaults to this wallet's
    /// address, which is the whole point of swapping here.
    #[serde(default)]
    payout_address: Option<String>,
    /// Pin a provider from `quote_swap`. CypherGoat rail only:
    /// GhostSwap is a single counterparty, so there is no choice to
    /// pin, and setting this on that rail is refused.
    #[serde(default)]
    provider: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct SwapStatusParams {
    /// Order id returned by `create_swap`. Omit to list the saved recent
    /// orders instead.
    #[serde(default)]
    order_id: Option<String>,
    /// Rail of `order_id`: "cyphergoat" (default) or "ghostswap". Only
    /// applies when `order_id` is set.
    #[serde(default)]
    rail: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct ListTransactionsParams {
    /// Rows to return, newest first. Defaults to 50, capped at 500.
    #[serde(default)]
    limit: Option<u32>,
    /// Only one direction: "in" or "out". Omit for both.
    #[serde(default)]
    kind: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct SendParams {
    /// Destination Monero address.
    address: String,
    /// Amount in XMR as a decimal string, e.g. "0.5".
    amount: String,
    /// Optional source address: empty/`all` spends every address (change
    /// to main), `main` spends only main, `3` is account 0 subaddress 3,
    /// `1/12` is account 1 subaddress 12. Change returns to the source.
    #[serde(default)]
    from: Option<String>,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct TxKeyParams {
    /// Transaction hash (64 hex characters) of a send this wallet built.
    txid: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct CheckTxKeyParams {
    /// Transaction hash (64 hex characters).
    txid: String,
    /// Per-transaction secret key (64 hex characters) given by the sender.
    tx_key: String,
    /// Monero address the payment was sent to.
    address: String,
}

#[derive(Debug, Deserialize, schemars::JsonSchema)]
struct ValidateAddressParams {
    /// Monero address to validate.
    address: String,
    /// Optional expected network: "mainnet", "stagenet", or "testnet".
    /// Defaults to this wallet's network when a wallet is loaded.
    #[serde(default)]
    network: Option<String>,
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

/// Sync, but never let a sync failure hide the data: the caller adds
/// the error to the result alongside whatever the wallet already knows,
/// the same bargain `get_balance` makes. Returns the error, if any.
async fn sync_lenient(s: &mut Session) -> Option<String> {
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

fn clamp_limit(limit: Option<u32>) -> usize {
    usize::try_from(limit.unwrap_or(50).clamp(1, 500)).unwrap_or(50)
}

/// The gate every wallet read tool checks before touching the session.
/// The refusal names the variable so an operator can fix it without
/// reading source.
fn reads_refusal(reads: bool) -> Option<String> {
    (!reads).then(|| {
        format!(
            "wallet reads are disabled — set {MCP_READS_ENV}=1 in the server environment to enable them"
        )
    })
}

fn parse_hash32(s: &str, what: &str) -> Result<[u8; 32], String> {
    let bytes = hex::decode(s.trim()).map_err(|_| format!("the {what} must be 32 bytes of hex"))?;
    bytes
        .try_into()
        .map_err(|_| format!("the {what} must be 32 bytes of hex"))
}

fn parse_kind(kind: &Option<String>) -> Result<Option<wallet::EntryKind>, String> {
    match kind.as_deref().map(str::trim).map(str::to_lowercase) {
        None => Ok(None),
        Some(k) if k.is_empty() => Ok(None),
        Some(k) if k == "in" => Ok(Some(wallet::EntryKind::In)),
        Some(k) if k == "out" => Ok(Some(wallet::EntryKind::Out)),
        Some(k) => Err(format!("kind must be \"in\" or \"out\", not {k:?}")),
    }
}

/// Newest-first ordering, the TUI's: a pending send (height 0) is the
/// newest thing that happened even though it has no block time yet.
fn time_key(h: &wallet::HistoryEntry) -> u64 {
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
fn caps_json(caps: &Result<wallet::SpendCaps, String>) -> serde_json::Value {
    match caps {
        Ok(c) => serde_json::json!({
            "max_send_xmr": c.per_send.map(wallet::format_xmr_short),
            "daily_cap_xmr": c.daily.map(wallet::format_xmr_short),
        }),
        Err(e) => serde_json::json!({ "error": e }),
    }
}

fn entry_json(w: &wallet::OpenWallet, h: &wallet::HistoryEntry) -> serde_json::Value {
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

#[tool_router]
impl XmrForAgents {
    async fn new() -> Self {
        // The swap client works with no wallet at all, so build it first
        // and let a wallet failure stay contained.
        swap::load_key_from_dotenv();
        let swaps = SwapRouter::from_env();
        let session = Session::from_env().await;
        let caps = wallet::SpendCaps::from_env();
        let allowlist = load_allowlist_from_env();
        let cooldown_secs = load_cooldown_from_env();
        let audit_log = load_audit_log_from_env();
        let reads = reads_enabled();
        Self {
            state: Arc::new(Mutex::new(State {
                session,
                reads,
                caps,
                allowlist,
                cooldown_secs,
                last_send_unix: None,
                audit_log,
                swaps,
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
        if let Some(e) = reads_refusal(st.reads) {
            return failed(e);
        }
        if let Err(e) = &st.session {
            return failed(format!("wallet unavailable: {e}"));
        }
        // Rendered before the mutable session borrow below.
        let caps = caps_json(&st.caps);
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
            "caps": caps,
            "balance_xmr": wallet::format_xmr_short(s.balance()),
            "unlocked_xmr": wallet::format_xmr_short(s.unlocked_balance()),
            "scanned_height": scanned,
            "chain_height": tip,
            "synced": tip > 0 && !partial && scanned >= tip,
            "partial": partial,
            "new_outputs": new_outputs,
        });
        if let Some(e) = sync_error {
            out["sync_error"] = serde_json::Value::String(e);
        }
        json_result(out)
    }

    #[tool(
        description = "Report this wallet's main Monero address. Deterministic from the keys: no sync, no network, so it answers even when the daemon is down."
    )]
    async fn get_address(
        &self,
        Parameters(_): Parameters<NoParams>,
    ) -> Result<CallToolResult, McpError> {
        let st = self.state.lock().await;
        if let Some(e) = reads_refusal(st.reads) {
            return failed(e);
        }
        if let Err(e) = &st.session {
            return failed(format!("wallet unavailable: {e}"));
        }
        let s = st.session.as_ref().expect("checked just above");
        json_result(serde_json::json!({
            "address": s.address(),
            "network": session::network_name(s.network),
            "caps": caps_json(&st.caps),
        }))
    }

    #[tool(
        description = "List every address this wallet can receive on: the main address, then subaddresses 0/1.. up to the highest one handed out or already used on chain. Each entry carries its label (\"main\", \"sub 3 rent\") and unspent balance. Syncs first (bounded) so balances and the used range are current; a sync failure is reported alongside the last-known data rather than instead of it."
    )]
    async fn list_addresses(
        &self,
        Parameters(_): Parameters<NoParams>,
    ) -> Result<CallToolResult, McpError> {
        let mut st = self.state.lock().await;
        if let Some(e) = reads_refusal(st.reads) {
            return failed(e);
        }
        if let Err(e) = &st.session {
            return failed(format!("wallet unavailable: {e}"));
        }
        let s = st.session.as_mut().expect("checked just above");
        let sync_error = sync_lenient(s).await;

        let w = &s.wallet;
        // Balances only name addresses holding unspent coins; the list
        // itself runs to the highest index handed out or used, which
        // is the range a caller choosing where to be paid needs.
        let holdings: std::collections::HashMap<(u32, u32), u64> = w
            .address_balances()
            .into_iter()
            .map(|b| (b.subaddress.unwrap_or((0, 0)), b.amount))
            .collect();
        let top = w
            .known_subaddresses()
            .max(holdings.keys().map(|&(_, m)| m).max().unwrap_or(0));

        let mut rows = Vec::with_capacity((top as usize) + 1);
        let push = |account: u32, minor: u32, rows: &mut Vec<serde_json::Value>| {
            let index = (minor > 0).then_some((account, minor));
            let name = w.label_of(index).map(str::to_string);
            rows.push(serde_json::json!({
                "label": wallet::sub_label_named(index, name.as_deref()),
                "account": account,
                "minor": minor,
                "address": w.address_for(index).unwrap_or_default(),
                "name": name,
                "balance_xmr": wallet::format_xmr_short(
                    holdings.get(&(account, minor)).copied().unwrap_or(0)
                ),
            }));
        };
        push(0, 0, &mut rows);
        for minor in 1..=top {
            push(0, minor, &mut rows);
        }

        let mut out = serde_json::json!({
            "network": session::network_name(s.network),
            "known_subaddresses": top,
            "partial": s.wallet.is_partial(),
            "scanned_height": s.wallet.scanned,
            "chain_height": s.tip,
            "addresses": rows,
        });
        if let Some(e) = sync_error {
            out["sync_error"] = serde_json::Value::String(e);
        }
        json_result(out)
    }

    #[tool(
        description = "Hand out the next subaddress on account 0 and return it. The cursor moves and the wallet file is saved immediately, so the same address is never handed to two payers. Syncs first so an index already used on chain (by another wallet) is not reissued. Normally free; past the scanned lookahead the range widens and the scan cursor rewinds to the restore height (\"widened\": true) — call get_balance to catch up before relying on balances."
    )]
    async fn new_subaddress(
        &self,
        Parameters(_): Parameters<NoParams>,
    ) -> Result<CallToolResult, McpError> {
        let mut st = self.state.lock().await;
        if let Some(e) = reads_refusal(st.reads) {
            return failed(e);
        }
        if let Err(e) = &st.session {
            return failed(format!("wallet unavailable: {e}"));
        }
        let s = st.session.as_mut().expect("checked just above");
        let sync_error = sync_lenient(s).await;

        let before = s.wallet.subaddress_lookahead;
        let (account, minor) = s.wallet.new_subaddress();
        let widened = s.wallet.subaddress_lookahead != before;
        let index = Some((account, minor));
        let name = s.wallet.label_of(index).map(str::to_string);
        let mut out = serde_json::json!({
            "address": s.wallet.address_for(index).unwrap_or_default(),
            "label": wallet::sub_label_named(index, name.as_deref()),
            "account": account,
            "minor": minor,
            "name": name,
            "widened": widened,
            // Only present when the widening rewound the scan.
            "rescanned_from": widened.then_some(s.wallet.restore_height),
        });
        // Saved at once, widened or not: a payer told 0/3 must be told
        // the same thing tomorrow, and the next payer must not get it.
        if let Err(e) = wallet::save(&s.wallet) {
            out["save_error"] = serde_json::Value::String(format!(
                "address issued but the wallet file was not saved: {e}"
            ));
        }
        if let Some(e) = sync_error {
            out["sync_error"] = serde_json::Value::String(e);
        }
        json_result(out)
    }

    #[tool(
        description = "List transactions newest first (pending sends first), with direction, amount, height, time, label, note, fee when this wallet built the send, and the subaddress involved. limit defaults to 50 and caps at 500; kind narrows to \"in\" or \"out\". Syncs first (bounded); a sync failure is reported alongside the last-known history."
    )]
    async fn list_transactions(
        &self,
        Parameters(p): Parameters<ListTransactionsParams>,
    ) -> Result<CallToolResult, McpError> {
        let kind = match parse_kind(&p.kind) {
            Ok(k) => k,
            Err(e) => return failed(e),
        };
        let limit = clamp_limit(p.limit);

        let mut st = self.state.lock().await;
        if let Some(e) = reads_refusal(st.reads) {
            return failed(e);
        }
        if let Err(e) = &st.session {
            return failed(format!("wallet unavailable: {e}"));
        }
        let s = st.session.as_mut().expect("checked just above");
        let sync_error = sync_lenient(s).await;

        let w = &s.wallet;
        let mut entries: Vec<&wallet::HistoryEntry> = w
            .history
            .iter()
            .filter(|h| kind.is_none_or(|k| h.kind == k))
            .collect();
        // The TUI's order: pending first, then newest block time, then
        // height, tx hash last so equal rows never swap between calls.
        entries.sort_by(|a, b| {
            time_key(b)
                .cmp(&time_key(a))
                .then(b.height.cmp(&a.height))
                .then(a.tx_hash.cmp(&b.tx_hash))
        });
        let total = entries.len();
        let rows: Vec<serde_json::Value> = entries
            .iter()
            .take(limit)
            .map(|h| entry_json(w, h))
            .collect();

        let mut out = serde_json::json!({
            "total": total,
            "returned": rows.len(),
            "partial": w.is_partial(),
            "scanned_height": w.scanned,
            "chain_height": s.tip,
            "transactions": rows,
        });
        if let Some(e) = sync_error {
            out["sync_error"] = serde_json::Value::String(e);
        }
        json_result(out)
    }

    #[tool(
        description = "Return this wallet's private keys: main address, network, view key, spend key (null for a watch-only wallet), and view_only. No sync or network. Sensitive: the spend key moves funds and the view key sees every payment, so call only when the owner asked for a key export and never repeat the output in logs."
    )]
    async fn get_keys(
        &self,
        Parameters(_): Parameters<NoParams>,
    ) -> Result<CallToolResult, McpError> {
        let st = self.state.lock().await;
        if let Some(e) = reads_refusal(st.reads) {
            return failed(e);
        }
        if let Err(e) = &st.session {
            return failed(format!("wallet unavailable: {e}"));
        }
        let s = st.session.as_ref().expect("checked just above");
        let view_only = s.wallet.keys.is_view_only();
        json_result(serde_json::json!({
            "address": s.address(),
            "network": session::network_name(s.network),
            "view_key": s.wallet.keys.view_hex().to_string(),
            "spend_key": (!view_only).then(|| s.wallet.keys.spend_hex().to_string()),
            "view_only": view_only,
            "warning": if view_only {
                "watch-only wallet: spend_key is null and key images cannot be exported from it"
            } else {
                "private keys: anyone with spend_key can move the funds and anyone with view_key can see every payment"
            },
        }))
    }

    #[tool(
        description = "Return the per-transaction secret key for a transaction this wallet built, so a recipient can verify the payment. txid is the 64-hex transaction hash. No sync. Only outgoing sends made by this wallet have a tx key; incoming payments return an error because only the sender knew the key."
    )]
    async fn get_tx_key(
        &self,
        Parameters(p): Parameters<TxKeyParams>,
    ) -> Result<CallToolResult, McpError> {
        let st = self.state.lock().await;
        if let Some(e) = reads_refusal(st.reads) {
            return failed(e);
        }
        if let Err(e) = &st.session {
            return failed(format!("wallet unavailable: {e}"));
        }
        let hash = match parse_hash32(&p.txid, "transaction id") {
            Ok(h) => h,
            Err(e) => return failed(e),
        };
        let s = st.session.as_ref().expect("checked just above");
        let Some(tx_key) = s.wallet.tx_key_hex(&hash) else {
            return failed(
                "no tx key for this transaction — only sends this wallet built store one, and incoming payments have none",
            );
        };
        let mut out = serde_json::json!({
            "tx_hash": hex::encode(hash),
            "tx_key": tx_key,
            "usage": "give the recipient <txid> <tx_key> <address>; they can verify the payment without this wallet",
        });
        if let Some(h) = s.wallet.history.iter().find(|h| h.tx_hash == hash) {
            out["transaction"] = entry_json(&s.wallet, h);
        }
        json_result(out)
    }

    #[tool(
        description = "Verify a payment proof: check that tx_key and address really paid an amount in transaction txid, without the sender's wallet. Re-derives the outputs and opens the chain's commitments, so a wrong key cannot invent an amount. Returns the amount in XMR, height (null while pending), confirmations, pending, address and network. Needs a connected daemon."
    )]
    async fn check_tx_key(
        &self,
        Parameters(p): Parameters<CheckTxKeyParams>,
    ) -> Result<CallToolResult, McpError> {
        let st = self.state.lock().await;
        if let Some(e) = reads_refusal(st.reads) {
            return failed(e);
        }
        if let Err(e) = &st.session {
            return failed(format!("wallet unavailable: {e}"));
        }
        let hash = match parse_hash32(&p.txid, "transaction id") {
            Ok(h) => h,
            Err(e) => return failed(e),
        };
        // Snapshot what the network call needs and drop the lock: a slow
        // node must not block every other tool while this waits.
        let (daemon, daemon_url, network, network_name) = {
            let s = st.session.as_ref().expect("checked just above");
            (
                s.daemon.clone(),
                s.daemon_url.clone(),
                s.network,
                session::network_name(s.network),
            )
        };
        drop(st);
        let tx_hash = hex::encode(hash);
        let res = match wallet::check_tx_key(
            &daemon,
            &daemon_url,
            &tx_hash,
            p.tx_key.trim(),
            p.address.trim(),
            network,
        )
        .await
        {
            Ok(r) => r,
            Err(e) => return failed(e),
        };
        json_result(serde_json::json!({
            "tx_hash": tx_hash,
            "address": p.address.trim(),
            "network": network_name,
            "amount_xmr": wallet::format_xmr_short(res.amount),
            "height": res.height,
            "confirmations": res.confirmations,
            "pending": res.height.is_none(),
        }))
    }

    #[tool(
        description = "Quote a swap into or out of XMR. Default rail cyphergoat: a non-custodial aggregator — lists the providers behind the best rate with each one's identity-verification level, so the caller can weigh KYC risk before committing. Rail ghostswap: GhostSwap directly, a single counterparty that holds the deposit during the swap; its one quote is the answer and its level is 'may ask'. A level is a rating, not a promise. Read-only: creates nothing."
    )]
    async fn quote_swap(
        &self,
        Parameters(p): Parameters<QuoteParams>,
    ) -> Result<CallToolResult, McpError> {
        // Caller-controlled validation before the lock, as in `send`.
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
        let rail = match swap::parse_rail(p.rail.as_deref()) {
            Ok(r) => r,
            Err(e) => return failed(e),
        };
        let st = self.state.lock().await;
        if let Err(e) = st.swaps.require_ready(rail) {
            return failed(e);
        }
        let rate = match st
            .swaps
            .quote(
                rail,
                &from,
                &to,
                &swap::ticker_net(&from),
                &swap::ticker_net(&to),
                p.amount,
                swap::RateMode::Floating,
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
            "rail": rail.name(),
            "quotes": quotes,
            "note": SwapRouter::note(rail),
        }))
    }

    #[tool(
        description = "Create a swap on the chosen rail (default cyphergoat) and return the deposit address and the exact amount to send. The swap only advances once funds are sent to that address, so the result is an instruction, not a completed trade. On the ghostswap rail, provider must be omitted: GhostSwap is the single counterparty, there is no provider to pin."
    )]
    async fn create_swap(
        &self,
        Parameters(p): Parameters<CreateSwapParams>,
    ) -> Result<CallToolResult, McpError> {
        // Caller-controlled validation before the lock, as in `send`.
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
        let rail = match swap::parse_rail(p.rail.as_deref()) {
            Ok(r) => r,
            Err(e) => return failed(e),
        };
        // GhostSwap is a direct counterparty with no provider to pin:
        // refuse it here — before the lock and before any network call — rather
        // than silently ignoring it once a quote is already half-made.
        if rail != Rail::CypherGoat && p.provider.as_deref().is_some_and(|s| !s.trim().is_empty()) {
            return failed(format!(
                "provider only applies to the cyphergoat rail — {} is a single counterparty, omit provider",
                rail.name()
            ));
        }
        let st = self.state.lock().await;
        if let Err(e) = st.swaps.require_ready(rail) {
            return failed(e);
        }

        // Payout defaults to this wallet when `payout_address` is omitted.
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
            .swaps
            .quote(
                rail,
                &from,
                &to,
                &swap::ticker_net(&from),
                &swap::ticker_net(&to),
                p.amount,
                swap::RateMode::Floating,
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
            .swaps
            .create(
                rail,
                &rate.trade_id,
                &from,
                &to,
                &swap::ticker_net(&from),
                &swap::ticker_net(&to),
                rate.amount_from,
                &payout,
                &provider,
                rate.rate_mode,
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
            "rail": rail.name(),
            "note": SwapRouter::note(rail),
        }))
    }

    #[tool(
        description = "Read a swap's status. With order_id, ask the rail that made the order (cyphergoat default, or ghostswap) for its live status. Without order_id, list the recent orders saved by the TUI (newest first; metadata only — no addresses; empty when /set swap-save is off). Read-only: creates nothing and changes no saved order."
    )]
    async fn swap_status(
        &self,
        Parameters(p): Parameters<SwapStatusParams>,
    ) -> Result<CallToolResult, McpError> {
        let id = p
            .order_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        match id {
            Some(id) => {
                let rail = match swap::parse_rail(p.rail.as_deref()) {
                    Ok(r) => r,
                    Err(e) => return failed(e),
                };
                let st = self.state.lock().await;
                if let Err(e) = st.swaps.require_ready(rail) {
                    return failed(e);
                }
                match st.swaps.status(rail, id).await {
                    Ok(trade) => json_result(serde_json::json!({
                        "order_id": trade.trade_id,
                        "rail": rail.name(),
                        "status": trade.status.as_str(),
                        "status_label": trade.status.label(),
                        "done": trade.status.done(),
                        "from": trade.ticker_from,
                        "to": trade.ticker_to,
                        "amount_from": trade.amount_from,
                        "amount_to": trade.amount_to,
                        "provider": trade.provider,
                        "deposit_address": trade.deposit_addr,
                    })),
                    Err(e) => failed(format!("status failed: {e}")),
                }
            }
            None => {
                if p.rail.as_deref().is_some_and(|s| !s.trim().is_empty()) {
                    return failed(
                        "rail only applies with order_id — omit it to list saved orders",
                    );
                }
                let enabled = swap::swap_save_enabled();
                let saved = self
                    .state
                    .lock()
                    .await
                    .session
                    .as_ref()
                    .map(|s| s.wallet.swap_history.clone())
                    .unwrap_or_default();
                let orders: Vec<serde_json::Value> = saved
                    .iter()
                    .map(|o| {
                        serde_json::json!({
                            "order_id": o.trade_id,
                            "rail": o.rail.name(),
                            "rate_mode": o.rate_mode.as_str(),
                            "status": o.status.as_str(),
                            "status_label": o.status.label(),
                            "done": o.status.done(),
                            "from": o.ticker_from,
                            "to": o.ticker_to,
                            "amount_from": o.amount_from,
                            "amount_to": o.amount_to,
                            "created_at": o.created_at,
                        })
                    })
                    .collect();
                json_result(serde_json::json!({
                    "saving": if enabled { "on" } else { "off" },
                    "orders": orders,
                    "note": if enabled {
                        "Saved orders are metadata only: no addresses are stored. /set swap-save off clears them and stops saving."
                    } else {
                        "Saved orders are off — no orders are kept on disk."
                    },
                }))
            }
        }
    }

    #[tool(
        description = "Validate a Monero address locally (base58 checksum, network, and address type: standard, subaddress, or integrated). Read-only, no sync, no network, and works even when wallet reads are disabled."
    )]
    async fn validate_address(
        &self,
        Parameters(p): Parameters<ValidateAddressParams>,
    ) -> Result<CallToolResult, McpError> {
        let trimmed = p.address.trim();
        let expected_net = match p
            .network
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            Some(n) => match parse_network_name(n) {
                Ok(net) => Some(net),
                Err(e) => return failed(e),
            },
            None => {
                let st = self.state.lock().await;
                st.session.as_ref().ok().map(|s| s.network)
            }
        };

        match MoneroAddress::from_str_with_unchecked_network(trimmed) {
            Ok(parsed) => {
                let net = parsed.network();
                let kind = match parsed.kind() {
                    AddressType::Legacy
                    | AddressType::Featured {
                        subaddress: false,
                        payment_id: None,
                        ..
                    } => "standard",
                    AddressType::Subaddress
                    | AddressType::Featured {
                        subaddress: true, ..
                    } => "subaddress",
                    AddressType::LegacyIntegrated(_)
                    | AddressType::Featured {
                        payment_id: Some(_),
                        ..
                    } => "integrated",
                };
                let mut out = serde_json::json!({
                    "valid": true,
                    "network": session::network_name(net),
                    "kind": kind,
                });
                if let Some(exp) = expected_net {
                    out["expected_network"] =
                        serde_json::Value::String(session::network_name(exp).to_string());
                    out["network_matches"] = serde_json::Value::Bool(net == exp);
                }
                json_result(out)
            }
            Err(e) => json_result(serde_json::json!({
                "valid": false,
                "error": e.to_string(),
            })),
        }
    }

    #[tool(
        description = "Send XMR from this wallet. Optional from selects the source (empty/all = whole wallet with change to main; main = main address only; N = account 0 subaddress N; account/minor for another account); change returns to the source. The amount is checked against the server's spend caps, optional address allowlist, and optional send cooldown before anything is synced, then the wallet syncs so the 10-block spend lock is evaluated against the current tip, and the transaction is built, signed, published and persisted. Returns the transaction hash."
    )]
    async fn send(
        &self,
        Parameters(p): Parameters<SendParams>,
    ) -> Result<CallToolResult, McpError> {
        let audit_args = serde_json::json!({
            "address": p.address.trim(),
            "amount": p.amount,
            "from": p.from,
        });
        let result = self.send_inner(p).await;
        let audit_path = self.state.lock().await.audit_log.clone();
        write_audit(audit_path.as_deref(), "send", audit_args, &result);
        result
    }
}

impl XmrForAgents {
    async fn send_inner(&self, p: SendParams) -> Result<CallToolResult, McpError> {
        // Validate everything caller-controlled before taking the
        // state lock, so a malformed call never queues behind a sync.
        let amount = match wallet::parse_xmr(&p.amount) {
            Ok(a) => a,
            Err(e) => return failed(format!("bad amount: {e}")),
        };
        let source = match p.from.as_deref() {
            None => wallet::SendSource::Aggregate,
            Some(spec) => match wallet::SendSource::parse(spec) {
                Ok(s) => s,
                Err(e) => return failed(format!("bad from: {e}")),
            },
        };
        let dest = p.address.trim();
        let parsed_dest = match MoneroAddress::from_str_with_unchecked_network(dest) {
            Ok(addr) => addr,
            Err(e) => return failed(format!("bad destination address: {e}")),
        };
        let dest_canonical = parsed_dest.to_string();

        let mut st = self.state.lock().await;
        if let Err(e) = &st.session {
            return failed(format!("wallet unavailable: {e}"));
        }
        // Validate destination network against the open wallet before any
        // policy checks or daemon work.
        let wallet_net = st.session.as_ref().expect("checked just above").network;
        if parsed_dest.network() != wallet_net {
            return failed(format!(
                "bad destination address: expected {} address, got {}",
                session::network_name(wallet_net).to_lowercase(),
                session::network_name(parsed_dest.network()).to_lowercase(),
            ));
        }
        // Fail closed if XMRTUI_AUDIT_LOG is configured and cannot be
        // opened/tightened to 0600 before any spend or sync proceeds.
        if let Err(e) = verify_audit_log(st.audit_log.as_deref()) {
            return failed(format!("send refused: {e}"));
        }
        // Check allowlist, cooldown, and spend caps before any sync:
        // a refusal costs no daemon work, and misconfiguration refuses
        // loudly instead of failing open.
        match &st.allowlist {
            Err(e) => return failed(format!("address allowlist misconfigured: {e}")),
            Ok(Some(allowed)) if !allowed.contains(&dest_canonical) => {
                return failed(format!(
                    "send refused: destination address is not in {ALLOWLIST_ENV} / {ALLOWLIST_FILE_ENV}"
                ));
            }
            Ok(_) => {}
        }
        let cooldown = match &st.cooldown_secs {
            Ok(c) => *c,
            Err(e) => return failed(format!("send cooldown misconfigured: {e}")),
        };
        let caps = match &st.caps {
            Ok(c) => *c,
            Err(e) => return failed(format!("spend caps misconfigured: {e}")),
        };
        let now = wallet::now_unix();
        let last_send = st.last_send_unix;
        let retain_secs = wallet::SPEND_WINDOW_SECS.max(cooldown.unwrap_or(0));
        let s = st.session.as_mut().expect("checked just above");
        let ledger = match SpendLedger::for_wallet(&s.wallet.file) {
            Ok(l) => l,
            Err(e) => return failed(format!("send refused: {e}")),
        };
        let reservation_id =
            match ledger.reserve(caps, cooldown, last_send, &s.wallet.history, amount, now) {
                Ok(id) => id,
                Err(e) => return failed(format!("send refused: {e}")),
            };

        if let Err(e) = s.sync(SCAN_BATCH, SCAN_BATCHES).await {
            if let Err(rel_err) = ledger.release(&reservation_id, wallet::now_unix(), retain_secs) {
                eprintln!("xmrtui-mcp: failed to release spend reservation: {rel_err}");
            }
            return failed(format!("sync before send failed: {e}"));
        }
        let history_len_before = s.wallet.history.len();
        // Bounded like the sync that precedes it: the daemon calls in
        // a send are quick, and a hung one must not hold the state
        // lock (and every other tool) forever. A timeout here cannot
        // have broadcast — publishing is the daemon call that answers
        // last — so the agent can simply retry.
        let sent = tokio::time::timeout(
            std::time::Duration::from_secs(120),
            s.send_from(&dest_canonical, amount, source),
        )
        .await;
        let res = match sent {
            Ok(Ok(r)) => r,
            Ok(Err(e)) => {
                // If send_draft broadcast and recorded a new outgoing row
                // before wallet::save failed, commit that broadcast instead
                // of releasing the reservation.
                if let Some(new_out) = s.wallet.history[history_len_before..]
                    .iter()
                    .find(|h| h.kind == wallet::EntryKind::Out)
                {
                    let commit_ts = wallet::now_unix();
                    if let Err(c_err) = ledger.commit(
                        &reservation_id,
                        new_out.tx_hash,
                        new_out.amount,
                        new_out.fee.unwrap_or(0),
                        commit_ts,
                        retain_secs,
                    ) {
                        eprintln!("xmrtui-mcp: failed to commit spend reservation: {c_err}");
                    }
                    st.last_send_unix = Some(commit_ts);
                } else if let Err(rel_err) =
                    ledger.release(&reservation_id, wallet::now_unix(), retain_secs)
                {
                    eprintln!("xmrtui-mcp: failed to release spend reservation: {rel_err}");
                }
                return failed(format!("send failed: {e}"));
            }
            Err(_) => {
                if let Err(rel_err) =
                    ledger.release(&reservation_id, wallet::now_unix(), retain_secs)
                {
                    eprintln!("xmrtui-mcp: failed to release spend reservation: {rel_err}");
                }
                return failed(
                    "send timed out after 120s — nothing was broadcast; retry".to_string(),
                );
            }
        };
        let commit_ts = wallet::now_unix();
        if let Err(c_err) = ledger.commit(
            &reservation_id,
            res.tx_hash,
            amount,
            res.fee,
            commit_ts,
            retain_secs,
        ) {
            eprintln!("xmrtui-mcp: failed to commit spend reservation: {c_err}");
        }
        st.last_send_unix = Some(commit_ts);

        json_result(serde_json::json!({
            "tx_hash": hex::encode(res.tx_hash),
            "sent_xmr": wallet::format_xmr_short(amount),
            "inputs": res.n_inputs,
            "inputs_total_xmr": wallet::format_xmr_short(res.inputs_sum),
            "change_plus_fee_xmr": wallet::format_xmr_short(
                res.inputs_sum.saturating_sub(amount)
            ),
            "source": source.label(),
        }))
    }
}

#[tool_handler(
    name = "xmrtui",
    instructions = "A private Monero wallet and a non-custodial CypherGoat swap rail, plus a GhostSwap rail (rail: \"ghostswap\" on quote_swap/create_swap, needs GHOSTSWAP_PUBLIC_KEY and GHOSTSWAP_SECRET; GhostSwap is the counterparty and holds the deposit mid-swap, unlike CypherGoat which holds nothing). Wallet read tools (get_balance, get_address, list_addresses, list_transactions, new_subaddress, get_keys, get_tx_key, check_tx_key) are disabled unless the owner set XMRTUI_MCP_READS=1, and must not be called repeatedly to build a profile of the wallet; get_keys exposes private keys and must only be called when the owner asked for a key export. quote_swap and swap_status are read-only and need no such opt-in. swap_status lists saved orders (metadata only, empty when /set swap-save is off) or checks one live by order_id. create_swap creates an order that funds a deposit address; send moves real XMR and cannot be undone. send is bounded by owner-set caps (XMRTUI_MAX_SEND per send, XMRTUI_DAILY_CAP per rolling 24h, broadcast sends only) and REFUSES ALL sends when neither cap is set unless the owner set XMRTUI_ALLOW_UNCAPPED_SEND=1: get_balance reports them under caps, and a send over a cap (or with no caps) is refused with an error naming it — plan amounts around the caps rather than retrying larger sends."
)]
impl ServerHandler for XmrForAgents {}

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
    let server = XmrForAgents::new().await;
    let service = server.serve(stdio()).await?;
    service.waiting().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use monero_address::Network;
    use std::path::PathBuf;
    use xmrtui_core::wallet::{EntryKind, HistoryEntry, Keys, OpenWallet};

    static UNIQUE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

    /// The wallet2 vector the core suite restores from: a real seed, so
    /// derived addresses are real addresses, on stagenet only.
    const VECTOR_WORDS: &str = "washing thirsty occur lectures tuesday fainted toxic adapt \
        abnormal memoir nylon mostly building shrugged online ember northern \
        ruby woes dauntless boil family illness inroads northern";

    fn entry(
        kind: EntryKind,
        height: u64,
        amount: u64,
        hash: u8,
        subaddress: Option<(u32, u32)>,
        time: u64,
        fee: Option<u64>,
    ) -> HistoryEntry {
        HistoryEntry {
            kind,
            height,
            amount,
            tx_hash: [hash; 32],
            label: format!("row {hash}"),
            subaddress,
            time,
            fee,
            hex: None,
            note: (hash == 3).then(|| "for the rent".to_string()),
        }
    }

    /// An agent pointed at a wallet whose daemon died after connecting:
    /// the seed wallet saved to a temp file, three history rows (one
    /// pending send, one receipt on a chain-used subaddress, one dated
    /// send) and a label, behind a session whose daemon handle points
    /// at a port nothing listens on any more. `sync` therefore fails
    /// fast and the tools must still answer from what the file knows.
    async fn agent() -> (XmrForAgents, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "xmrtui-mcp-{}-{}",
            std::process::id(),
            UNIQUE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let mut w = OpenWallet::new(
            Keys::from_seed_words(VECTOR_WORDS).unwrap(),
            Network::Stagenet,
            1_000_000,
        );
        w.file = dir.join("agent.xmrw");
        w.password = zeroize::Zeroizing::new("pw".to_string());
        w.history
            .push(entry(EntryKind::Out, 0, 100, 1, None, 0, Some(7)));
        w.history.push(entry(
            EntryKind::In,
            1_000_002,
            200,
            2,
            Some((0, 3)),
            100,
            None,
        ));
        w.history
            .push(entry(EntryKind::Out, 1_000_003, 300, 3, None, 200, Some(9)));
        // The dated send above is one this wallet built, so it has a tx key.
        w.tx_keys.insert([3; 32], [0x22; 32]);
        w.set_label(Some((0, 3)), "rent").unwrap();
        wallet::save(&w).unwrap();

        // `Session::open` refuses a daemon that will not connect, so
        // serve its one batch probe a parse-error reply (which the
        // transport records as "batches unsupported" and carries on),
        // then drop every later connection on the floor: the handle is
        // real, and every later request fails inside milliseconds.
        let url = fake_daemon_once().await;
        let daemon = Session::connect(&url).await.unwrap();
        // The in-memory wallet is the session's: a history row's
        // subaddress tag is rebuilt from its outputs on open, and these
        // fixture rows carry none, so opening the file would drop 0/3.
        let lanes = xmrtui_core::wallet::FetchLanes::connect(&url, daemon.clone(), 0).await;
        let session = Session {
            wallet: w,
            daemon,
            lanes,
            network: Network::Stagenet,
            daemon_url: url,
            tip: 0,
        };
        let server = XmrForAgents {
            state: Arc::new(Mutex::new(State {
                session: Ok(session),
                reads: true,
                caps: Ok(wallet::SpendCaps::default()),
                allowlist: Ok(None),
                cooldown_secs: Ok(None),
                last_send_unix: None,
                audit_log: None,
                // Deterministic and keyless, so the ghost refusals below
                // are testable whatever the developer's environment holds.
                swaps: SwapRouter::new(
                    swap::CypherGoat::from_env(),
                    swap::GhostSwap::new(String::new(), String::new()),
                ),
            })),
        };
        (server, dir)
    }

    /// A loopback HTTP fixture: answer the first request (the connect
    /// probe) with a JSON-RPC parse error, then hang up on everything
    /// after. Fresh port per call, so the two tool tests never share a
    /// wallet lock or a listener.
    async fn fake_daemon_once() -> String {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            let mut served_probe = false;
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                if served_probe {
                    let _ = sock.shutdown().await;
                    continue;
                }
                served_probe = true;
                let mut buf = [0u8; 8192];
                let _ =
                    tokio::time::timeout(std::time::Duration::from_secs(2), sock.read(&mut buf))
                        .await;
                let body =
                    r#"{"jsonrpc":"2.0","id":0,"error":{"code":-32700,"message":"Parse error"}}"#;
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(reply.as_bytes()).await;
                let _ = sock.shutdown().await;
            }
        });
        url
    }

    fn text(r: &CallToolResult) -> String {
        match &r.content[0] {
            ContentBlock::Text(t) => t.text.clone(),
            other => panic!("expected text content, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn the_read_tools_answer_without_a_daemon() {
        let (server, dir) = agent().await;

        // get_address: straight from the keys, no daemon round-trip.
        let r = server.get_address(Parameters(NoParams {})).await.unwrap();
        assert!(!r.is_error.unwrap_or(false));
        let v: serde_json::Value = serde_json::from_str(&text(&r)).unwrap();
        let main = v["address"].as_str().expect("address");
        assert_eq!(main.len(), 95, "address: {v}");
        assert!(main.starts_with('5'), "stagenet main address: {main}");
        assert_eq!(v["network"], "Stagenet");

        // list_addresses: main plus 0/1..0/3 (0/3 is used on chain), the
        // label attached, and a sync_error instead of silence.
        let r = server
            .list_addresses(Parameters(NoParams {}))
            .await
            .unwrap();
        let v: serde_json::Value = serde_json::from_str(&text(&r)).unwrap();
        assert_eq!(v["known_subaddresses"], 3);
        assert!(v["sync_error"].is_string(), "got: {v}");
        let rows = v["addresses"].as_array().unwrap();
        assert_eq!(rows.len(), 4);
        assert_eq!(rows[0]["label"], "main");
        assert_eq!(rows[3]["label"], "sub 3 rent");
        assert_eq!(rows[3]["name"], "rent");
        let sub = rows[1]["address"].as_str().unwrap();
        assert_eq!(sub.len(), 95);
        assert!(sub.starts_with('7'), "stagenet subaddress: {sub}");
        // rows[3] is 0/3: labeled, and its neighbor 0/2 differs.
        assert_ne!(rows[1]["address"], rows[2]["address"]);

        // list_transactions: pending first, then newest.
        let r = server
            .list_transactions(Parameters(ListTransactionsParams {
                limit: None,
                kind: None,
            }))
            .await
            .unwrap();
        let v: serde_json::Value = serde_json::from_str(&text(&r)).unwrap();
        assert_eq!(v["total"], 3);
        let txs = v["transactions"].as_array().unwrap();
        assert_eq!(txs[0]["pending"], true);
        assert_eq!(txs[0]["direction"], "out");
        assert_eq!(txs[1]["tx_hash"], hex::encode([3; 32]));
        assert_eq!(txs[1]["note"], "for the rent");
        assert_eq!(txs[1]["fee_xmr"], "0.000000000009");
        assert_eq!(txs[2]["subaddress"], "sub 3 rent");
        assert!(txs[2]["fee_xmr"].is_null());

        // kind narrows, limit caps.
        let r = server
            .list_transactions(Parameters(ListTransactionsParams {
                limit: Some(1),
                kind: Some("in".to_string()),
            }))
            .await
            .unwrap();
        let v: serde_json::Value = serde_json::from_str(&text(&r)).unwrap();
        assert_eq!(v["total"], 1);
        assert_eq!(v["returned"], 1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_new_subaddress_moves_the_cursor_and_saves() {
        let (server, dir) = agent().await;

        let r = server
            .new_subaddress(Parameters(NoParams {}))
            .await
            .unwrap();
        let v: serde_json::Value = serde_json::from_str(&text(&r)).unwrap();
        // 0/3 is used on chain, so the next fresh index is 0/4.
        assert_eq!(v["minor"], 4, "new_subaddress: {v}");
        assert_eq!(v["account"], 0);
        assert_eq!(v["widened"], false);
        assert!(v["rescanned_from"].is_null());
        assert_eq!(v["address"].as_str().unwrap().len(), 95);

        let second = server
            .new_subaddress(Parameters(NoParams {}))
            .await
            .unwrap();
        let v2: serde_json::Value = serde_json::from_str(&text(&second)).unwrap();
        assert_eq!(v2["minor"], 5);
        assert_ne!(v["address"], v2["address"]);

        // The cursor is on disk, not just in memory.
        let reopened = wallet::open(&dir.join("agent.xmrw"), "pw", None).unwrap();
        assert_eq!(reopened.issued_subaddresses(), 5);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn key_export_and_proof_tools_answer_from_the_wallet() {
        let (server, dir) = agent().await;

        // get_keys: same address as get_address, plus both private keys.
        let r = server.get_keys(Parameters(NoParams {})).await.unwrap();
        assert!(!r.is_error.unwrap_or(false), "{}", text(&r));
        let keys: serde_json::Value = serde_json::from_str(&text(&r)).unwrap();
        assert_eq!(keys["network"], "Stagenet");
        assert_eq!(keys["address"].as_str().unwrap().len(), 95);
        assert_eq!(keys["view_key"].as_str().unwrap().len(), 64);
        assert_eq!(keys["spend_key"].as_str().unwrap().len(), 64);
        assert_eq!(keys["view_only"], false);
        assert!(keys["warning"].as_str().unwrap().contains("private keys"));
        let addr = server.get_address(Parameters(NoParams {})).await.unwrap();
        let addr: serde_json::Value = serde_json::from_str(&text(&addr)).unwrap();
        assert_eq!(keys["address"], addr["address"]);

        // get_tx_key: the send the fixture built has one; an incoming row
        // and an unknown hash do not.
        let r = server
            .get_tx_key(Parameters(TxKeyParams {
                txid: hex::encode([3; 32]),
            }))
            .await
            .unwrap();
        assert!(!r.is_error.unwrap_or(false), "{}", text(&r));
        let proof: serde_json::Value = serde_json::from_str(&text(&r)).unwrap();
        assert_eq!(proof["tx_hash"], hex::encode([3; 32]));
        assert_eq!(proof["tx_key"], "22".repeat(32));
        assert_eq!(proof["transaction"]["direction"], "out");
        assert_eq!(proof["transaction"]["amount_xmr"], "0.0000000003");

        let r = server
            .get_tx_key(Parameters(TxKeyParams {
                txid: hex::encode([2; 32]),
            }))
            .await
            .unwrap();
        assert!(r.is_error.unwrap_or(false));
        assert!(text(&r).contains("no tx key"), "{}", text(&r));

        let r = server
            .get_tx_key(Parameters(TxKeyParams {
                txid: "not-hex".to_string(),
            }))
            .await
            .unwrap();
        assert!(r.is_error.unwrap_or(false));
        assert!(text(&r).contains("32 bytes of hex"), "{}", text(&r));

        // check_tx_key validates caller input before touching the daemon.
        // A canonical scalar: one followed by zeros.
        const TX: [u8; 32] = [3; 32];
        const TX_KEY: &str = "0100000000000000000000000000000000000000000000000000000000000000";
        let bad_tx = server
            .check_tx_key(Parameters(CheckTxKeyParams {
                txid: "zz".to_string(),
                tx_key: TX_KEY.to_string(),
                address: "not-an-address".to_string(),
            }))
            .await
            .unwrap();
        assert!(bad_tx.is_error.unwrap_or(false));
        assert!(
            text(&bad_tx).contains("transaction id"),
            "{}",
            text(&bad_tx)
        );

        let bad_key = server
            .check_tx_key(Parameters(CheckTxKeyParams {
                txid: hex::encode(TX),
                tx_key: "zz".to_string(),
                address: "not-an-address".to_string(),
            }))
            .await
            .unwrap();
        assert!(bad_key.is_error.unwrap_or(false));
        assert!(text(&bad_key).contains("tx key"), "{}", text(&bad_key));

        let bad_addr = server
            .check_tx_key(Parameters(CheckTxKeyParams {
                txid: hex::encode(TX),
                tx_key: TX_KEY.to_string(),
                address: "not-an-address".to_string(),
            }))
            .await
            .unwrap();
        assert!(bad_addr.is_error.unwrap_or(false));
        assert!(text(&bad_addr).contains("address"), "{}", text(&bad_addr));

        // Valid-shaped input gets past parsing and dies at the dead
        // daemon's transaction lookup, proving the proof path ran.
        let gone = server
            .check_tx_key(Parameters(CheckTxKeyParams {
                txid: hex::encode(TX),
                tx_key: TX_KEY.to_string(),
                address: keys["address"].as_str().unwrap().to_string(),
            }))
            .await
            .unwrap();
        assert!(gone.is_error.unwrap_or(false));
        assert!(text(&gone).contains("transaction"), "{}", text(&gone));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn get_keys_reports_a_watch_only_wallet() {
        let (server, dir) = agent().await;
        {
            let mut st = server.state.lock().await;
            let s = st.session.as_mut().unwrap();
            let view_only = Keys::from_view_only_hex(&s.wallet.keys.view_hex()).unwrap();
            s.wallet.keys = view_only;
        }
        let r = server.get_keys(Parameters(NoParams {})).await.unwrap();
        assert!(!r.is_error.unwrap_or(false), "{}", text(&r));
        let keys: serde_json::Value = serde_json::from_str(&text(&r)).unwrap();
        assert_eq!(keys["view_only"], true);
        assert!(keys["spend_key"].is_null(), "{keys}");
        assert!(keys["warning"].as_str().unwrap().contains("watch-only"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn wallet_reads_refuse_until_the_owner_opts_in() {
        let (mut server, dir) = agent().await;
        // The fixture defaults to reads on (as `new()` would with
        // XMRTUI_MCP_READS=1); turn them off and every wallet read
        // must refuse before touching the session.
        server.state.lock().await.reads = false;

        let r = server.get_address(Parameters(NoParams {})).await.unwrap();
        assert!(r.is_error.unwrap_or(false));
        assert!(text(&r).contains("XMRTUI_MCP_READS"), "{}", text(&r));

        let r = server.get_balance(Parameters(NoParams {})).await.unwrap();
        assert!(r.is_error.unwrap_or(false));
        assert!(text(&r).contains("XMRTUI_MCP_READS"), "{}", text(&r));

        let r = server
            .list_transactions(Parameters(ListTransactionsParams {
                limit: None,
                kind: None,
            }))
            .await
            .unwrap();
        assert!(r.is_error.unwrap_or(false));
        assert!(text(&r).contains("XMRTUI_MCP_READS"), "{}", text(&r));

        let r = server.get_keys(Parameters(NoParams {})).await.unwrap();
        assert!(r.is_error.unwrap_or(false));
        assert!(text(&r).contains("XMRTUI_MCP_READS"), "{}", text(&r));

        let r = server
            .get_tx_key(Parameters(TxKeyParams {
                txid: hex::encode([3; 32]),
            }))
            .await
            .unwrap();
        assert!(r.is_error.unwrap_or(false));
        assert!(text(&r).contains("XMRTUI_MCP_READS"), "{}", text(&r));

        let r = server
            .check_tx_key(Parameters(CheckTxKeyParams {
                txid: hex::encode([3; 32]),
                tx_key: "22".repeat(32),
                address: "not-an-address".to_string(),
            }))
            .await
            .unwrap();
        assert!(r.is_error.unwrap_or(false));
        assert!(text(&r).contains("XMRTUI_MCP_READS"), "{}", text(&r));

        // The pure gate itself.
        assert!(reads_refusal(false).is_some());
        assert!(reads_refusal(true).is_none());

        let _ = std::fs::remove_dir_all(&dir);
        let _ = &mut server;
    }

    #[test]
    fn bad_kind_and_limits_are_refused_or_capped() {
        assert!(parse_kind(&Some("sideways".to_string())).is_err());
        assert_eq!(
            parse_kind(&Some(" IN ".to_string())).unwrap(),
            Some(EntryKind::In)
        );
        assert_eq!(parse_kind(&None).unwrap(), None);
        assert_eq!(clamp_limit(None), 50);
        assert_eq!(clamp_limit(Some(0)), 1);
        assert_eq!(clamp_limit(Some(99_999)), 500);
    }

    /// Point the fixture server at a cap set, the way startup would
    /// from the environment.
    async fn with_caps(server: &XmrForAgents, caps: wallet::SpendCaps) {
        server.state.lock().await.caps = Ok(caps);
    }

    async fn try_send(server: &XmrForAgents, amount: &str) -> String {
        let valid_stagenet_dest = {
            let st = server.state.lock().await;
            st.session
                .as_ref()
                .unwrap()
                .wallet
                .address_for(Some((0, 1)))
                .unwrap()
        };
        let r = server
            .send(Parameters(SendParams {
                address: valid_stagenet_dest,
                amount: amount.to_string(),
                from: None,
            }))
            .await
            .unwrap();
        assert!(r.is_error.unwrap_or(false), "expected refusal, got {r:?}");
        text(&r)
    }

    #[tokio::test]
    async fn spend_caps_refuse_before_any_sync() {
        let (server, dir) = agent().await;

        // A malformed source is caller-controlled and refused before the
        // state lock or any sync, like a bad amount.
        let bad = server
            .send(Parameters(SendParams {
                address: "somewhere".to_string(),
                amount: "1".to_string(),
                from: Some("nope".to_string()),
            }))
            .await
            .unwrap();
        assert!(bad.is_error.unwrap_or(false), "{bad:?}");
        assert!(text(&bad).contains("bad from"), "{}", text(&bad));

        // The caps are advertised the way an agent reads them.
        let shown = caps_json(&Ok(wallet::SpendCaps {
            per_send: Some(wallet::PICO),
            daily: None,
        }));
        assert_eq!(shown["max_send_xmr"], "1");
        assert!(shown["daily_cap_xmr"].is_null());

        // A cap of zero refuses even dust, naming the variable, and
        // never reaches the dead daemon.
        with_caps(
            &server,
            wallet::SpendCaps {
                per_send: Some(0),
                daily: None,
            },
        )
        .await;
        let msg = try_send(&server, "0.000000000001").await;
        assert!(msg.contains("XMRTUI_MAX_SEND"), "{msg}");

        // Over the per-send cap, refused; at the cap, it gets past
        // the caps and dies at the sync instead (the fake daemon
        // hangs up) — proving the cap, not the wallet, said no above.
        with_caps(
            &server,
            wallet::SpendCaps {
                per_send: Some(wallet::PICO),
                daily: None,
            },
        )
        .await;
        let msg = try_send(&server, "1.5").await;
        assert!(msg.contains("XMRTUI_MAX_SEND"), "{msg}");
        let msg = try_send(&server, "1").await;
        assert!(msg.contains("sync before send failed"), "{msg}");

        // A misconfigured cap refuses every spend loudly rather than
        // silently uncapping.
        server.state.lock().await.caps = Err("XMRTUI_MAX_SEND: bad amount".to_string());
        let msg = try_send(&server, "0.1").await;
        assert!(msg.contains("spend caps misconfigured"), "{msg}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn the_daily_cap_counts_only_broadcast_sends() {
        let (server, dir) = agent().await;
        // 150 pico sent just now (a broadcast still in history); the
        // fixture's older rows sit outside the window.
        {
            let mut st = server.state.lock().await;
            let s = st.session.as_mut().unwrap();
            s.wallet.history.push(entry(
                EntryKind::Out,
                0,
                150,
                9,
                None,
                wallet::now_unix(),
                Some(1),
            ));
        }
        with_caps(
            &server,
            wallet::SpendCaps {
                per_send: None,
                daily: Some(200),
            },
        )
        .await;

        // 150 + 100 > 200: refused by the daily cap.
        let msg = try_send(&server, "0.0000000001").await;
        assert!(msg.contains("XMRTUI_DAILY_CAP"), "{msg}");
        // 150 + 1 fee + 49 = 200 exactly: allowed past the caps (then the
        // dead daemon's sync stops it). The refusal above added no
        // history row, so it consumed none of the allowance.
        let msg = try_send(&server, "0.000000000049").await;
        assert!(msg.contains("sync before send failed"), "{msg}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The ghost rail refuses before any network work: an unknown rail
    /// names itself, a provider pin on the single-counterparty rail is
    /// refused, and a keyless client names the two environment
    /// variables — all as tool-level errors an agent can read.
    #[tokio::test]
    async fn ghost_swap_refusals_happen_before_the_network() {
        let (server, dir) = agent().await;

        let bad = server
            .quote_swap(Parameters(QuoteParams {
                from: "xmr".to_string(),
                to: Some("btc".to_string()),
                amount: 0.1,
                rail: Some("bogus".to_string()),
            }))
            .await
            .unwrap();
        assert!(bad.is_error.unwrap_or(false));
        assert!(text(&bad).contains("bogus"), "{}", text(&bad));

        let no_key = server
            .quote_swap(Parameters(QuoteParams {
                from: "xmr".to_string(),
                to: Some("btc".to_string()),
                amount: 0.1,
                rail: Some("ghostswap".to_string()),
            }))
            .await
            .unwrap();
        assert!(no_key.is_error.unwrap_or(false));
        assert!(
            text(&no_key).contains("GHOSTSWAP_PUBLIC_KEY"),
            "{}",
            text(&no_key)
        );

        let pinned = server
            .create_swap(Parameters(CreateSwapParams {
                from: "xmr".to_string(),
                to: Some("btc".to_string()),
                amount: 0.1,
                rail: Some("ghost".to_string()),
                payout_address: None,
                provider: Some("ChangeNow".to_string()),
            }))
            .await
            .unwrap();
        assert!(pinned.is_error.unwrap_or(false));
        assert!(text(&pinned).contains("provider"), "{}", text(&pinned));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn validate_address_checks_checksum_kind_and_network() {
        let (server, dir) = agent().await;
        // Works even when wallet reads are disabled.
        server.state.lock().await.reads = false;

        let main_addr = {
            let st = server.state.lock().await;
            st.session.as_ref().unwrap().address()
        };

        // Valid stagenet standard address (matches loaded wallet's network).
        let ok = server
            .validate_address(Parameters(ValidateAddressParams {
                address: main_addr.clone(),
                network: None,
            }))
            .await
            .unwrap();
        assert!(!ok.is_error.unwrap_or(false));
        let v: serde_json::Value = serde_json::from_str(&text(&ok)).unwrap();
        assert_eq!(v["valid"], true);
        assert_eq!(v["network"], "Stagenet");
        assert_eq!(v["kind"], "standard");
        assert_eq!(v["network_matches"], true);

        // Explicit wrong network reports network_matches: false.
        let mismatch = server
            .validate_address(Parameters(ValidateAddressParams {
                address: main_addr,
                network: Some("mainnet".to_string()),
            }))
            .await
            .unwrap();
        let v: serde_json::Value = serde_json::from_str(&text(&mismatch)).unwrap();
        assert_eq!(v["valid"], true);
        assert_eq!(v["network_matches"], false);

        // Garbage address returns valid: false.
        let bad = server
            .validate_address(Parameters(ValidateAddressParams {
                address: "not-a-monero-address".to_string(),
                network: None,
            }))
            .await
            .unwrap();
        let v: serde_json::Value = serde_json::from_str(&text(&bad)).unwrap();
        assert_eq!(v["valid"], false);
        assert!(v["error"].is_string());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn allowlist_cooldown_and_audit_log_guard_sends() {
        let (server, dir) = agent().await;
        let main_addr = {
            let st = server.state.lock().await;
            st.session.as_ref().unwrap().address()
        };

        // Parsing: empty -> None, invalid -> Err, file + inline merge.
        assert_eq!(parse_allowlist(None, None).unwrap(), None);
        assert!(parse_allowlist(Some("bogus"), None).is_err());
        let list_file = dir.join("allowlist.txt");
        std::fs::write(&list_file, format!("# comment\n{main_addr}\n")).unwrap();
        let parsed = parse_allowlist(None, list_file.to_str()).unwrap().unwrap();
        assert!(parsed.contains(&main_addr));

        // Wire allowlist + audit log + uncapped spend caps on the server.
        let audit_path = dir.join("audit.jsonl");
        {
            let mut st = server.state.lock().await;
            st.caps = Ok(wallet::SpendCaps {
                per_send: Some(wallet::PICO),
                daily: None,
            });
            st.allowlist = Ok(Some(parsed));
            st.audit_log = Some(audit_path.clone());
        }

        // Non-allowlisted destination is refused before sync and logged.
        let msg = try_send(&server, "0.1").await;
        assert!(msg.contains("XMRTUI_ALLOWLIST"), "{msg}");

        let log = std::fs::read_to_string(&audit_path).unwrap();
        let line: serde_json::Value = serde_json::from_str(log.lines().last().unwrap()).unwrap();
        assert_eq!(line["tool"], "send");
        assert_eq!(line["ok"], false);
        assert!(line["error"].as_str().unwrap().contains("XMRTUI_ALLOWLIST"));

        // Allowlisted destination gets past allowlist, then hits cooldown.
        {
            let mut st = server.state.lock().await;
            st.cooldown_secs = Ok(Some(60));
            st.last_send_unix = Some(wallet::now_unix());
        }
        let r = server
            .send(Parameters(SendParams {
                address: main_addr.clone(),
                amount: "0.1".to_string(),
                from: None,
            }))
            .await
            .unwrap();
        assert!(r.is_error.unwrap_or(false));
        assert!(
            text(&r).contains("XMRTUI_SEND_COOLDOWN_SECS"),
            "{}",
            text(&r)
        );

        // Once cooldown has elapsed, it reaches the dead daemon's sync.
        server.state.lock().await.last_send_unix = Some(wallet::now_unix().saturating_sub(120));
        let r = server
            .send(Parameters(SendParams {
                address: main_addr,
                amount: "0.1".to_string(),
                from: None,
            }))
            .await
            .unwrap();
        assert!(r.is_error.unwrap_or(false));
        assert!(text(&r).contains("sync before send failed"), "{}", text(&r));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn send_validates_destination_address_and_network_up_front() {
        let (server, dir) = agent().await;
        // Configure caps that would normally refuse any send, so we prove
        // invalid destinations are rejected BEFORE policy checks.
        with_caps(
            &server,
            wallet::SpendCaps {
                per_send: Some(0),
                daily: Some(0),
            },
        )
        .await;

        // Syntactically invalid address is rejected immediately.
        let r = server
            .send(Parameters(SendParams {
                address: "not-a-valid-address".to_string(),
                amount: "1".to_string(),
                from: None,
            }))
            .await
            .unwrap();
        assert!(r.is_error.unwrap_or(false));
        assert!(text(&r).contains("bad destination address"), "{}", text(&r));

        // Valid mainnet address is rejected against the stagenet wallet
        // before policy checks run.
        let mainnet_addr = OpenWallet::new(
            Keys::from_seed_words(VECTOR_WORDS).unwrap(),
            Network::Mainnet,
            0,
        )
        .address();
        let r = server
            .send(Parameters(SendParams {
                address: mainnet_addr,
                amount: "1".to_string(),
                from: None,
            }))
            .await
            .unwrap();
        assert!(r.is_error.unwrap_or(false));
        let msg = text(&r);
        assert!(msg.contains("bad destination address"), "{msg}");
        assert!(msg.contains("stagenet"), "{msg}");
        assert!(msg.contains("mainnet"), "{msg}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn audit_log_tightens_permissions_and_fails_closed_on_send() {
        let (server, dir) = agent().await;
        let dest = {
            let st = server.state.lock().await;
            st.session
                .as_ref()
                .unwrap()
                .wallet
                .address_for(Some((0, 1)))
                .unwrap()
        };
        with_caps(
            &server,
            wallet::SpendCaps {
                per_send: Some(wallet::PICO),
                daily: None,
            },
        )
        .await;

        // Pre-existing 0644 audit file is tightened to 0600 on send.
        let audit_path = dir.join("preexisting-audit.jsonl");
        std::fs::write(&audit_path, "").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&audit_path, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        server.state.lock().await.audit_log = Some(audit_path.clone());

        let r = server
            .send(Parameters(SendParams {
                address: dest.clone(),
                amount: "0.1".to_string(),
                from: None,
            }))
            .await
            .unwrap();
        assert!(r.is_error.unwrap_or(false));
        // Reached sync (audit log succeeded), not refused by audit log.
        assert!(text(&r).contains("sync before send failed"), "{}", text(&r));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&audit_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "expected 0600, got {mode:o}");
        }

        // Unwritable audit log path (a directory, or nonexistent parent)
        // refuses send before reaching sync or broadcast.
        server.state.lock().await.audit_log = Some(dir.join("missing-dir").join("audit.jsonl"));
        let r = server
            .send(Parameters(SendParams {
                address: dest,
                amount: "0.1".to_string(),
                from: None,
            }))
            .await
            .unwrap();
        assert!(r.is_error.unwrap_or(false));
        let msg = text(&r);
        assert!(msg.contains("XMRTUI_AUDIT_LOG"), "{msg}");
        assert!(!msg.contains("sync before send failed"), "{msg}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn spend_ledger_enforces_daily_cap_and_cooldown_concurrently_and_releases_failures() {
        let dir = std::env::temp_dir().join(format!(
            "xmrtui-mcp-ledger-{}-{}",
            std::process::id(),
            UNIQUE.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let wallet_path = dir.join("shared.xmrw");

        let now = 1_700_000_000u64;
        let caps = wallet::SpendCaps {
            per_send: None,
            daily: Some(100),
        };

        // Two concurrent contenders racing for 60 pico each against a 100
        // pico daily cap: at most one reservation may succeed.
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let handles: Vec<_> = (0..2)
            .map(|_| {
                let wp = wallet_path.clone();
                let b = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    let ledger = SpendLedger::for_wallet(&wp).unwrap();
                    b.wait();
                    ledger.reserve(caps, None, None, &[], 60, now)
                })
            })
            .collect();
        let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        let successes: Vec<&String> = results.iter().filter_map(|r| r.as_ref().ok()).collect();
        let failures: Vec<&String> = results.iter().filter_map(|r| r.as_ref().err()).collect();
        assert_eq!(successes.len(), 1, "results: {results:?}");
        assert_eq!(failures.len(), 1, "results: {results:?}");
        assert!(failures[0].contains("XMRTUI_DAILY_CAP"), "{failures:?}");

        // Lock and ledger files must be created with 0600 permissions on Unix.
        let ledger = SpendLedger::for_wallet(&wallet_path).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let lock_mode = std::fs::metadata(&ledger.lock_path)
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            let ledger_mode = std::fs::metadata(&ledger.ledger_path)
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(lock_mode, 0o600);
            assert_eq!(ledger_mode, 0o600);
        }

        // Releasing a failed pre-broadcast reservation restores the allowance.
        ledger
            .release(successes[0], now, wallet::SPEND_WINDOW_SECS)
            .unwrap();
        let id_after_release = ledger.reserve(caps, None, None, &[], 80, now).unwrap();

        // Committing records tx_hash + actual fee, and dedupes against wallet
        // history by txid (fee-inclusive: 80 + 15 = 95).
        let tx_hash = [0xab; 32];
        ledger
            .commit(
                &id_after_release,
                tx_hash,
                80,
                15,
                now,
                wallet::SPEND_WINDOW_SECS,
            )
            .unwrap();
        let history = vec![entry(EntryKind::Out, 0, 80, 0xab, None, now, Some(15))];
        // 95 + 6 = 101 > 100 -> refused.
        let err = ledger
            .reserve(caps, None, None, &history, 6, now)
            .unwrap_err();
        assert!(err.contains("XMRTUI_DAILY_CAP"), "{err}");
        // 95 + 5 = 100 -> allowed (proves txid was deduped, not double-counted).
        let id_exact = ledger.reserve(caps, None, None, &history, 5, now).unwrap();
        ledger
            .release(&id_exact, now, wallet::SPEND_WINDOW_SECS)
            .unwrap();

        // Two concurrent contenders racing against cooldown: at most one
        // reservation may pass within the cooldown window.
        let cd_wallet = dir.join("cooldown.xmrw");
        let uncapped = wallet::SpendCaps {
            per_send: Some(wallet::PICO),
            daily: None,
        };
        let barrier = Arc::new(std::sync::Barrier::new(2));
        let handles: Vec<_> = (0..2)
            .map(|_| {
                let wp = cd_wallet.clone();
                let b = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    let ledger = SpendLedger::for_wallet(&wp).unwrap();
                    b.wait();
                    ledger.reserve(uncapped, Some(60), None, &[], 10, now)
                })
            })
            .collect();
        let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        let ok_count = results.iter().filter(|r| r.is_ok()).count();
        let errs: Vec<&String> = results.iter().filter_map(|r| r.as_ref().err()).collect();
        assert_eq!(ok_count, 1, "results: {results:?}");
        assert_eq!(errs.len(), 1, "results: {results:?}");
        assert!(errs[0].contains("XMRTUI_SEND_COOLDOWN_SECS"), "{errs:?}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn failed_pre_broadcast_send_releases_ledger_reservation() {
        let (server, dir) = agent().await;
        with_caps(
            &server,
            wallet::SpendCaps {
                per_send: None,
                daily: Some(wallet::PICO),
            },
        )
        .await;

        // First send passes the daily cap, reserves 0.8 XMR, then fails at
        // sync before broadcast and must release its reservation.
        let msg = try_send(&server, "0.8").await;
        assert!(msg.contains("sync before send failed"), "{msg}");

        // Second send of 0.8 XMR would exceed 1.0 XMR if the first
        // reservation had leaked; it must still reach sync instead.
        let msg = try_send(&server, "0.8").await;
        assert!(msg.contains("sync before send failed"), "{msg}");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
