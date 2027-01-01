
/// A transaction as the outgoing-history repair needs it: the transaction
/// hash that should name the row, what it spent, and what it paid.
#[derive(Clone, Debug)]
pub struct BlockSpend {
    pub hash: [u8; 32],
    pub fee: u64,
    pub images: Vec<[u8; 32]>,
}

/// Did this wallet have an output from `hash` before `height`?
///
/// That is the signature of a row written by an old build: it named the
/// transaction that funded a spent output, not the transaction that spent
/// it. A real spending transaction's own change appears in the spending
/// block, never earlier, so it cannot be mistaken for this.
fn funded_before(
    mut funding: impl Iterator<Item = ([u8; 32], u64)>,
    hash: [u8; 32],
    height: u64,
) -> bool {
    funding.any(|(funded, seen)| funded == hash && seen < height)
}

impl OpenWallet {
    /// Heights holding outgoing rows from an old build, one row per spent
    /// input, named after the funding transaction. The funding output is
    /// local evidence: it predates the block the row calls its own.
    pub fn outgoing_repair_heights(&self, max: usize) -> Vec<u64> {
        let mut heights: Vec<u64> = self
            .history
            .iter()
            .filter(|h| h.kind == EntryKind::Out && h.height > 0)
            .filter(|h| {
                funded_before(
                    self.outputs
                        .iter()
                        .map(|o| (o.output.transaction(), o.seen_height)),
                    h.tx_hash,
                    h.height,
                )
            })
            .map(|h| h.height)
            .collect();
        heights.sort_unstable();
        heights.dedup();
        heights.truncate(max);
        heights
    }

    /// Rewrite old outgoing rows from the transactions that actually spent
    /// the coins. Each block is asked for once; rows that cannot be matched
    /// are left alone so a node that lacks the block cannot lose history.
    pub fn apply_outgoing_repairs(&mut self, blocks: &[(u64, Vec<BlockSpend>)]) -> usize {
        // Snapshot the ownership facts before history is borrowed mutably:
        // each key image says which of our outputs it spends and what that
        // output was funded by.
        let mut by_image: HashMap<[u8; 32], (u64, [u8; 32])> =
            HashMap::with_capacity(self.outputs.len());
        let mut change: HashMap<[u8; 32], u64> = HashMap::with_capacity(self.outputs.len());
        let mut funding: HashMap<[u8; 32], u64> = HashMap::with_capacity(self.outputs.len());
        for o in &self.outputs {
            let funded_by = o.output.transaction();
            by_image.insert(o.key_image, (o.amount, funded_by));
            *change.entry(funded_by).or_default() += o.amount;
            let seen = funding.entry(funded_by).or_insert(o.seen_height);
            *seen = (*seen).min(o.seen_height);
        }
        let mut changed = 0;
        for (height, spends) in blocks {
            for entry in self
                .history
                .iter_mut()
                .filter(|h| h.kind == EntryKind::Out && h.height == *height)
            {
                let old_hash = entry.tx_hash;
                if !funding
                    .get(&old_hash)
                    .is_some_and(|seen| *seen < entry.height)
                {
                    continue;
                }
                let Some(tx) = spends.iter().find(|tx| {
                    tx.images
                        .iter()
                        .any(|img| by_image.get(img).is_some_and(|(_, by)| *by == old_hash))
                }) else {
                    continue;
                };
                let spent: u64 = tx
                    .images
                    .iter()
                    .filter_map(|img| by_image.get(img).map(|(amount, _)| *amount))
                    .fold(0u64, u64::saturating_add);
                let back = change.get(&tx.hash).copied().unwrap_or(0);
                let amount = spent.saturating_sub(back).saturating_sub(tx.fee);
                entry.tx_hash = tx.hash;
                entry.amount = amount;
                entry.fee = Some(tx.fee);
                entry.label = "spent".to_string();
                changed += 1;
            }
        }
        changed + self.dedupe_outgoing()
    }

    /// One transaction is one payment: old per-input rows for the same
    /// spend collapse to one now that they carry the same hash.
    fn dedupe_outgoing(&mut self) -> usize {
        let before = self.history.len();
        let mut seen = HashSet::new();
        self.history
            .retain(|h| h.kind != EntryKind::Out || h.height == 0 || seen.insert(h.tx_hash));
        before - self.history.len()
    }
}

/// Outgoing rows repaired per pass. Each one needs its block, so this is
/// smaller than the fee batch; a handful of old rows is the common case.
pub const OUTGOING_REPAIR_MAX: usize = 8;

/// Fetch the transactions of one block, with the key images they spend.
pub async fn fetch_block_spends(daemon: &Daemon, height: u64) -> Result<Vec<BlockSpend>, String> {
    let bulk = AtomicBool::new(false);
    let mut blocks = fetch_chunk(daemon, height, height, &bulk).await?;
    let block = blocks
        .pop()
        .ok_or_else(|| format!("block {height}: empty response"))?;
    let mut spends = Vec::with_capacity(block.transactions.len());
    for (hash, tx) in block
        .block
        .transactions
        .iter()
        .copied()
        .zip(block.transactions.iter())
    {
        let fee = match tx {
            Transaction::V2 {
                proofs: Some(proofs),
                ..
            } => proofs.base.fee,
            _ => 0,
        };
        let mut images = Vec::new();
        for input in tx.prefix().inputs.iter() {
            if let Input::ToKey { key_image, .. } = input {
                images.push(key_image.to_bytes());
            }
        }
        spends.push(BlockSpend { hash, fee, images });
    }
    Ok(spends)
}

/// Rewrite outgoing rows that an old build named after their funding
/// transaction. Best-effort, a few blocks per pass.
pub async fn repair_outgoing_history(
    daemon: &Daemon,
    wallet: &mut OpenWallet,
    max: usize,
) -> Result<usize, String> {
    let heights = wallet.outgoing_repair_heights(max);
    if heights.is_empty() {
        return Ok(0);
    }
    let mut blocks = Vec::with_capacity(heights.len());
    for height in heights {
        match fetch_block_spends(daemon, height).await {
            Ok(spends) => blocks.push((height, spends)),
            // Keep what was fetched: a node that fails one block must not
            // discard the repairs already in hand.
            Err(e) => {
                if blocks.is_empty() {
                    return Err(e);
                }
                break;
            }
        }
    }
    Ok(wallet.apply_outgoing_repairs(&blocks))
}

/// A send recorded at broadcast but not yet seen in a block.
#[derive(Clone, Debug)]
pub struct PendingOutgoing {
    pub hash: [u8; 32],
    /// When it was broadcast, in Unix seconds. Zero for rows written before
    /// broadcast times were kept.
    pub time: u64,
    /// The signed transaction, so its inputs can be named without asking a
    /// node for a transaction it has already forgotten.
    pub hex: Option<String>,
}

/// What reconciliation decided about one pending row.
#[derive(Clone, Debug)]
pub enum PendingOutcome {
    /// The chain has it after all; fill in the block and let the scan date it.
    Mined(u64),
    /// It is not in the chain or the pool and never will be. Inputs still
    /// unspent on chain go back to the wallet.
    Dropped { unlock: Vec<[u8; 32]> },
}

/// How long an unmined transaction gets to reappear before it is treated as
/// dropped. A transaction can sit in a peer's pool out of sight, and a fee
/// too low for the current block can still be mined later.
const PENDING_GRACE: u64 = 24 * 60 * 60;

/// Rows written before broadcast times were kept are given the benefit of
/// the doubt in the same way an old transaction is: they are old enough.
fn pending_is_ripe(time: u64, now: u64) -> bool {
    time == 0 || now.saturating_sub(time) >= PENDING_GRACE
}

/// The inputs a ripe send may give back, when it may be called dropped.
///
/// Only a send whose inputs are all *still unspent* can be deleted: nobody
/// took the coins, so no payment happened. If even one input is spent — in
/// a block or in a pool — the money did leave, whatever hash the row
/// carries, and removing the row would erase a real payment from the
/// history. Such a row is kept and left for the scan, a `/rescan`, or the
/// funding-hash repair to name the transaction that spent the coins.
fn dropped_images(images: &[[u8; 32]], status: &[u64]) -> Option<Vec<[u8; 32]>> {
    if status.iter().any(|s| *s != 0) {
        return None;
    }
    Some(images.to_vec())
}

impl OpenWallet {
    /// Outgoing rows still waiting for a block, with the signed bytes that
    /// say which inputs they would spend.
    pub fn pending_outgoing(&self) -> Vec<PendingOutgoing> {
        self.history
            .iter()
            .filter(|h| h.kind == EntryKind::Out && h.height == 0)
            .map(|h| PendingOutgoing {
                hash: h.tx_hash,
                time: h.time,
                hex: h.hex.clone(),
            })
            .collect()
    }

    /// Apply reconstructed outcomes. Returns how many rows or outputs
    /// changed, so a caller knows whether to save.
    pub fn settle_pending(&mut self, outcomes: &[([u8; 32], PendingOutcome)]) -> usize {
        let mut changed = 0;
        for (hash, outcome) in outcomes {
            match outcome {
                PendingOutcome::Mined(height) => {
                    for entry in self
                        .history
                        .iter_mut()
                        .filter(|h| h.kind == EntryKind::Out && h.height == 0 && h.tx_hash == *hash)
                    {
                        entry.height = *height;
                        // Back to "time unknown", so the block-time repair
                        // dates it with the block rather than the broadcast.
                        entry.time = 0;
                        changed += 1;
                    }
                }
                PendingOutcome::Dropped { unlock } => {
                    let before = self.history.len();
                    self.history.retain(|h| {
                        !(h.kind == EntryKind::Out && h.height == 0 && h.tx_hash == *hash)
                    });
                    changed += before - self.history.len();
                    for image in unlock {
                        if let Some(&idx) = self.key_images.get(image) {
                            if self.outputs[idx].spent {
                                self.outputs[idx].spent = false;
                                changed += 1;
                            }
                        }
                    }
                }
            }
        }
        changed
    }
}

/// Parse the key images a signed transaction spends from its stored hex.
fn tx_key_images(hex_str: &str) -> Result<Vec<[u8; 32]>, String> {
    let bytes = hex::decode(hex_str.trim()).map_err(|e| format!("pending tx hex: {e}"))?;
    let tx: Transaction =
        Transaction::read(&mut bytes.as_slice()).map_err(|e| format!("pending tx bytes: {e}"))?;
    let mut images = Vec::new();
    for input in tx.prefix().inputs.iter() {
        if let Input::ToKey { key_image, .. } = input {
            images.push(key_image.to_bytes());
        }
    }
    Ok(images)
}

/// Hashes a node currently holds in its transaction pool.
async fn pool_hashes(daemon_url: &str) -> Result<HashSet<[u8; 32]>, String> {
    let ep = crate::node_auth::endpoint(daemon_url).await?;
    let res = ep
        .post_json("get_transaction_pool_hashes", &serde_json::json!({}))
        .await
        .map_err(|e| format!("transaction pool: {e}"))?;
    if let Some(e) = res.get("error") {
        return Err(format!("transaction pool: {e}"));
    }
    if res.get("untrusted").and_then(|v| v.as_bool()) == Some(true) {
        return Err("transaction pool: node is in bootstrap mode".to_string());
    }
    let hashes = res
        .get("tx_hashes")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "transaction pool: no hashes".to_string())?;
    Ok(hashes
        .iter()
        .filter_map(|h| h.as_str())
        .filter_map(|h| hex::decode(h).ok())
        .filter_map(|b| <[u8; 32]>::try_from(b.as_slice()).ok())
        .collect())
}

/// 0 = unspent, 1 = spent in a block, 2 = spent in the pool, for each
/// key image, in order.
async fn key_image_status(daemon_url: &str, images: &[[u8; 32]]) -> Result<Vec<u64>, String> {
    let body = serde_json::json!({
        "key_images": images.iter().map(hex::encode).collect::<Vec<_>>(),
    });
    let ep = crate::node_auth::endpoint(daemon_url).await?;
    let res = ep
        .post_json("is_key_image_spent", &body)
        .await
        .map_err(|e| format!("key images: {e}"))?;
    if let Some(e) = res.get("error") {
        return Err(format!("key images: {e}"));
    }
    let status = res
        .get("spent_status")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "key images: no status".to_string())?;
    let status: Vec<u64> = status.iter().filter_map(|v| v.as_u64()).collect();
    if status.len() != images.len() {
        return Err("key images: status length mismatch".to_string());
    }
    Ok(status)
}

/// Decide what happened to pending sends. Network first, no wallet lock
/// needed; the caller applies the answers with [`OpenWallet::settle_pending`].
pub async fn check_pending_outgoing(
    daemon_url: &str,
    pending: &[PendingOutgoing],
) -> Result<Vec<([u8; 32], PendingOutcome)>, String> {
    if pending.is_empty() {
        return Ok(vec![]);
    }
    let pool = pool_hashes(daemon_url).await?;
    let now = now_unix();
    let mut outcomes = Vec::new();
    for tx in pending {
        if pool.contains(&tx.hash) {
            continue;
        }
        match transaction_chain_height(daemon_url, &hex::encode(tx.hash)).await {
            Ok(Some(height)) => {
                outcomes.push((tx.hash, PendingOutcome::Mined(height)));
                continue;
            }
            // A node that could not answer must not make a transaction
            // look dropped. Ask again on the next pass.
            Err(_) => continue,
            Ok(None) => {}
        }
        if !pending_is_ripe(tx.time, now) {
            continue;
        }
        let Some(hex) = &tx.hex else {
            continue;
        };
        let Ok(images) = tx_key_images(hex) else {
            continue;
        };
        let Ok(status) = key_image_status(daemon_url, &images).await else {
            continue;
        };
        // A spent input means the money left, and a copy in the pool means
        // the story is not over: either way the row and its inputs stay.
        let Some(unlock) = dropped_images(&images, &status) else {
            continue;
        };
        outcomes.push((tx.hash, PendingOutcome::Dropped { unlock }));
    }
    Ok(outcomes)
}

/// Fill in block times for history recorded before times were kept.
///
/// One block fetch per distinct height, `max` per call so a long history
/// trickles in as the scan runs instead of stalling it. Returns how many
/// entries were dated.
pub async fn backfill_times(
    daemon: &Daemon,
    wallet: &mut OpenWallet,
    max: usize,
) -> Result<usize, String> {
    let heights = wallet.heights_needing_time(max);
    if heights.is_empty() {
        return Ok(0);
    }
    let mut times = Vec::with_capacity(heights.len());
    for height in heights {
        // A full block is heavier than a header, but a block is the only
        // thing the interface serves, and each height is fetched once in
        // the life of the file.
        // Fully qualified: the unvalidated interface has a method of the
        // same name, and the validated one is the one worth trusting.
        let block = ProvidesBlockchain::block_by_number(daemon, height as usize)
            .await
            .map_err(|e| format!("block {height}: {e}"))?;
        times.push((height, block.header.timestamp));
    }
    Ok(wallet.apply_times(&times))
}

// --- scanning -----------------------------------------------------------

/// A batch's blocks, fetched but not yet applied.
///
/// Fetching is where a batch spends its time and it needs nothing from
/// the wallet, so the halves are separate: a caller may drop the wallet
/// lock across [`fetch_batch`] and take it only for [`apply_batch`].
/// Holding that lock over the network froze the progress percentage on
/// screen and made a quit wait for a whole batch.
pub struct FetchedBatch {
    /// One past the last block in `blocks`, capped at the tip.
    pub to: u64,
    pub blocks: Vec<ScannableBlock>,
}

/// A few independent connections to one daemon used to fetch blocks.
///
/// `SimpleRequestTransport` reads each response before it will send the
/// next request, so one connection serialises a sync no matter how much
/// work is queued. Several connections let a batch overlap the two
/// round trips (block, then its transactions) a block costs.
pub struct FetchLanes {
    lanes: Vec<Daemon>,
    /// Set false when this node rejects `get_blocks.bin`. Later batches
    /// then use per-block JSON across the lanes instead of waiting out
    /// the bulk timeout on every chunk. A new `connect` tries bulk again,
    /// so switching nodes is not stuck on the previous node's answer.
    /// `rebuild` keeps the flag: replacing dead sockets must not turn a
    /// refused bulk download back on.
    bulk: Arc<AtomicBool>,
}

/// One lane's request budget.
///
/// Above [`BULK_WAIT`] on purpose: a chunk that is served slowly must run
/// out of *our* patience, not the socket's, or the transport aborts a
/// download that was only a few seconds from finishing — which the node
/// records as a client that closed the channel mid-response. Per-block
/// requests are small and still fail in seconds when the node is gone.
const LANE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(90);

async fn open_lane(url: &str) -> Result<Daemon, String> {
    // `connect_with_timeout` dials the original address itself, so an
    // `.onion` lane still finds the login filed under its onion host.
    crate::session::Session::connect_with_timeout(url, LANE_TIMEOUT)
        .await
        .map_err(|e| format!("lane: {e}"))
}

impl FetchLanes {
    /// Open `extra + 1` fetch connections to `url`, and keep `daemon` only
    /// if none open — the handle passed in carries the calling code's
    /// timeout, which is shorter than a bulk chunk is allowed to take.
    /// A lane that fails to open is skipped: fewer lanes is slower, not
    /// broken.
    pub async fn connect(url: &str, daemon: Daemon, extra: usize) -> Self {
        let mut lanes = Vec::with_capacity(extra + 1);
        for _ in 0..=extra {
            match open_lane(url).await {
                Ok(lane) => lanes.push(lane),
                Err(_) if lanes.is_empty() => lanes.push(daemon.clone()),
                Err(_) => break,
            }
        }
        Self {
            lanes,
            bulk: Arc::new(AtomicBool::new(true)),
        }
    }

    pub fn primary(&self) -> &Daemon {
        &self.lanes[0]
    }

    /// Replace the lane set after a failed fetch.
    ///
    /// A lane that has gone away (node restart, idle timeout, a rate
    /// limit) fails every batch it is handed, so retrying the same
    /// connections turns one bad lane into a permanently stuck sync.
    /// Fresh transports are opened against `url`; if even the primary
    /// refuses, the old handle is kept so the retry still has somewhere
    /// to go rather than leaving a sync with no lanes at all.
    pub fn uses_bulk(&self) -> bool {
        self.bulk.load(Ordering::Relaxed)
    }

    /// The node refused or hung the bulk download. Later batches stay on
    /// per-block JSON until a new `connect`.
    pub fn abandon_bulk(&self) {
        self.bulk.store(false, Ordering::Relaxed);
    }

    pub async fn rebuild(&mut self, url: &str, extra: usize) {
        let keep_bulk = self.uses_bulk();
        let fallback = self.lanes[0].clone();
        *self = Self::connect(url, fallback, extra).await;
        if !keep_bulk {
            self.abandon_bulk();
        }
    }

    /// Round-robin over chunks, not heights: a chunk is one ranged
    /// request, and no two in-flight chunks may share a connection.
    fn for_chunk(&self, chunk: usize) -> Daemon {
        self.lanes[chunk % self.lanes.len()].clone()
    }

    pub fn count(&self) -> usize {
        self.lanes.len()
    }
}

/// Fetch the contiguous blocks `plan` asks for, capped at `tip`.
///
/// Blocks are fetched a chunk at a time across the lanes and returned in
/// height order, so the wallet stays a faithful replay of the chain. The
/// daemon still sees one request at a time per connection.
///
/// Holds no wallet state: nothing here reads or writes the wallet, which
/// is what lets a caller drop its lock across the network.
pub async fn fetch_batch(
    lanes: &FetchLanes,
    plan: ScanPlan,
    tip: u64,
) -> Result<FetchedBatch, String> {
    let from = plan.from;
    let end = from.saturating_add(plan.count).min(tip.saturating_add(1));
    if from >= end {
        return Ok(FetchedBatch {
            to: end,
            blocks: Vec::new(),
        });
    }

    // A node that answers `get_blocks.bin` gets one large request: slicing
    // it into lane-sized crumbs throws the bulk response away. A node that
    // rejects it has `bulk` cleared, and the batch is split across the
    // lanes the way the per-block path needs.
    let window = lanes.count().max(1);
    let span = end - from;
    let chunk = if lanes.bulk.load(Ordering::Relaxed) {
        FETCH_CHUNK.min(span).max(1)
    } else {
        FETCH_CHUNK.min(span.div_ceil(window as u64)).max(1)
    };
    let mut chunks: Vec<(u64, u64)> = Vec::new();
    let mut lo = from;
    while lo < end {
        let hi = (lo + chunk - 1).min(end - 1);
        chunks.push((lo, hi));
        lo = hi + 1;
    }
    let mut tasks = JoinSet::new();
    let mut ready: BTreeMap<u64, Vec<ScannableBlock>> = BTreeMap::new();
    let mut next_chunk = 0usize;
    let mut next_block = from;
    let mut blocks = Vec::with_capacity((end - from) as usize);

    while next_block < end {
        while next_chunk < chunks.len() && tasks.len() < window {
            let (lo, hi) = chunks[next_chunk];
            let daemon = lanes.for_chunk(next_chunk);
            let bulk = Arc::clone(&lanes.bulk);
            tasks.spawn(async move {
                fetch_chunk(&daemon, lo, hi, &bulk)
                    .await
                    .map(|found| (lo, found))
                    .map_err(|e| (lo, e))
            });
            next_chunk += 1;
        }
        if let Some(mut got) = ready.remove(&next_block) {
            next_block += got.len() as u64;
            blocks.append(&mut got);
            continue;
        }
        match tasks.join_next().await {
            Some(Ok(Ok((lo, found)))) => {
                if found.is_empty() {
                    return Err(format!("chunk {lo}: no blocks returned"));
                }
                ready.insert(lo, found);
            }
            Some(Ok(Err((lo, e)))) => return Err(format!("chunk {lo}: {e}")),
            Some(Err(e)) => return Err(format!("chunk fetch: {e}")),
            None => return Err("chunk fetch stopped early".to_string()),
        }
    }

    Ok(FetchedBatch { to: end, blocks })
}

/// Apply a fetched batch in height order and move the cursors.
///
/// This is the CPU half: scanning a block is where the wallet lock must
/// be held, and it is short compared with the fetch that produced it.
pub fn apply_batch(
    wallet: &mut OpenWallet,
    plan: ScanPlan,
    fetched: FetchedBatch,
    tip: u64,
) -> Result<SyncStep, String> {
    // The cursor moved between planning this batch and taking the lock
    // for it: `/rescan` runs between batches, and a widened range rewinds
    // from inside one. These blocks are contiguous with the cursor the
    // plan was made from, not with the current one, so applying them
    // would skip a range of the chain.
    if plan.epoch != wallet.epoch {
        return Ok(SyncStep {
            phase: plan.phase,
            from: plan.from,
            to: plan.from,
            new_outputs: 0,
            new_amount: 0,
            complete: false,
            widened: false,
            stale: true,
        });
    }

    let was_partial = wallet.is_partial();
    let FetchedBatch { to, blocks } = fetched;
    if !blocks.is_empty() {
        // Deferred registration: the keys the coverage promises are
        // derived here, once per process, not on every open — and only
        // when there is actually a block to read with them.
        wallet.prepare_scan();
    }
    let mut new_outputs = 0usize;
    let mut new_amount = 0u64;
    for (i, block) in blocks.into_iter().enumerate() {
        let (count, amount) = scan_block(wallet, block, plan.from + i as u64)?;
        new_outputs += count;
        new_amount += amount;
    }

    // A payment on the edge of the scanned range means this wallet is
    // handing out more subaddresses than it scans for. Widen, and read
    // the chain again from the start: the blocks just scanned were read
    // without the keys for the wider range.
    let widened = wallet.widen_subaddresses();

    if widened {
        wallet.scanned = wallet.restore_height;
        wallet.fast = None;
    } else {
        let (fast, scanned) = apply_scan(plan.fast, wallet.scanned, plan.phase, to);
        wallet.fast = fast;
        wallet.scanned = scanned;
    }

    // Keep the restore index current, but only when the scan is whole:
    // mid-backfill the earliest receive *seen* is not the earliest there
    // is, and recording it would send a future restore past old funds.
    // The transition out of partial counts too: the newest outputs may
    // have all arrived in the recent pass, which could not record them.
    if !widened && !wallet.is_partial() && (new_outputs > 0 || was_partial) {
        if let Some(first) = wallet.outputs.iter().map(|o| o.seen_height).min() {
            remember_restore_height(&wallet.address(), first);
        }
    }

    Ok(SyncStep {
        phase: plan.phase,
        from: plan.from,
        to,
        new_outputs,
        new_amount,
        complete: !widened && !wallet.is_partial() && wallet.scanned > tip,
        widened,
        stale: false,
    })
}

/// The next batch to fetch, decided from the wallet's cursors alone.
pub fn next_batch(wallet: &OpenWallet, tip: u64, batch: u64) -> ScanPlan {
    ScanPlan {
        epoch: wallet.epoch,
        ..scan_plan(
            wallet.restore_height,
            wallet.scanned,
            wallet.fast,
            tip,
            batch,
        )
    }
}

/// Where the next batch comes from, given the wallet's two cursors.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct ScanPlan {
    pub phase: ScanPhase,
    pub from: u64,
    pub count: u64,
    /// The near-tip region *before* scanning: a pass may open here.
    pub fast: Option<FastScan>,
    /// The wallet epoch this plan was made under; `next_batch` stamps it
    /// and `apply_batch` refuses a plan stamped with an older one.
    pub epoch: u64,
}

/// Decide the next batch. Pure, so the ordering rules can be tested
/// without a chain.
///
/// The near-tip pass goes first because its whole purpose is a fast
/// answer; afterwards it costs only the few blocks mined since the last
/// step to keep it current, and the backfill gets the rest of the time.
pub fn scan_plan(
    restore_height: u64,
    scanned: u64,
    fast: Option<FastScan>,
    tip: u64,
    batch: u64,
) -> ScanPlan {
    let batch = batch.max(1);
    let top = tip.saturating_add(1);
    // A restore from genesis (or any height more than a window back) opens
    // the near-tip pass once; a wallet younger than the window has no gap
    // to skip and scans straight through. A cursor already inside the
    // window has nothing to skip either — never rescan backwards for it.
    let fast = fast.or_else(|| {
        let lo = tip.saturating_sub(FAST_WINDOW);
        (restore_height < lo && scanned < lo).then_some(FastScan { lo, done: lo })
    });
    match fast {
        Some(f) if f.done < top => ScanPlan {
            phase: ScanPhase::Recent,
            from: f.done,
            count: (top - f.done).min(batch),
            fast: Some(f),
            epoch: 0,
        },
        Some(f) if scanned < f.lo => ScanPlan {
            phase: ScanPhase::Backfill,
            from: scanned,
            count: (f.lo - scanned).min(batch),
            fast: Some(f),
            epoch: 0,
        },
        // Both regions are done: join them and carry on as one cursor.
        Some(f) => ScanPlan {
            phase: ScanPhase::Backfill,
            from: f.lo,
            count: 0,
            fast: Some(f),
            epoch: 0,
        },
        None => ScanPlan {
            phase: ScanPhase::Plain,
            from: scanned,
            count: top.saturating_sub(scanned).min(batch),
            fast: None,
            epoch: 0,
        },
    }
}

/// Apply a finished batch to the cursors: move the one that owns the
/// scanned region, and join the two when the backfill reaches the window.
/// `to` is where the scan actually stopped, not where it was asked to.
pub fn apply_scan(
    fast: Option<FastScan>,
    scanned: u64,
    phase: ScanPhase,
    to: u64,
) -> (Option<FastScan>, u64) {
    match (phase, fast) {
        (ScanPhase::Recent, Some(f)) => (
            Some(FastScan {
                lo: f.lo,
                done: f.done.max(to),
            }),
            scanned,
        ),
        (ScanPhase::Backfill, Some(f)) if to >= f.lo => (None, f.done.max(scanned)),
        (ScanPhase::Backfill, fast) => (fast, scanned.max(to)),
        (ScanPhase::Plain, _) | (ScanPhase::Recent, None) => (None, scanned.max(to)),
    }
}

/// One step of a two-phase sync. `complete` means every block at or
/// below `tip` has been scanned and no gap is left, so the balance is
/// final rather than provisional.
pub struct SyncStep {
    pub phase: ScanPhase,
    pub from: u64,
    pub to: u64,
    pub new_outputs: usize,
    /// What those outputs are worth. A UI with a screen in front of
    /// someone uses it to say "you were paid X", which a count cannot.
    pub new_amount: u64,
    pub complete: bool,
    /// The subaddress range was widened, so the scan restarted from
    /// `restore_height`. The batch's own progress did not count.
    pub widened: bool,
    /// The batch was fetched for a cursor that has since moved (a
    /// `/rescan`, a widened range). Nothing was applied; ask again.
    pub stale: bool,
}

/// Scan one batch in whichever region comes next, then advance the
/// cursors. The single entry point for every syncing caller (TUI,
/// headless session, agent) so they cannot disagree about the order.
pub async fn sync_once(
    lanes: &FetchLanes,
    wallet: &mut OpenWallet,
    tip: u64,
    batch: u64,
) -> Result<SyncStep, String> {
    let plan = next_batch(wallet, tip, batch);
    let fetched = fetch_batch(lanes, plan, tip).await?;
    apply_batch(wallet, plan, fetched, tip)
}
