use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use monero_address::{MoneroAddress, Network};
use rmcp::{model::CallToolResult, ErrorData as McpError};
use serde::{Deserialize, Serialize};
use xmrtui_core::wallet;

pub(crate) const SCAN_BATCH: u64 = 500;
/// Hard cap on batches per call, so a first sync of the whole chain can
/// never hold a tool call open indefinitely.
pub(crate) const SCAN_BATCHES: u32 = 40;

/// Owner opt-in for wallet read tools. Default off: an agent host
/// that merely spawns this server — and logs everything it says —
/// must not be able to enumerate the wallet. `XMRTUI_MCP_READS=1`
/// enables `get_balance`, `get_address`, `list_addresses`,
/// `list_transactions`, `new_subaddress`, `get_keys`, `get_tx_key`
/// and `check_tx_key`.
pub(crate) const MCP_READS_ENV: &str = "XMRTUI_MCP_READS";
pub(crate) const ALLOWLIST_ENV: &str = "XMRTUI_ALLOWLIST";
pub(crate) const ALLOWLIST_FILE_ENV: &str = "XMRTUI_ALLOWLIST_FILE";
pub(crate) const SEND_COOLDOWN_ENV: &str = "XMRTUI_SEND_COOLDOWN_SECS";
pub(crate) const AUDIT_LOG_ENV: &str = "XMRTUI_AUDIT_LOG";

const NETWORK_ALIASES: &[(&str, Network)] = &[
    ("mainnet", Network::Mainnet),
    ("main", Network::Mainnet),
    ("stagenet", Network::Stagenet),
    ("stage", Network::Stagenet),
    ("testnet", Network::Testnet),
    ("test", Network::Testnet),
];

pub(crate) fn parse_network_name(s: &str) -> Result<Network, String> {
    let value = s.trim().to_lowercase();
    NETWORK_ALIASES
        .iter()
        .find_map(|(name, network)| (*name == value).then_some(*network))
        .ok_or_else(|| {
            format!("network must be \"mainnet\", \"stagenet\", or \"testnet\", not {value:?}")
        })
}

pub(crate) fn reads_enabled() -> bool {
    std::env::var(MCP_READS_ENV).ok().as_deref() == Some("1")
}

/// Load the optional destination address allowlist from `XMRTUI_ALLOWLIST`
/// and/or `XMRTUI_ALLOWLIST_FILE`. Returns `Ok(None)` when neither is set,
/// or `Err(...)` if a file cannot be read or an entry is not a valid Monero
/// address — misconfiguration refuses sends loudly instead of failing open.
pub(crate) fn load_allowlist_from_env() -> Result<Option<HashSet<String>>, String> {
    let inline = std::env::var(ALLOWLIST_ENV).ok();
    let file = std::env::var(ALLOWLIST_FILE_ENV).ok();
    parse_allowlist(inline.as_deref(), file.as_deref())
}

pub(crate) fn parse_allowlist(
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
pub(crate) fn load_cooldown_from_env() -> Result<Option<u64>, String> {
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

pub(crate) fn load_audit_log_from_env() -> Option<PathBuf> {
    std::env::var(AUDIT_LOG_ENV)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

/// Open (or create) the audit log file and enforce `0600` permissions on
/// Unix — tightening already-existing files as well as newly created ones.
pub(crate) fn open_audit_log(path: &Path) -> Result<std::fs::File, String> {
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
pub(crate) fn verify_audit_log(path: Option<&Path>) -> Result<(), String> {
    if let Some(path) = path {
        let mut f = open_audit_log(path)?;
        f.flush()
            .map_err(|e| format!("{AUDIT_LOG_ENV} ({}): {e}", path.display()))?;
    }
    Ok(())
}

/// Append a single JSONL audit record. Never writes to stdout (which is the
/// MCP stdio channel).
pub(crate) fn write_audit(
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

pub(crate) static RESERVATION_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum LedgerStatus {
    Pending,
    Committed,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct LedgerEntry {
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
pub(crate) struct SpendLedger {
    pub(crate) lock_path: PathBuf,
    pub(crate) ledger_path: PathBuf,
}

impl SpendLedger {
    pub(crate) fn for_wallet(wallet_path: &Path) -> Result<Self, String> {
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
    pub(crate) fn reserve(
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
    pub(crate) fn commit(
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
    pub(crate) fn release(&self, id: &str, now: u64, retain_secs: u64) -> Result<(), String> {
        let _lock = self.lock_exclusive()?;
        let mut entries = prune_ledger_entries(self.load_entries()?, now, retain_secs);
        entries.retain(|e| !(e.id == id && e.status == LedgerStatus::Pending));
        self.save_entries(&entries)
    }
}

pub(crate) fn append_path_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

pub(crate) fn next_reservation_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let seq = RESERVATION_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{}-{nanos}-{seq}", std::process::id())
}

pub(crate) fn prune_ledger_entries(
    entries: Vec<LedgerEntry>,
    now: u64,
    retain_secs: u64,
) -> Vec<LedgerEntry> {
    let floor = now.saturating_sub(retain_secs);
    entries
        .into_iter()
        .filter(|e| e.ts > 0 && e.ts >= floor)
        .collect()
}

/// Rolling-24h fee-inclusive spend combining wallet history and durable
/// ledger records (committed entries deduped against wallet history by
/// transaction hash, plus any in-flight pending reservations).
pub(crate) fn combined_spent_in_window(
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
pub(crate) fn check_cooldown(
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
