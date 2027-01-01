
/// A node that resets or times out `get_blocks.bin` is still a usable
/// daemon. Those failures mean "this download shape is refused", not
/// "the chain is unreachable". A hash mismatch is the opposite: the node
/// answered, and the answer did not match the block.
/// How long a bulk download may sit with no answer before the scan gives
/// up on that shape and uses per-block JSON.
///
/// 60s is the floor on what the bulk path has to beat: 250 blocks slower
/// than that is under 4 blocks/s, worse than the per-block fallback, so
/// waiting longer only delays the switch. The earlier 20s aborted a local
/// node that was merely busy — every chunk ended in a closed connection,
/// visible in the node's log as `Interface error (Hyper(ChannelClosed))`.
const BULK_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

/// True when `err` means the node will not serve `get_blocks.bin`, so
/// the scan should switch paths instead of waiting and retrying it.
pub fn bulk_gave_up(err: &str) -> bool {
    bulk_rejected(err)
}

fn bulk_rejected(err: &str) -> bool {
    let e = err.to_ascii_lowercase();
    !e.contains("is not")
        && (e.contains("reset")
            || e.contains("timeout")
            || e.contains("timed out")
            || e.contains("closed")
            || e.contains("connection")
            || e.contains("eof")
            || e.contains("refused")
            || e.contains("incomplete")
            || e.contains("prunable"))
}

/// Fetch blocks `[from, to]` as scannable blocks.
///
/// Tries `get_blocks.bin` first. Any curated remote node is valid; one
/// that rejects the bulk download is remembered on `bulk` and scanned
/// with per-block JSON instead. Switching nodes builds a fresh
/// [`FetchLanes`], which tries the bulk download again.
async fn fetch_chunk(
    daemon: &Daemon,
    from: u64,
    to: u64,
    bulk: &AtomicBool,
) -> Result<Vec<ScannableBlock>, String> {
    if bulk.load(Ordering::Relaxed) {
        // Drop the bulk attempt on the timeout. The caller rebuilds the
        // lanes, so the half-read connection is not reused for the
        // per-block fallback — one transport will not send the next
        // request until this response is finished.
        match tokio::time::timeout(BULK_WAIT, fetch_chunk_bin(daemon, from, to)).await {
            Ok(Ok(blocks)) => return Ok(blocks),
            Ok(Err(e)) if bulk_rejected(&e) => {
                bulk.store(false, Ordering::Relaxed);
                return Err(e);
            }
            Ok(Err(e)) => return Err(e),
            Err(_) => {
                bulk.store(false, Ordering::Relaxed);
                return Err("bulk download timed out".to_string());
            }
        }
    }
    fetch_chunk_json(daemon, from, to).await
}

/// One `get_blocks.bin` response for `[from, to]`.
///
/// The library already falls back to JSON when the node sends an all-zero
/// `prunable_hash`. A reset or a timeout surfaces as an error, which
/// [`fetch_chunk`] turns into the explicit JSON path.
async fn fetch_chunk_bin(
    daemon: &Daemon,
    from: u64,
    to: u64,
) -> Result<Vec<ScannableBlock>, String> {
    let want = to - from + 1;
    let raw = ProvidesUnvalidatedScannableBlocks::contiguous_scannable_blocks(
        daemon,
        from as usize..=to as usize,
    )
    .await
    .map_err(|e| format!("blocks {from}-{to}: {e}"))?;
    if raw.len() as u64 != want {
        return Err(format!(
            "blocks {from}-{to}: got {} instead of {want}",
            raw.len()
        ));
    }

    let mut out = Vec::with_capacity(raw.len());
    for (offset, got) in raw.into_iter().enumerate() {
        let height = from + offset as u64;
        if got.block.number() != height as usize {
            return Err(format!(
                "block {height}: daemon returned {}",
                got.block.number()
            ));
        }
        if got.transactions.len() != got.block.transactions.len() {
            return Err(format!(
                "block {height}: {} transactions for {} hashes",
                got.transactions.len(),
                got.block.transactions.len()
            ));
        }
        let mut transactions = Vec::with_capacity(got.transactions.len());
        for (hash, tx) in got.block.transactions.iter().copied().zip(got.transactions) {
            let tx = tx.verify_as_possible(hash).map_err(|actual| {
                format!(
                    "block {height}: transaction {} is not {} at its position",
                    hex::encode(actual),
                    hex::encode(hash)
                )
            })?;
            transactions.push(tx);
        }
        let first_index = match got.output_index_for_first_ringct_output {
            Some(index) => Some(index),
            None => anchor_index(daemon, &got.block, &transactions).await?,
        };
        out.push(ScannableBlock {
            block: got.block,
            transactions,
            output_index_for_first_ringct_output: first_index,
        });
    }
    Ok(out)
}

/// Per-block JSON fetch for a node that will not serve `get_blocks.bin`.
///
/// One request per block for the header, transactions batched, and a
/// single output-index anchor for the chunk. Slower than the bulk path,
/// and the way every remote node still scans.
async fn fetch_chunk_json(
    daemon: &Daemon,
    from: u64,
    to: u64,
) -> Result<Vec<ScannableBlock>, String> {
    const TX_BATCH: usize = 256;
    let want = to - from + 1;
    let blocks =
        ProvidesUnvalidatedBlockchain::contiguous_blocks(daemon, from as usize..=to as usize)
            .await
            .map_err(|e| format!("blocks {from}-{to}: {e}"))?;
    if blocks.len() as u64 != want {
        return Err(format!(
            "blocks {from}-{to}: got {} instead of {want}",
            blocks.len()
        ));
    }

    let hashes: Vec<[u8; 32]> = blocks
        .iter()
        .flat_map(|block| block.transactions.iter().copied())
        .collect();
    let mut fetched = Vec::with_capacity(hashes.len());
    for window in hashes.chunks(TX_BATCH) {
        let mut got = ProvidesUnvalidatedTransactions::pruned_transactions(daemon, window)
            .await
            .map_err(|e| format!("transactions {from}-{to}: {e}"))?;
        fetched.append(&mut got);
    }
    let mut next_tx = fetched.into_iter();

    let mut next_index: Option<u64> = None;
    let mut out = Vec::with_capacity(blocks.len());
    for block in blocks {
        let mut first_index = None;
        let miner = block.miner_transaction();
        advance_index(
            daemon,
            &mut next_index,
            &mut first_index,
            miner.hash(),
            matches!(miner, Transaction::V1 { .. }),
            miner.prefix().outputs.len(),
        )
        .await?;

        let mut transactions = Vec::with_capacity(block.transactions.len());
        for hash in block.transactions.clone() {
            let Some(tx) = next_tx.next() else {
                return Err(format!("block {}: transactions ran out", block.number()));
            };
            let is_v1 = matches!(tx.as_ref(), Transaction::V1 { .. });
            let outputs = tx.as_ref().prefix().outputs.len();
            let tx = tx.verify_as_possible(hash).map_err(|actual| {
                format!(
                    "block {}: transaction {} is not {} at its position",
                    block.number(),
                    hex::encode(actual),
                    hex::encode(hash)
                )
            })?;
            advance_index(
                daemon,
                &mut next_index,
                &mut first_index,
                hash,
                is_v1,
                outputs,
            )
            .await?;
            transactions.push(tx);
        }
        out.push(ScannableBlock {
            block,
            transactions,
            output_index_for_first_ringct_output: first_index,
        });
    }
    Ok(out)
}

/// The RingCT output index for a block the bulk fetch did not anchor.
///
/// One `get_o_indexes` for the first RingCT transaction, then the output
/// counts. Used only when `get_blocks.bin` omitted the index.
async fn anchor_index(
    daemon: &Daemon,
    block: &monero_oxide::block::Block,
    transactions: &[Transaction<monero_oxide::transaction::Pruned>],
) -> Result<Option<u64>, String> {
    let mut next = None;
    let mut first = None;
    let miner = block.miner_transaction();
    advance_index(
        daemon,
        &mut next,
        &mut first,
        miner.hash(),
        matches!(miner, Transaction::V1 { .. }),
        miner.prefix().outputs.len(),
    )
    .await?;
    for (hash, tx) in block.transactions.iter().copied().zip(transactions) {
        if first.is_some() {
            break;
        }
        advance_index(
            daemon,
            &mut next,
            &mut first,
            hash,
            matches!(tx, Transaction::V1 { .. }),
            tx.prefix().outputs.len(),
        )
        .await?;
    }
    Ok(first)
}

/// Advance the running RingCT output index past one transaction, asking
/// the daemon for the absolute index the first time it is needed and
/// deriving every later one from the output counts.
async fn advance_index(
    daemon: &Daemon,
    next: &mut Option<u64>,
    first: &mut Option<u64>,
    hash: [u8; 32],
    is_v1: bool,
    outputs: usize,
) -> Result<(), String> {
    if is_v1 {
        return Ok(());
    }
    if next.is_none() && outputs > 0 {
        let indexes = ProvidesUnvalidatedOutputs::output_indexes(daemon, hash)
            .await
            .map_err(|e| format!("output indexes {}: {e}", hex::encode(hash)))?;
        if indexes.len() != outputs {
            return Err(format!(
                "transaction {} has {outputs} outputs but the daemon returned {}",
                hex::encode(hash),
                indexes.len()
            ));
        }
        *next = Some(indexes[0]);
    }
    *first = first.or(*next);
    if let Some(n) = next {
        let outputs = u64::try_from(outputs).map_err(|_| "too many outputs".to_string())?;
        *n = n
            .checked_add(outputs)
            .ok_or_else(|| "output index overflowed u64".to_string())?;
    }
    Ok(())
}

/// Apply one fetched block: detect spends, scan for our outputs, ingest.
fn scan_block(
    wallet: &mut OpenWallet,
    block: ScannableBlock,
    height: u64,
) -> Result<(usize, u64), String> {
    // Everything the scan must not lose is read in one pass before
    // `scan` takes ownership of the block; the fee is part of the
    // transaction, not of the payment, so a scanned spend has to
    // report it the way a send recorded at broadcast does.
    let time = block.block.header.timestamp; // only the header carries one
    let mut images_by_tx: Vec<Vec<[u8; 32]>> = Vec::with_capacity(block.transactions.len());
    let mut fees: Vec<u64> = Vec::with_capacity(block.transactions.len());
    for tx in &block.transactions {
        // Key images per transaction, so a spend is recorded against the
        // transaction that spent the coins, not the one that funded them.
        // Miner transactions only create coins, so only the others spend.
        let mut images = Vec::new();
        for input in tx.prefix().inputs.iter() {
            if let Input::ToKey { key_image, .. } = input {
                images.push(key_image.to_bytes());
            }
        }
        images_by_tx.push(images);
        fees.push(match tx {
            Transaction::V2 {
                proofs: Some(proofs),
                ..
            } => proofs.base.fee,
            // A v1 transaction predates RingCT and carries no fee field;
            // it also cannot spend this wallet's CLSAG outputs.
            _ => 0,
        });
    }
    // The hashes come from the block itself, which is the only place they
    // are stated; the transactions are aligned with them by position.
    // This is a clone, not a move: `Scanner::scan` refuses a block whose
    // hash list was emptied, because its count must match the
    // transactions (`scan.rs`: "more/less transactions than it should
    // have"); a coinbase-only block is the only one that survived a move.
    let hashes: Vec<[u8; 32]> = block.block.transactions.clone();
    // Scanning first lets a spend be netted against its own change: our
    // outputs of the same transaction are what came back, not what left.
    let found: Vec<(WalletOutput, u64)> = wallet
        .scanner
        .scan(block)
        .map_err(|e| format!("scan {height}: {e}"))?
        .ignore_additional_timelock()
        .into_iter()
        .map(|o| (o, height))
        .collect();
    let mut change: HashMap<[u8; 32], u64> = HashMap::with_capacity(found.len());
    for (output, _) in &found {
        *change.entry(output.transaction()).or_default() += output.commitment().amount;
    }
    for (i, images) in images_by_tx.iter().enumerate() {
        let Some(tx_hash) = hashes.get(i) else { break };
        if !images.is_empty() {
            let back = change.get(tx_hash).copied().unwrap_or(0);
            let fee = fees.get(i).copied().unwrap_or(0);
            wallet.mark_spent_images(images, height, time, *tx_hash, back, fee);
        }
    }
    // A send recorded at broadcast is pending until its block shows up.
    wallet.confirm_pending(&hashes, height, time);
    let (received, count) = wallet.ingest(found, time);
    Ok((count, received))
}

// --- sending ------------------------------------------------------------

pub struct SendResult {
    pub tx_hash: [u8; 32],
    pub inputs_sum: u64,
    pub n_inputs: usize,
    /// The fee the signed transaction actually pays, not an estimate.
    pub fee: u64,
}

/// How urgent a transaction is, in the four levels a node quotes rates
/// for. The names are what `/fee` accepts; `Normal` is the default a
/// wallet uses when nobody says otherwise.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FeeLevel {
    Low,
    #[default]
    Normal,
    Elevated,
    Priority,
}

impl FeeLevel {
    pub const ALL: [FeeLevel; 4] = [
        FeeLevel::Low,
        FeeLevel::Normal,
        FeeLevel::Elevated,
        FeeLevel::Priority,
    ];

    pub fn name(self) -> &'static str {
        match self {
            FeeLevel::Low => "low",
            FeeLevel::Normal => "normal",
            FeeLevel::Elevated => "elevated",
            FeeLevel::Priority => "priority",
        }
    }

    /// Accept both the Monero node's words and the wallet's: `unimportant`
    /// is what the RPC calls `low`, and `high` is the obvious reading of
    /// `elevated`.
    pub fn from_name(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "low" | "unimportant" | "slow" => Some(FeeLevel::Low),
            "normal" | "default" | "medium" => Some(FeeLevel::Normal),
            "elevated" | "high" | "fast" => Some(FeeLevel::Elevated),
            "priority" | "urgent" => Some(FeeLevel::Priority),
            _ => None,
        }
    }

    /// The next level, wrapping.
    pub fn next(self) -> Self {
        match self {
            FeeLevel::Low => FeeLevel::Normal,
            FeeLevel::Normal => FeeLevel::Elevated,
            FeeLevel::Elevated => FeeLevel::Priority,
            FeeLevel::Priority => FeeLevel::Low,
        }
    }

    pub fn priority(self) -> FeePriority {
        match self {
            FeeLevel::Low => FeePriority::Unimportant,
            FeeLevel::Normal => FeePriority::Normal,
            FeeLevel::Elevated => FeePriority::Elevated,
            FeeLevel::Priority => FeePriority::Priority,
        }
    }
}

/// A built-but-unsigned transaction, quoted so the confirm screen can
/// show the fee it will really pay.
#[derive(Clone, Copy, Debug)]
pub struct FeeEstimate {
    pub fee: u64,
    pub change: u64,
    pub inputs_sum: u64,
    pub n_inputs: usize,
    /// Everything being paid, fee excluded. One recipient or ten, this
    /// is the number the person is actually sending.
    pub total: u64,
}

fn payment_total(payments: &[(MoneroAddress, u64)]) -> u64 {
    payments
        .iter()
        .fold(0u64, |sum, &(_, a)| sum.saturating_add(a))
}

/// The quote the review screen shows: what goes out, what comes back.
fn fee_estimate(fee: u64, total: u64, inputs_sum: u64, n_inputs: usize) -> FeeEstimate {
    FeeEstimate {
        fee,
        total,
        inputs_sum,
        n_inputs,
        change: inputs_sum.saturating_sub(total).saturating_sub(fee),
    }
}

/// What a batch has to satisfy before it is worth building. A zero
/// amount pays nothing and a repeated address is almost always a paste
/// mistake, so both are refused here rather than discovered by the
/// person receiving two payments of the same size.
fn check_payments(payments: &[(MoneroAddress, u64)]) -> Result<(), String> {
    if payments.is_empty() {
        return Err("no recipients".to_string());
    }
    if payments.iter().any(|&(_, a)| a == 0) {
        return Err("a recipient has no amount".to_string());
    }
    let mut seen: Vec<String> = Vec::with_capacity(payments.len());
    for (addr, _) in payments {
        // The canonical encoding, not the typed text: one address has
        // several spellings, and comparing what was typed would let the
        // same address through twice.
        let canon = addr.to_string();
        if seen.contains(&canon) {
            return Err("two rows pay the same address".to_string());
        }
        seen.push(canon);
    }
    Ok(())
}

/// A rolling day, in seconds, for the daily spend cap.
pub const SPEND_WINDOW_SECS: u64 = 86_400;

/// Owner-only escape hatch name. The MCP server refuses every send
/// unless at least one cap is set, unless the owner deliberately sets
/// this to `1` — an agent that can read tool output should never find
/// the wallet uncapped merely because nobody configured caps.
pub const ALLOW_UNCAPPED_SEND_ENV: &str = "XMRTUI_ALLOW_UNCAPPED_SEND";

/// Limits on what one front end may send, set by the wallet's owner and
/// never by the caller. `None` for a field is unlimited there; the MCP
/// server reads these from `XMRTUI_MAX_SEND` / `XMRTUI_DAILY_CAP` (XMR
/// decimals) so an agent that holds the server cannot drain the wallet
/// in one call or one afternoon. A cap of `0` refuses every send. The
/// MCP server treats "neither cap set" as refuse-all unless
/// [`ALLOW_UNCAPPED_SEND_ENV`] is `1` (see `from_env`).
///
/// The check is pure and lives here, next to the payment validation logic, so the
/// TUI inherits the same policy if it ever chooses to read the env.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SpendCaps {
    pub per_send: Option<u64>,
    pub daily: Option<u64>,
}

/// True only when the owner deliberately opted into uncapped MCP
/// sends (`XMRTUI_ALLOW_UNCAPPED_SEND=1`).
pub fn uncapped_allowed() -> bool {
    std::env::var(ALLOW_UNCAPPED_SEND_ENV).ok().as_deref() == Some("1")
}

impl SpendCaps {
    /// Pure decision behind [`Self::from_env`]'s fail-closed branch so
    /// it can be tested without touching the process environment.
    pub fn resolve(
        per_send: Result<Option<u64>, String>,
        daily: Result<Option<u64>, String>,
        allow_uncapped: bool,
    ) -> Result<Self, String> {
        let caps = Self {
            per_send: per_send?,
            daily: daily?,
        };
        if caps.fully_unset() && !allow_uncapped {
            return Ok(Self {
                per_send: Some(0),
                daily: None,
            });
        }
        Ok(caps)
    }

    /// Parse one cap variable. Empty/unset is unlimited (subject to
    /// `from_env`'s fail-closed rule); a value that is not an XMR
    /// amount (or overflows) is an error the caller surfaces, never
    /// a silent zero.
    fn parse_var(name: &str) -> Result<Option<u64>, String> {
        match std::env::var(name) {
            Err(_) => Ok(None),
            Ok(raw) => {
                let raw = raw.trim();
                if raw.is_empty() {
                    Ok(None)
                } else {
                    parse_xmr(raw).map(Some).map_err(|e| format!("{name}: {e}"))
                }
            }
        }
    }

    pub fn fully_unset(&self) -> bool {
        self.per_send.is_none() && self.daily.is_none()
    }

    /// Both caps from the environment: `XMRTUI_MAX_SEND` (per send) and
    /// `XMRTUI_DAILY_CAP` (rolling 24 hours, broadcast sends only).
    ///
    /// Fail-closed for the MCP server: with neither variable set, the
    /// caps are returned as a refusal (`per_send: Some(0)`) unless the
    /// owner opted in with `XMRTUI_ALLOW_UNCAPPED_SEND=1`. A malformed
    /// value is still a hard error, which the server turns into a
    /// refusal of every spend.
    ///
    /// # Errors
    /// Either variable is set but is not a valid XMR amount.
    pub fn from_env() -> Result<Self, String> {
        let caps = Self {
            per_send: Self::parse_var("XMRTUI_MAX_SEND")?,
            daily: Self::parse_var("XMRTUI_DAILY_CAP")?,
        };
        if caps.fully_unset() && !uncapped_allowed() {
            // Refuse-all sentinel; `check` names XMRTUI_MAX_SEND.
            return Ok(Self {
                per_send: Some(0),
                daily: None,
            });
        }
        Ok(caps)
    }

    /// What `history` says was sent in the window ending at `now`
    /// (Unix seconds). Only rows that are still in history count:
    /// pending sends keep their broadcast time, mined rows are dated
    /// by the block-time repair, and a send the network dropped is
    /// removed from history — so refused, failed and dropped attempts
    /// never consume the allowance. Duplicate rows for one transaction
    /// (a rescan can rebuild one beside the recorded send) count once.
    pub fn sent_in_window(&self, history: &[HistoryEntry], now: u64) -> u64 {
        let floor = now.saturating_sub(SPEND_WINDOW_SECS);
        let mut seen: HashSet<[u8; 32]> = HashSet::new();
        let mut total: u64 = 0;
        for h in history {
            if h.kind != EntryKind::Out || h.time == 0 || h.time < floor || h.time > now {
                continue;
            }
            if seen.insert(h.tx_hash) {
                total = total.saturating_add(h.amount.saturating_add(h.fee.unwrap_or(0)));
            }
        }
        total
    }

    /// Refuse `amount` if it breaks either cap. `history` + `now` are
    /// only consulted when a daily cap is set. Refusals name the cap
    /// (and its variable) so the caller can report exactly why.
    ///
    /// # Errors
    /// The amount exceeds the per-send cap, or would push the rolling
    /// daily total over the daily cap.
    pub fn check(&self, amount: u64, history: &[HistoryEntry], now: u64) -> Result<(), String> {
        if let Some(cap) = self.per_send {
            if amount > cap {
                return Err(format!(
                    "{} XMR exceeds the per-send cap of {} XMR (XMRTUI_MAX_SEND)",
                    format_xmr_short(amount),
                    format_xmr_short(cap)
                ));
            }
        }
        if let Some(cap) = self.daily {
            let spent = self.sent_in_window(history, now);
            if amount.checked_add(spent).is_none_or(|t| t > cap) {
                return Err(format!(
                    "daily cap reached: {} XMR sent in the last 24h + {} XMR would exceed the {} XMR daily cap (XMRTUI_DAILY_CAP)",
                    format_xmr_short(spent),
                    format_xmr_short(amount),
                    format_xmr_short(cap)
                ));
            }
        }
        Ok(())
    }
}

/// Whether one output is available to a sweep: unspent, past the
/// 10-block lock, not frozen, and — when a bound is set — no larger
/// than it.
pub fn sweep_takes(
    amount: u64,
    seen_height: u64,
    spent: bool,
    frozen: bool,
    tip: u64,
    below: Option<u64>,
) -> bool {
    !spent && !frozen && seen_height + UNLOCK_WINDOW <= tip && below.is_none_or(|b| amount <= b)
}

/// The outputs a sweep may draw on, oldest first. Age first because a
/// sweep is emptying the wallet, not proving a point about which coins
/// to spend. Frozen outputs stay behind: freezing is how a person keeps
/// a coin out of every automatic spend, a sweep included.
pub fn sweep_candidates(wallet: &OpenWallet, tip: u64, below: Option<u64>) -> Vec<usize> {
    sweep_candidates_from(wallet, tip, below, SendSource::Aggregate)
}

/// The same candidate list narrowed to outputs on `source`.
pub fn sweep_candidates_from(
    wallet: &OpenWallet,
    tip: u64,
    below: Option<u64>,
    source: SendSource,
) -> Vec<usize> {
    let mut idxs: Vec<usize> = wallet
        .outputs
        .iter()
        .enumerate()
        .filter(|(_, o)| {
            source.matches_tag(o.subaddress_tag())
                && sweep_takes(
                    o.amount,
                    o.seen_height,
                    o.spent,
                    wallet.is_frozen(&o.key_image),
                    tip,
                    below,
                )
        })
        .map(|(i, _)| i)
        .collect();
    idxs.sort_by_key(|&i| wallet.outputs[i].seen_height);
    idxs
}

/// The outputs a one-transaction sweep may draw on: unspent, unlocked,
/// not frozen, and created by `tx_hash`. All outputs of that transaction
/// go together — a payment split across outputs is still one payment.
pub fn sweep_tx_candidates(wallet: &OpenWallet, tx_hash: &[u8; 32], tip: u64) -> Vec<usize> {
    sweep_tx_candidates_from(wallet, tx_hash, tip, SendSource::Aggregate)
}

/// The one-transaction sweep narrowed to outputs on `source`.
pub fn sweep_tx_candidates_from(
    wallet: &OpenWallet,
    tx_hash: &[u8; 32],
    tip: u64,
    source: SendSource,
) -> Vec<usize> {
    let mut idxs: Vec<usize> = wallet
        .outputs
        .iter()
        .enumerate()
        .filter(|(_, o)| {
            source.matches_tag(o.subaddress_tag())
                && o.output.transaction() == *tx_hash
                && sweep_takes(
                    o.amount,
                    o.seen_height,
                    o.spent,
                    wallet.is_frozen(&o.key_image),
                    tip,
                    None,
                )
        })
        .map(|(i, _)| i)
        .collect();
    idxs.sort_by_key(|&i| wallet.outputs[i].seen_height);
    idxs
}

/// Turn picked key images into output indices for an explicit send.
///
/// Picking is the promise that exactly these coins fund the transaction,
/// so anything that would silently change the set is an error instead: an
/// output that is gone, young, spent or frozen means the screen was
/// describing a wallet the build cannot see.
pub fn picked_indexes(
    wallet: &OpenWallet,
    picked: &[[u8; 32]],
    tip: u64,
) -> Result<Vec<usize>, String> {
    if picked.is_empty() {
        return Err(
            "no outputs picked — press s on /outputs, or esc for automatic selection".to_string(),
        );
    }
    let mut idxs = Vec::with_capacity(picked.len());
    for key_image in picked {
        let Some(&i) = wallet.key_images.get(key_image) else {
            return Err("a picked output is not in this wallet any more".to_string());
        };
        let o = &wallet.outputs[i];
        if o.spent {
            return Err("a picked output has already been spent".to_string());
        }
        if o.seen_height + UNLOCK_WINDOW > tip {
            return Err("a picked output is still locked (10-block lock)".to_string());
        }
        if wallet.is_frozen(key_image) {
            return Err("a picked output is frozen — press f on /outputs to thaw it".to_string());
        }
        idxs.push(i);
    }
    idxs.sort_unstable();
    Ok(idxs)
}

/// What a sweep leaves to send once the fee is taken. A sweep has no
/// change, so the amount and the fee have to add up to the inputs to the
/// piconero — anything left over is change nobody asked for.
pub fn swept_total(inputs_sum: u64, fee: u64) -> Option<u64> {
    inputs_sum.checked_sub(fee).filter(|a| *a > 0)
}

/// A sweep fee more than a tenth above its quote is a bug in the amount
/// solving, not a fee: the difference goes to the miner.
pub fn sweep_fee_sane(quoted: u64, exact: u64) -> bool {
    exact <= quoted.saturating_mul(11) / 10
}

/// Build a transaction for a fixed input set. Split out from
/// [`signable_for`] because a sweep has to rebuild the same inputs at
/// several amounts before the fee and the amount agree.
async fn build_with(
    daemon: &Daemon,
    wallet: &OpenWallet,
    idxs: &[usize],
    payments: &[(MoneroAddress, u64)],
    change: Change,
    tip: u64,
    fee_rate: FeeRate,
) -> Result<SignableTransaction, String> {
    let view_bytes: [u8; 32] = wallet.keys.view.to_bytes();
    let mut rng = OsRng;
    let mut inputs = Vec::with_capacity(idxs.len());
    for &i in idxs {
        let out = wallet.outputs[i].output.clone();
        let with_decoys = OutputWithDecoys::new(&mut rng, daemon, RING_LEN, tip as usize, out)
            .await
            .map_err(|e| format!("decoys: {e}"))?;
        inputs.push(with_decoys);
    }
    SignableTransaction::new(
        RctType::ClsagBulletproofPlus,
        Zeroizing::new(view_bytes),
        inputs,
        payments.to_vec(),
        change,
        vec![],
        fee_rate,
    )
    .map_err(|e| e.to_string())
}

/// Build the transaction without signing it. The input set is the same
/// one [`build_and_send`] would pick under the same tip, so the fee this
/// reports is the fee that will be paid — the size of a transaction does
/// not depend on which decoys were drawn.
fn source_change(wallet: &OpenWallet, source: SendSource) -> Change {
    Change::new(wallet.keys.view_pair(), source.change_index())
}
